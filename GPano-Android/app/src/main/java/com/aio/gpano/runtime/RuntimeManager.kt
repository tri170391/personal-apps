package com.aio.gpano.runtime

import android.content.Context
import android.system.Os
import id.or.oo.pr.engine.ProotHost
import id.or.oo.pr.engine.ProotLauncher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.util.UUID
import java.io.File
import java.io.FileOutputStream
import java.nio.charset.StandardCharsets

/**
 * Owns the fixed Debian image and launches it through oonid/pr's Android engine.
 * The image is downloaded from the public DSH-artifacts Drive file named by the
 * tiny runtime.json asset packaged in the APK. The native PRoot, loader and
 * pr-cli executables are supplied by :proot-engine in jniLibs.
 */
class RuntimeManager(private val context: Context) {
    private val prefix = File(context.filesDir, "usr")
    private val rootfs = File(prefix, "var/lib/pr/installed-rootfs/aio-gpano")
    private val home = File(context.filesDir, "home")
    private val tempWorkspace = File(context.filesDir, "temp")
    private val prootCache = File(context.cacheDir, "proot")
    private val runtimeMarker = File(context.filesDir, "runtime-installed.sha256")
    private val nativeDir = File(context.applicationInfo.nativeLibraryDir)
    private val prCliNative = File(nativeDir, "libpr-cli.so")
    private val prootNative = File(nativeDir, "libproot.so")
    private val loaderNative = File(nativeDir, "libproot-loader.so")
    private val prCliLink = File(prefix, "bin/pr-cli")

    private val host = object : ProotHost {
        override val prefixDir: File get() = prefix
        override val homeDir: File get() = home
        override val packageName: String get() = context.packageName
        override val cacheDir: File get() = prootCache
    }
    private val launcher by lazy { ProotLauncher(host) }

    /** Clean abandoned work once per app process, not on Activity recreation. */
    fun cleanTempWorkspaceOnStartup() {
        if (startupCleanupDone.compareAndSet(false, true)) cleanTempWorkspace()
    }

    /** Remove all transient work files. Call only when no batch is active. */
    @Synchronized
    fun cleanTempWorkspace() {
        if (tempWorkspace.exists()) {
            tempWorkspace.listFiles()?.forEach { it.deleteRecursively() }
        }
        if (!tempWorkspace.exists()) tempWorkspace.mkdirs()
        // Remove private staging left by versions that used persistent gpano subdirectories.
        File(context.filesDir, "gpano/output").deleteRecursively()
        File(context.filesDir, "gpano/scripts").deleteRecursively()
        // Remove abandoned runtime-download and interrupted-install state.
        File(context.filesDir, "aio-gpano-rootfs.tar.gz").delete()
        File(rootfs.parentFile, "aio-gpano.installing").deleteRecursively()
        File(rootfs.parentFile, "aio-gpano.previous").deleteRecursively()
    }

    fun isInstalled(): Boolean {
        val manifest = runCatching { readRuntimeManifest() }.getOrNull() ?: return false
        val marker = runCatching { runtimeMarker.readText(StandardCharsets.UTF_8).trim() }.getOrDefault("")
        if (marker != manifest.sha256) return false
        val template = File(rootfs, "opt/aio-gpano/template.pto")
        val templateText = runCatching { template.readText() }.getOrDefault("")
        val jpegTemplateReady = templateText.contains("#hugin_outputImageType jpg") &&
            templateText.contains("#hugin_outputJPEGQuality 90")
        return File(rootfs, "bin/bash").isFile && prCliLink.exists() && jpegTemplateReady
    }

    fun status(): String = buildString {
        val manifest = runCatching { readRuntimeManifest() }.getOrNull()
        appendLine("Application ID: ${context.packageName}")
        appendLine("Device ABI: ${android.os.Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown"}")
        appendLine("PRoot engine: ${if (prootNative.isFile && prootNative.canRead()) "bundled" else "missing"}")
        appendLine("PRoot loader: ${if (loaderNative.isFile && loaderNative.canRead()) "bundled" else "missing"}")
        appendLine("pr-cli: ${if (prCliNative.isFile && prCliNative.canRead()) "bundled" else "missing"}")
        appendLine("Debian rootfs: ${if (File(rootfs, "bin/bash").isFile) "installed" else "not installed"}")
        appendLine("Runtime manifest: ${if (manifest == null) "invalid" else "configured"}")
        appendLine("Runtime ID: ${manifest?.sha256?.take(12) ?: "unknown"}")
        appendLine("Installed runtime ID: ${runCatching { runtimeMarker.readText().trim().take(12) }.getOrDefault("none")}")
        appendLine("Engine library: ${runCatching { ProotLauncher::class.java.name }.getOrDefault("unavailable")}")
    }

