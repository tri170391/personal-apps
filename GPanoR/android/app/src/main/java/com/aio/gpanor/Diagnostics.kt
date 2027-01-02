package com.aio.gpanor

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import com.aio.gpanor.core.NativeCore
import java.util.Locale

data class DiagnosticMetadata(
    val appVersion: String,
    val appVersionCode: Long,
    val nativeVersion: String,
    val device: String,
    val android: String,
    val abis: String,
    val profile: String,
)

@Suppress("DEPRECATION")
internal fun loadDiagnosticMetadata(context: Context, profile: String): DiagnosticMetadata {
    val packageInfo = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.packageManager.getPackageInfo(
                context.packageName,
                PackageManager.PackageInfoFlags.of(0L),
            )
        } else {
            context.packageManager.getPackageInfo(context.packageName, 0)
        }
    }.getOrNull()
    val nativeVersion = runCatching { NativeCore.version() }.getOrDefault("unavailable")
    return DiagnosticMetadata(
        appVersion = packageInfo?.versionName ?: "unknown",
        appVersionCode = packageInfo?.longVersionCode ?: 0L,
        nativeVersion = nativeVersion,
        device = "${Build.MANUFACTURER} ${Build.MODEL}".trim(),
        android = "${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})",
        abis = Build.SUPPORTED_ABIS.joinToString(", ").ifBlank { "unknown" },
        profile = profile,
    )
}

/** Compact backend result for the finished screen; null when no file reported one. */
internal fun backendSummary(result: BatchResult?): String? {
    val counts = result?.outcomes
        ?.mapNotNull { it.backend?.takeIf(String::isNotBlank) }
        ?.groupingBy { it }
        ?.eachCount()
        ?: return null
    if (counts.isEmpty()) return null
    return counts.entries.joinToString(", ") { "${it.key} x${it.value}" }
}

internal fun fallbackSummary(result: BatchResult?): String? {
    return result?.outcomes
        ?.mapNotNull { it.fallbackReason?.takeIf(String::isNotBlank) }
        ?.distinct()
        ?.joinToString(" | ")
        ?.ifBlank { null }
}

internal fun formatMilliseconds(milliseconds: Long): String {
    if (milliseconds < 1000L) return "$milliseconds ms"
    if (milliseconds < 60_000L) return String.format(Locale.US, "%.2f s", milliseconds / 1000.0)
    val minutes = milliseconds / 60_000L
    val seconds = (milliseconds % 60_000L) / 1000.0
    return String.format(Locale.US, "%dm %.1fs", minutes, seconds)
}

internal fun formatBytes(bytes: Long): String {
    val mib = bytes / (1024.0 * 1024.0)
    return if (mib >= 1.0) {
        String.format(Locale.US, "%.2f MiB", mib)
    } else {
        "$bytes bytes"
    }
}

internal fun buildDiagnosticReport(
    metadata: DiagnosticMetadata,
    elapsedSeconds: Long,
    error: String?,
    result: BatchResult?,
): String {
    val lines = mutableListOf(
        "GPanoR diagnostics",
        "App: ${metadata.appVersion} (${metadata.appVersionCode})",
        "Native core: ${metadata.nativeVersion}",
        "Device: ${metadata.device}",
        "Android: ${metadata.android}",
        "ABIs: ${metadata.abis}",
        "Profile: ${metadata.profile}",
        "Elapsed: ${formatMilliseconds(elapsedSeconds * 1000L)}",
    )
    if (!error.isNullOrBlank()) lines += "Error: $error"
    if (result == null) {
        lines += "Manifest: not available"
        return lines.joinToString("\n")
    }
    lines += "Manifest: schema=${result.manifestSchema ?: "?"} profile=${result.manifestProfile ?: "?"}"
    lines += "Result: total=${result.total} saved=${result.succeeded} skipped=${result.skipped} failed=${result.failed} cancelled=${result.cancelled}"
    result.coreDurationMs?.let { lines += "Core batch time: ${formatMilliseconds(it)}" }
    lines += "Backend: ${backendSummary(result) ?: "not reported"}"
    fallbackSummary(result)?.let { lines += "Fallback: $it" }
    result.error?.let { lines += "Result error: $it" }
    lines += "Files:"
    result.outcomes.forEachIndexed { index, outcome ->
        lines += ""
        lines += "${index + 1}. ${outcome.outputName} [${outcome.status}]"
        lines += "   input: ${outcome.inputName}"
        outcome.message?.let { lines += "   message: $it" }
        outcome.backend?.let { lines += "   backend: $it" }
        outcome.fallbackReason?.let { lines += "   fallback: $it" }
        if (outcome.width != null && outcome.height != null) {
            lines += "   dimensions: ${outcome.width} x ${outcome.height}"
        }
        outcome.outputBytes?.let { lines += "   output: ${formatBytes(it)}" }
        outcome.durationMs?.let { lines += "   duration: ${formatMilliseconds(it)}" }
        if (outcome.warnings.isNotEmpty()) {
            lines += "   warnings:"
            outcome.warnings.forEach { warning -> lines += "     - $warning" }
        }
    }
    return lines.joinToString("\n")
}
