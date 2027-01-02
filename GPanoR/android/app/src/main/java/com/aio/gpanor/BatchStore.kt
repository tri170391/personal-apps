package com.aio.gpanor

import android.content.Context
import android.net.Uri
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException

/** Small atomic JSON files that let a batch survive activity or process death. */
object BatchStore {
    private const val PLAN_FILE = "active-plan.json"
    private const val STATE_FILE = "batch-state.json"

    fun writePlan(context: Context, plan: BatchPlan) {
        writeAtomic(File(context.filesDir, PLAN_FILE), plan.toJson().toString())
    }

    fun readPlan(context: Context): BatchPlan? {
        val file = File(context.filesDir, PLAN_FILE)
        if (!file.isFile) return null
        return runCatching { planFromJson(JSONObject(file.readText())) }.getOrNull()
    }

    fun clearPlan(context: Context) {
        runCatching { File(context.filesDir, PLAN_FILE).delete() }
    }

    fun writeState(context: Context, state: BatchState) {
        writeAtomic(File(context.filesDir, STATE_FILE), state.toJson().toString())
    }

    fun readState(context: Context): BatchState? {
        val file = File(context.filesDir, STATE_FILE)
        if (!file.isFile) return null
        return runCatching { stateFromJson(JSONObject(file.readText())) }.getOrNull()
    }

    fun clearState(context: Context) {
        runCatching { File(context.filesDir, STATE_FILE).delete() }
    }

    private fun writeAtomic(target: File, text: String) {
        target.parentFile?.mkdirs()
        val temporary = File(target.parentFile, "${target.name}.tmp")
        temporary.writeText(text)
        if (!temporary.renameTo(target)) {
            target.delete()
            if (!temporary.renameTo(target)) {
                temporary.delete()
                throw IOException("Could not write ${target.name}")
            }
        }
    }

    private fun BatchPlan.toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("outputTreeUri", outputTreeUri.toString())
        put("overwrite", overwrite)
        put(
            "inputs",
            JSONArray().apply {
                inputs.forEach { item ->
                    put(
                        JSONObject().apply {
                            put("uri", item.uri.toString())
                            put("name", item.displayName)
                        }
                    )
                }
            },
        )
    }

    private fun planFromJson(json: JSONObject): BatchPlan {
        val array = json.getJSONArray("inputs")
        val inputs = ArrayList<InputSelection>(array.length())
        for (index in 0 until array.length()) {
            val item = array.getJSONObject(index)
            inputs.add(InputSelection(Uri.parse(item.getString("uri")), item.getString("name")))
        }
        return BatchPlan(
            id = json.getString("id"),
            inputs = inputs,
            outputTreeUri = Uri.parse(json.getString("outputTreeUri")),
            overwrite = json.optBoolean("overwrite", false),
        )
    }

    private fun BatchState.toJson(): JSONObject = JSONObject().apply {
        put("phase", phase)
        put("planId", planId)
        put("total", total)
        put("processed", processed)
        put("succeeded", succeeded)
        put("skipped", skipped)
        put("failed", failed)
        put("current", current)
        put("startedAtMs", startedAtMs)
        finishedAtMs?.let { put("finishedAtMs", it) }
        error?.let { put("error", it) }
        put("cancelled", cancelled)
        result?.let { put("result", it.toJson()) }
    }

    private fun stateFromJson(json: JSONObject): BatchState = BatchState(
        phase = json.getString("phase"),
        planId = json.optString("planId"),
        total = json.optInt("total"),
        processed = json.optInt("processed"),
        succeeded = json.optInt("succeeded"),
        skipped = json.optInt("skipped"),
        failed = json.optInt("failed"),
        current = json.optString("current"),
        startedAtMs = json.optLong("startedAtMs"),
        finishedAtMs = json.optLong("finishedAtMs").takeIf { json.has("finishedAtMs") },
        error = json.optString("error").ifBlank { null },
        cancelled = json.optBoolean("cancelled", false),
        result = json.optJSONObject("result")?.let(::resultFromJson),
    )

    private fun BatchResult.toJson(): JSONObject = JSONObject().apply {
        put("total", total)
        put("succeeded", succeeded)
        put("skipped", skipped)
        put("failed", failed)
        put("cancelled", cancelled)
        put(
            "outcomes",
            JSONArray().apply {
                outcomes.forEach { outcome ->
                    put(
                        JSONObject().apply {
                            put("inputName", outcome.inputName)
                            put("outputName", outcome.outputName)
                            put("status", outcome.status)
                            outcome.message?.let { put("message", it) }
                            outcome.uri?.let { put("uri", it.toString()) }
                            outcome.width?.let { put("width", it) }
                            outcome.height?.let { put("height", it) }
                            outcome.backend?.let { put("backend", it) }
                            outcome.fallbackReason?.let { put("fallbackReason", it) }
                            outcome.outputBytes?.let { put("outputBytes", it) }
                            outcome.durationMs?.let { put("durationMs", it) }
                            if (outcome.warnings.isNotEmpty()) {
                                put("warnings", JSONArray().apply { outcome.warnings.forEach { put(it) } })
                            }
                        }
                    )
                }
            },
        )
        error?.let { put("error", it) }
        manifestSchema?.let { put("manifestSchema", it) }
        manifestProfile?.let { put("manifestProfile", it) }
        coreDurationMs?.let { put("coreDurationMs", it) }
    }

    private fun resultFromJson(json: JSONObject): BatchResult {
        val array = json.optJSONArray("outcomes") ?: JSONArray()
        val outcomes = ArrayList<OutputOutcome>(array.length())
        for (index in 0 until array.length()) {
            val item = array.getJSONObject(index)
            outcomes.add(
                OutputOutcome(
                    inputName = item.optString("inputName"),
                    outputName = item.optString("outputName"),
                    status = item.optString("status"),
                    message = item.optString("message").ifBlank { null },
                    uri = item.optString("uri").ifBlank { null }?.let(Uri::parse),
                    width = item.intOrNull("width"),
                    height = item.intOrNull("height"),
                    backend = item.stringOrNull("backend"),
                    fallbackReason = item.stringOrNull("fallbackReason"),
                    outputBytes = item.longOrNull("outputBytes"),
                    durationMs = item.longOrNull("durationMs"),
                    warnings = item.stringList("warnings"),
                )
            )
        }
        return BatchResult(
            total = json.optInt("total"),
            succeeded = json.optInt("succeeded"),
            skipped = json.optInt("skipped"),
            failed = json.optInt("failed"),
            cancelled = json.optBoolean("cancelled", false),
            outcomes = outcomes,
            error = json.optString("error").ifBlank { null },
            manifestSchema = json.intOrNull("manifestSchema"),
            manifestProfile = json.stringOrNull("manifestProfile"),
            coreDurationMs = json.longOrNull("coreDurationMs"),
        )
    }
}