    suspend fun install(onLog: (String) -> Unit) = withContext(Dispatchers.IO) {
        check(android.os.Build.SUPPORTED_ABIS.contains("arm64-v8a")) { "GPano Android currently supports arm64-v8a only." }
        check(prootNative.isFile && loaderNative.isFile && prCliNative.isFile) {
            "The bundled PRoot engine payload is incomplete. Rebuild the APK with the engine native binaries."
        }
        val manifest = readRuntimeManifest()

        val prefixBin = File(prefix, "bin")
        val stage = File(prefix, "var/lib/pr/installed-rootfs/aio-gpano.installing")
        val previous = File(rootfs.parentFile, "aio-gpano.previous")
        val archive = File(tempWorkspace, "rootfs-download.tar.gz")
        check(tempWorkspace.mkdirs() || tempWorkspace.isDirectory) { "Could not create private temporary workspace." }
        stage.deleteRecursively()
        archive.delete()
        check(stage.mkdirs() || stage.isDirectory) { "Could not create rootfs staging directory." }
        try {
            onLog("Downloading Debian ARM64 runtime…")
            downloadRuntime(manifest, archive, onLog)
            onLog("Extracting prebuilt ARM64 rootfs…")
            extractTarGz(archive, stage)
            validateRootfs(stage)

            // pr-cli resolves the installed image at $APP_PREFIX/var/lib/pr/installed-rootfs/aio-gpano.
            previous.deleteRecursively()
            if (rootfs.exists()) check(rootfs.renameTo(previous)) { "Could not preserve the previous Debian image." }
            if (!stage.renameTo(rootfs)) {
                if (previous.exists()) previous.renameTo(rootfs)
                error("Could not activate the Debian rootfs.")
            }

            check(prefixBin.mkdirs() || prefixBin.isDirectory) { "Could not create runtime prefix bin directory." }
            prCliLink.delete()
            Os.symlink(prCliNative.absolutePath, prCliLink.absolutePath)
            home.mkdirs()
            prootCache.mkdirs()
            check(prCliLink.exists()) { "Could not link the bundled pr-cli launcher." }
            runtimeMarker.writeText(manifest.sha256, StandardCharsets.UTF_8)
            previous.deleteRecursively()
            onLog("Debian runtime installed.")
            onLog("PRoot engine and loader are supplied by the APK; no packages were installed on-device.")
        } catch (t: Throwable) {
            stage.deleteRecursively()
            throw t
        } finally {
            archive.delete()
        }
    }

    private data class RuntimeManifest(
        val version: String,
        val fileId: String,
        val sha256: String,
        val sizeBytes: Long
    )

    private fun readRuntimeManifest(): RuntimeManifest {
        val text = context.assets.open(RUNTIME_MANIFEST).bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
        val json = JSONObject(text)
        val fileId = json.optString("fileId").trim()
        val sha256 = json.optString("sha256").trim().lowercase()
        val sizeBytes = json.optLong("sizeBytes", 0L)
        val version = json.optString("version", sha256).trim().ifEmpty { sha256 }
        check(fileId.isNotEmpty() && !fileId.startsWith("REPLACE")) {
            "Runtime manifest has no Drive file ID. Build through the GPano release workflow."
        }
        check(sha256.matches(Regex("[0-9a-f]{64}"))) { "Runtime manifest has an invalid SHA-256." }
        check(sizeBytes > 0L) { "Runtime manifest has an invalid size." }
        return RuntimeManifest(version, fileId, sha256, sizeBytes)
    }

