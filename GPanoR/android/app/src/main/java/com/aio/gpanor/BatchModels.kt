package com.aio.gpanor

import android.net.Uri

data class InputSelection(val uri: Uri, val displayName: String)

data class BatchPlan(
    val id: String,
    val inputs: List<InputSelection>,
    val outputTreeUri: Uri,
    val overwrite: Boolean,
)

data class ProgressInfo(
    val total: Int = 0,
    val processed: Int = 0,
    val succeeded: Int = 0,
    val failed: Int = 0,
    val skipped: Int = 0,
    val cancelled: Int = 0,
    val current: String = "",
    val finished: Boolean = false,
    val phase: String = "processing",
    val fileFraction: Float = 0f,
    val fileActive: Boolean = false,
    val previews: List<OutputPreview> = emptyList(),
)

data class OutputPreview(
    val fileName: String,
    val uri: Uri? = null,
    val cachePath: String? = null,
)

data class OutputOutcome(
    val inputName: String,
    val outputName: String,
    val status: String,
    val message: String? = null,
    val uri: Uri? = null,
    val width: Int? = null,
    val height: Int? = null,
    val backend: String? = null,
    val fallbackReason: String? = null,
    val outputBytes: Long? = null,
    val durationMs: Long? = null,
    val warnings: List<String> = emptyList(),
)

data class BatchResult(
    val total: Int,
    val succeeded: Int,
    val skipped: Int,
    val failed: Int,
    val cancelled: Boolean,
    val outcomes: List<OutputOutcome>,
    val error: String? = null,
    val manifestSchema: Int? = null,
    val manifestProfile: String? = null,
    val coreDurationMs: Long? = null,
)

fun previewsFor(result: BatchResult): List<OutputPreview> =
    result.outcomes
        .asReversed()
        .filter { it.uri != null && (it.status == "success" || it.status == "skipped") }
        .take(2)
        .map { OutputPreview(it.outputName, uri = it.uri) }
