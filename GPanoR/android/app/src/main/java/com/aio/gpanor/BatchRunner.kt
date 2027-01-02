package com.aio.gpanor

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.documentfile.provider.DocumentFile
import com.aio.gpanor.core.NativeCore
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** Stage inputs, run the native batch, then copy finished JPEGs to the selected tree. */
object BatchRunner {
    private const val BUFFER_SIZE = 1 shl 20

    fun queryDisplayName(context: Context, uri: Uri): String? {
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (index >= 0) {
                    val value = cursor.getString(index)
                    if (!value.isNullOrBlank()) return value
                }
            }
        }
        return uri.lastPathSegment
    }

    fun isTiffName(name: String): Boolean {
        val lower = name.lowercase(Locale.ROOT)
        return lower.endsWith(".tif") || lower.endsWith(".tiff")
    }

    fun run(
        context: Context,
        plan: BatchPlan,
        cancel: AtomicBoolean,
        onProgress: (ProgressInfo) -> Unit,
    ): BatchResult {
        val workDir = File(context.cacheDir, "batch-${plan.id}")
        val inputDir = File(workDir, "input").apply { mkdirs() }
        val outputDir = File(workDir, "output").apply { mkdirs() }
        val manifestFile = File(workDir, "manifest.json")

        val usedNames = mutableSetOf<String>()
        val stagedNames = linkedMapOf<String, String>()
        val stagedInputs = mutableListOf<File>()
        var prepared = 0
        for (selection in plan.inputs) {
            if (cancel.get()) return cancelledResult(plan.inputs.size)
            val stageName = uniqueStageName(selection.displayName, usedNames)
            val target = File(inputDir, stageName)
            if (!target.isFile || target.length() == 0L) {
                onProgress(
                    ProgressInfo(
                        total = plan.inputs.size,
                        processed = prepared,
                        current = "Copying ${selection.displayName}",
                        phase = "preparing",
                    )
                )
                if (!copyUriToFile(context, selection.uri, target, cancel)) {
                    return cancelledResult(plan.inputs.size)
                }
            }
            stagedInputs.add(target)
            stagedNames[stageName] = selection.displayName
            prepared += 1
            onProgress(
                ProgressInfo(
                    total = plan.inputs.size,
                    processed = prepared,
                    current = "Prepared ${selection.displayName}",
                    phase = "preparing",
                )
            )
        }

        if (cancel.get()) return cancelledResult(plan.inputs.size)

        NativeCore.resetProgress()
        val manifestResult = AtomicReference<String?>(null)
        val workerError = AtomicReference<Throwable?>(null)
        val worker = Thread({
            try {
                manifestResult.set(
                    NativeCore.runBatch(
                        stagedInputs.map { it.absolutePath }.toTypedArray(),
                        outputDir.absolutePath,
                        manifestFile.absolutePath,
                        true,
                        false,
                        1,
                        "auto",
                    )
                )
            } catch (error: Throwable) {
                workerError.set(error)
            }
        }, "gpanor-native-batch")
        worker.start()

        while (worker.isAlive) {
            if (cancel.get()) NativeCore.cancel()
            parseProgress(NativeCore.pollProgress())?.let(onProgress)
            try {
                worker.join(250)
            } catch (interrupted: InterruptedException) {
                Thread.currentThread().interrupt()
                NativeCore.cancel()
                throw IOException("Batch wait was interrupted")
            }
        }
        worker.join()
        parseProgress(NativeCore.pollProgress())?.let(onProgress)
        workerError.get()?.let { throw it }
        val manifestJson = manifestResult.get()
            ?: throw IOException("Native batch returned no manifest")
        val manifest = JSONObject(manifestJson)

        val tree = DocumentFile.fromTreeUri(context, plan.outputTreeUri)
            ?: throw IOException("Output folder is no longer available")
        if (!tree.canWrite()) throw IOException("Output folder is not writable")
        val entries = manifest.optJSONArray("files")
        if (entries == null) throw IOException("Batch manifest has no file list")

        val outcomes = mutableListOf<OutputOutcome>()
        var succeeded = 0
        var skipped = 0
        var failed = 0
        for (index in 0 until entries.length()) {
            val entry = entries.getJSONObject(index)
            val inputFile = File(entry.optString("input"))
            val inputName = stagedNames[inputFile.name] ?: inputFile.name
            val outputFile = File(entry.optString("output"))
            val outputName = outputFile.name
            val status = entry.optString("status")
            val coreError = entry.optString("error").ifBlank { null }
            onProgress(
                ProgressInfo(
                    total = plan.inputs.size,
                    processed = index,
                    current = "Saving $outputName",
                    phase = "copying",
                    finished = false,
                )
            )

            val outcome = when (status) {
                "success", "skipped_existing" -> {
                    if (!outputFile.isFile) {
                        failed += 1
                        OutputOutcome(inputName, outputName, "failed", "Core output file is missing")
                    } else {
                        val existing = tree.findFile(outputName)
                        if (existing != null && !plan.overwrite) {
                            skipped += 1
                            OutputOutcome(inputName, outputName, "skipped", "Already exists in the output folder")
                        } else {
                            val target = existing ?: tree.createFile("image/jpeg", outputName)
                            if (target == null) {
                                failed += 1
                                OutputOutcome(inputName, outputName, "failed", "Could not create the output file")
                            } else {
                                val copied = runCatching {
                                    context.contentResolver.openOutputStream(target.uri, "wt")
                                        ?.use { output ->
                                            outputFile.inputStream().use { input ->
                                                input.copyTo(output, BUFFER_SIZE)
                                            }
                                        }
                                        ?: throw IOException("Could not open the output file")
                                }
                                if (copied.isSuccess) {
                                    succeeded += 1
                                    OutputOutcome(
                                        inputName,
                                        outputName,
                                        "success",
                                        if (status == "skipped_existing") "Recovered from a previous run" else null,
                                        target.uri,
                                    )
                                } else {
                                    if (existing == null) runCatching { target.delete() }
                                    failed += 1
                                    OutputOutcome(
                                        inputName,
                                        outputName,
                                        "failed",
                                        "Could not save output: ${copied.exceptionOrNull()?.message}",
                                    )
                                }
                            }
                        }
                    }
                }
                "failed" -> {
                    failed += 1
                    OutputOutcome(inputName, outputName, "failed", coreError ?: "Core processing failed")
                }
                "cancelled" -> OutputOutcome(
                    inputName,
                    outputName,
                    "cancelled",
                    coreError ?: "Cancelled before processing",
                )
                else -> {
                    failed += 1
                    OutputOutcome(inputName, outputName, "failed", "Unknown core status: $status")
                }
            }
            outcomes.add(
                outcome.copy(
                    width = entry.intOrNull("width"),
                    height = entry.intOrNull("height"),
                    backend = entry.stringOrNull("backend"),
                    fallbackReason = entry.stringOrNull("fallback_reason"),
                    outputBytes = entry.longOrNull("output_bytes"),
                    durationMs = entry.longOrNull("duration_ms"),
                    warnings = entry.stringList("warnings"),
                )
            )
        }
        val wasCancelled = manifest.optBoolean("cancelled", false)
        return BatchResult(
            total = plan.inputs.size,
            succeeded = succeeded,
            skipped = skipped,
            failed = failed,
            cancelled = wasCancelled || outcomes.any { it.status == "cancelled" },
            outcomes = outcomes,
            manifestSchema = manifest.intOrNull("schema"),
            manifestProfile = manifest.stringOrNull("profile"),
            coreDurationMs = manifest.longOrNull("duration_ms"),
        )
    }

    private fun parseProgress(value: String): ProgressInfo? {
        return runCatching {
            val json = JSONObject(value)
            ProgressInfo(
                total = json.optInt("total"),
                processed = json.optInt("processed"),
                succeeded = json.optInt("succeeded"),
                failed = json.optInt("failed"),
                skipped = json.optInt("skipped"),
                cancelled = json.optInt("cancelled"),
                current = json.optString("current"),
                finished = json.optBoolean("finished"),
                phase = "processing",
            )
        }.getOrNull()
    }

    private fun cancelledResult(total: Int): BatchResult = BatchResult(
        total = total,
        succeeded = 0,
        skipped = 0,
        failed = 0,
        cancelled = true,
        outcomes = emptyList(),
    )

    private fun uniqueStageName(displayName: String, used: MutableSet<String>): String {
        val leaf = displayName.substringAfterLast('/').substringAfterLast('\\').ifBlank { "input.tif" }
        val dot = leaf.lastIndexOf('.')
        val base = if (dot > 0) leaf.substring(0, dot) else leaf
        val extension = if (dot > 0) leaf.substring(dot) else ""
        var candidate = leaf
        var counter = 2
        while (!used.add(candidate.lowercase(Locale.ROOT))) {
            candidate = "${base}_$counter$extension"
            counter += 1
        }
        return candidate
    }

    private fun copyUriToFile(
        context: Context,
        uri: Uri,
        target: File,
        cancel: AtomicBoolean,
    ): Boolean {
        val partial = File(target.parentFile, "${target.name}.part")
        runCatching { partial.delete() }
        val input = context.contentResolver.openInputStream(uri)
            ?: throw IOException("Could not open ${target.name}")
        input.use { source ->
            FileOutputStream(partial).use { output ->
                val buffer = ByteArray(BUFFER_SIZE)
                while (true) {
                    if (cancel.get()) {
                        source.close()
                        output.close()
                        runCatching { partial.delete() }
                        return false
                    }
                    val read = source.read(buffer)
                    if (read < 0) break
                    output.write(buffer, 0, read)
                }
            }
        }
        if (!partial.renameTo(target)) {
            runCatching { partial.delete() }
            throw IOException("Could not finish staging ${target.name}")
        }
        return true
    }
}