    private fun downloadRuntime(manifest: RuntimeManifest, target: File, onLog: (String) -> Unit) {
        val connection = URL(
            "https://drive.usercontent.google.com/download?id=" +
                URLEncoder.encode(manifest.fileId, StandardCharsets.UTF_8.name()) +
                "&export=download&confirm=t"
        ).openConnection() as HttpURLConnection
        connection.connectTimeout = 30_000
        connection.readTimeout = 60_000
        connection.instanceFollowRedirects = true
        connection.setRequestProperty("User-Agent", "GPano-Android")
        try {
            val code = connection.responseCode
            if (code !in 200..299) {
                val message = connection.errorStream?.bufferedReader()?.use { it.readText().take(500) }.orEmpty()
                error("Runtime download failed (HTTP $code). $message".trim())
            }
            val digest = MessageDigest.getInstance("SHA-256")
            val configuredLength = connection.contentLengthLong
            val expectedLength = if (configuredLength > 0L) configuredLength else manifest.sizeBytes
            var total = 0L
            var lastPercent = -1
            connection.inputStream.use { input ->
                FileOutputStream(target).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        output.write(buffer, 0, read)
                        digest.update(buffer, 0, read)
                        total += read
                        val percent = ((total * 100L) / expectedLength.coerceAtLeast(1L)).toInt()
                        if (percent >= lastPercent + 5) {
                            lastPercent = percent
                            onLog("Downloaded ${percent.coerceAtMost(100)}% of the Debian runtime…")
                        }
                    }
                }
            }
            val actualSha = digest.digest().joinToString("") { "%02x".format(it.toInt() and 0xff) }
            if (total != manifest.sizeBytes) {
                error("Runtime download size mismatch: expected ${manifest.sizeBytes}, got $total.")
            }
            if (!actualSha.equals(manifest.sha256, ignoreCase = true)) {
                error("Runtime download checksum mismatch: expected ${manifest.sha256}, got $actualSha.")
            }
            onLog("Runtime download verified.")
        } catch (t: Throwable) {
            target.delete()
            throw t
        } finally {
            connection.disconnect()
        }
    }

    data class CommandResult(val exitCode: Int, val output: String) {
        val ok: Boolean get() = exitCode == 0
    }

    /** Run a GPano-owned script inside Debian. Arguments are passed as separately quoted argv values. */
    suspend fun runScript(script: String, args: Array<String> = emptyArray(), timeoutMs: Long = 30 * 60 * 1000L): CommandResult = withContext(Dispatchers.IO) {
        check(isInstalled()) { "Debian runtime is not installed." }
        val scriptDir = File(tempWorkspace, "scripts")
        check(scriptDir.mkdirs() || scriptDir.isDirectory) { "Could not create private script directory." }
        val scriptFile = File(scriptDir, "job-${UUID.randomUUID()}.sh")
        scriptFile.writeText(script, StandardCharsets.UTF_8)
        val output = StringBuilder()
        try {
            val guestScript = scriptFile.absolutePath
            val command = buildString {
                append("exec /bin/bash ").append(shellQuote(guestScript))
                args.forEach { append(' ').append(shellQuote(it)) }
            }
            val exit = withTimeout(timeoutMs) { runGuestCommand(command) { line ->
                if (output.isNotEmpty()) output.append('\n')
                output.append(line)
            } }
            CommandResult(exit, output.toString())
        } finally {
            scriptFile.delete()
        }
    }


    data class BatchScript(val script: String, val args: Array<String>)

    /** Run several independent GPano scripts under one PRoot session, with bounded guest-side concurrency. */
    suspend fun runScripts(
        scripts: List<BatchScript>,
        maxConcurrent: Int,
        timeoutMs: Long = 30 * 60 * 1000L,
        onOutput: suspend (String) -> Unit = {}
    ): CommandResult = withContext(Dispatchers.IO) {
        require(scripts.isNotEmpty()) { "No batch jobs supplied." }
        require(maxConcurrent in 1..4) { "Concurrency must be between 1 and 4." }
        check(isInstalled()) { "Debian runtime is not installed." }
        cleanTempWorkspace()
        val scriptDir = File(tempWorkspace, "scripts")
        check(scriptDir.mkdirs() || scriptDir.isDirectory) { "Could not create private script directory." }
        val jobFiles = mutableListOf<File>()
        val scheduler = File(scriptDir, "batch-${UUID.randomUUID()}.sh")
        try {
            scripts.forEachIndexed { index, job ->
                val file = File(scriptDir, "batch-job-${UUID.randomUUID()}-$index.sh")
                file.writeText(job.script, StandardCharsets.UTF_8)
                jobFiles += file
            }
            val workDir = File(tempWorkspace, "batch-${UUID.randomUUID()}").absolutePath
            val activeDir = File(tempWorkspace, "active").absolutePath
            val body = buildString {
                appendLine("#!/bin/bash")
                appendLine("set -u")
                appendLine("echo GPANO_BATCH_SCHEDULER: one PRoot session; jobs=${scripts.size}; concurrency=$maxConcurrent")
                appendLine("command -v setsid >/dev/null 2>&1 || { echo 'Missing required command: setsid'; exit 49; }")
                appendLine("GPANO_ACTIVE_DIR=${shellQuote(activeDir)}")
                appendLine("export GPANO_ACTIVE_DIR")
                appendLine("WORK=$(printf '%s' ${shellQuote(workDir)})")
                appendLine("mkdir -p \"${'$'}WORK\" \"${'$'}GPANO_ACTIVE_DIR\"")
                appendLine("pids=()")
                appendLine("cleanup_scheduler() {")
                appendLine("  local rc=${'$'}?")
                appendLine("  local -a groups=()")
                appendLine("  local f p remaining attempt")
                appendLine("  trap - EXIT TERM INT HUP")
                appendLine("  for f in \"${'$'}GPANO_ACTIVE_DIR\"/job-*.pid; do")
                appendLine("    [ -f \"${'$'}f\" ] || continue")
                appendLine("    p=${'$'}(cat \"${'$'}f\" 2>/dev/null || true)")
                appendLine("    case \"${'$'}p\" in ''|*[!0-9]*) continue;; esac")
                appendLine("    groups+=(\"${'$'}p\")")
                appendLine("    kill -TERM -- \"-${'$'}p\" 2>/dev/null || true")
                appendLine("  done")
                appendLine("  for ((attempt=0; attempt<50; attempt++)); do")
                appendLine("    remaining=0")
                appendLine("    for p in \"${'$'}{groups[@]}\"; do")
                appendLine("      kill -0 -- \"-${'$'}p\" 2>/dev/null && { remaining=1; break; }")
                appendLine("    done")
                appendLine("    [ \"${'$'}remaining\" -eq 0 ] && break")
                appendLine("    sleep 0.1")
                appendLine("  done")
                appendLine("  for p in \"${'$'}{groups[@]}\"; do")
                appendLine("    kill -KILL -- \"-${'$'}p\" 2>/dev/null || true")
                appendLine("  done")
                appendLine("  rm -rf \"${'$'}WORK\"")
                appendLine("  exit \"${'$'}rc\"")
                appendLine("}")
                appendLine("trap cleanup_scheduler EXIT")
                appendLine("trap 'exit 143' TERM INT HUP")
                appendLine("run_job() {")
                appendLine("  local idx=\"${'$'}1\"; shift")
                appendLine("  setsid --wait /bin/bash \"${'$'}1\" \"${'$'}{@:2}\" > \"${'$'}WORK/${'$'}idx.log\" 2>&1")
                appendLine("  local rc=${'$'}?")
                appendLine("  printf '%s' \"${'$'}rc\" > \"${'$'}WORK/${'$'}idx.rc\"")
                appendLine("  while ! mkdir \"${'$'}WORK/.emit-lock\" 2>/dev/null; do sleep 0.02; done")
                appendLine("  echo GPANO_JOB_BEGIN:${'$'}idx")
                appendLine("  [ ! -f \"${'$'}WORK/${'$'}idx.log\" ] || cat \"${'$'}WORK/${'$'}idx.log\"")
                appendLine("  echo GPANO_JOB_RESULT:${'$'}idx:${'$'}rc")
                appendLine("  rmdir \"${'$'}WORK/.emit-lock\"")
                appendLine("}")
                scripts.forEachIndexed { index, job ->
                    val cmd = buildString {
                        append("run_job ").append(index).append(' ').append(shellQuote(jobFiles[index].absolutePath))
                        job.args.forEach { append(' ').append(shellQuote(it)) }
                    }
                    appendLine("if [ -f \"${'$'}GPANO_ACTIVE_DIR/cancel-requested\" ]; then break; fi")
                    appendLine("( ${cmd} ) &")
                    appendLine("pids+=(\"${'$'}!\")")
                    if ((index + 1) % maxConcurrent == 0 || index == scripts.lastIndex) {
                        appendLine("for pid in \"${'$'}{pids[@]}\"; do wait \"${'$'}pid\" || true; done")
                        appendLine("pids=()")
                    }
                }
                appendLine("for pid in \"${'$'}{pids[@]}\"; do wait \"${'$'}pid\" || true; done")
            }
            scheduler.writeText(body, StandardCharsets.UTF_8)
            val output = StringBuilder()
            val exit = withTimeout(timeoutMs) { runGuestCommand("exec /bin/bash ${shellQuote(scheduler.absolutePath)}") { line ->
                if (output.isNotEmpty()) output.append('\n')
                output.append(line)
                onOutput(line)
            } }
            CommandResult(exit, output.toString())
        } finally {
            jobFiles.forEach { it.delete() }
            scheduler.delete()
            cleanTempWorkspace()
        }
    }

    private fun shellQuote(value: String): String = "'" + value.replace("'", "'\\''") + "'"

    suspend fun smokeTest(onLog: (String) -> Unit): Int = withContext(Dispatchers.IO) {
        check(isInstalled()) { "Debian image is not installed. Reopen GPano Android to prepare it." }
        check(prCliNative.isFile && prootNative.isFile && loaderNative.isFile) { "Bundled PRoot engine files are missing." }
        onLog("Launching Debian through oonid/pr ProotLauncher…")
        runGuestCommand("/opt/aio-gpano/smoke-test.sh") { line -> onLog(line) }
    }

    private suspend fun runGuestCommand(command: String, onLog: suspend (String) -> Unit = {}): Int {
        val session = launcher.runCommand(
            listOf("login", "aio-gpano", "--", command),
            rows = 80,
            cols = 160
        ) ?: error("PRoot engine could not start a Debian session. Check logcat for the engine's native diagnostics.")

        return try {
            val buffer = ByteArray(8192)
            val pending = StringBuilder()
            while (true) {
                val count = withContext(Dispatchers.IO) { session.read(buffer) }
                if (count <= 0) break
                pending.append(String(buffer, 0, count, StandardCharsets.UTF_8))
                while (true) {
                    val newline = pending.indexOf("\n")
                    if (newline < 0) break
                    val line = pending.substring(0, newline).trimEnd('\r')
                    if (line.isNotEmpty()) onLog(line)
                    pending.delete(0, newline + 1)
                }
            }
            if (pending.isNotEmpty()) onLog(pending.toString().trimEnd('\r'))
            var exitCode: Int? = session.exitCode
            repeat(40) {
                if (exitCode == null) {
                    delay(50)
                    exitCode = session.exitCode
                }
            }
            exitCode ?: error("PRoot session closed but its child exit status was not reaped.")
        } finally {
            session.close()
        }
    }

    private fun validateRootfs(dir: File) {
        check(File(dir, "bin/bash").isFile) { "Debian rootfs validation failed: /bin/bash missing." }
        check(File(dir, "usr/bin/hugin_executor").isFile) { "Debian rootfs validation failed: hugin_executor missing." }
        check(File(dir, "usr/bin/nona").isFile) { "Debian rootfs validation failed: nona missing." }
        check(File(dir, "usr/bin/enblend").isFile) { "Debian rootfs validation failed: enblend missing." }
    }

    private fun extractTarGz(archive: File, destination: File) {
        val process = ProcessBuilder(
            "/system/bin/toybox", "tar", "-xzf", archive.absolutePath, "-C", destination.absolutePath
        ).redirectErrorStream(true).start()
        val output = process.inputStream.bufferedReader().use { it.readText() }
        val code = process.waitFor()
        check(code == 0) { "Rootfs extraction failed ($code): $output" }
    }

    companion object {
        private const val RUNTIME_MANIFEST = "runtime/runtime.json"
        private val startupCleanupDone = java.util.concurrent.atomic.AtomicBoolean(false)
    }
}
