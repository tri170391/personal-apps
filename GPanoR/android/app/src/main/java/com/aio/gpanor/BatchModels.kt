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

val ACTIVE_BATCH_PHASES = setOf("preparing", "processing", "copying")

data class BatchState(
    val phase: String,
    val planId: String,
    val total: Int = 0,
    val processed: Int = 0,
    val succeeded: Int = 0,
    val skipped: Int = 0,
    val failed: Int = 0,
    val current: String = "",
    val startedAtMs: Long = 0L,
    val finishedAtMs: Long? = null,
    val error: String? = null,
    val cancelled: Boolean = false,
    val result: BatchResult? = null,
) {
    val isActive: Boolean get() = phase in ACTIVE_BATCH_PHASES
}
