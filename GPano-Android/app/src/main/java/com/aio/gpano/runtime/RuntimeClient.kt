package com.aio.gpano.runtime

import android.content.Context
import kotlinx.coroutines.CancellationException

/** Compatibility-shaped adapter for the existing GPano processing workflow. */
object RuntimeClient {
    data class Result(val exitCode: Int, val stdout: String, val stderr: String = "", val internalError: String? = null) {
        val ok: Boolean get() = exitCode == 0 && internalError == null
        fun summary(): String = buildString {
            if (stdout.isNotBlank()) append(stdout.trim())
            if (stderr.isNotBlank()) { if (isNotEmpty()) append('\n'); append(stderr.trim()) }
            internalError?.let { if (isNotEmpty()) append('\n'); append(it) }
            if (isEmpty()) append("GPano Android runtime command exited with code $exitCode")
        }
    }

    data class Job(val script: String, val args: Array<String>)

    suspend fun runBatch(
        context: Context,
        jobs: List<Job>,
        maxConcurrent: Int,
        timeoutMs: Long = 60 * 60 * 1000L,
        onOutput: suspend (String) -> Unit = {}
    ): Result = try {
        val result = RuntimeManager(context).runScripts(
            jobs.map { RuntimeManager.BatchScript(it.script, it.args) }, maxConcurrent, timeoutMs, onOutput
        )
        Result(result.exitCode, result.output)
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result(-1, "", internalError = "Batch runtime: ${e.message ?: e::class.java.simpleName}")
    }

    fun installed(context: Context): Boolean = RuntimeManager(context).isInstalled()
    fun permissionGranted(context: Context): Boolean = true

    suspend fun run(
        context: Context,
        script: String,
        args: Array<String> = emptyArray(),
        label: String,
        timeoutMs: Long = 30 * 60 * 1000L
    ): Result = try {
        val result = RuntimeManager(context).runScript(script, args, timeoutMs)
        Result(result.exitCode, result.output)
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result(-1, "", internalError = "$label: ${e.message ?: e::class.java.simpleName}")
    }
}
