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
)

data class BatchResult(
    val total: Int,
    val succeeded: Int,
    val skipped: Int,
    val failed: Int,
    val cancelled: Boolean,
    val outcomes: List<OutputOutcome>,
    val error: String? = null,
)
