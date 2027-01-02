package com.aio.gpanor

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagnosticsTest {
    private val metadata = DiagnosticMetadata(
        appVersion = "0.1.1",
        appVersionCode = 2L,
        nativeVersion = "0.1.0",
        device = "Test Device",
        android = "14 (API 34)",
        abis = "arm64-v8a",
        profile = "8256 x 6192 -> 7833 x 6216 | 215 deg HFOV",
    )

    @Test
    fun backendSummaryGroupsOnlyReportedBackends() {
        val result = BatchResult(
            total = 3,
            succeeded = 2,
            skipped = 1,
            failed = 0,
            cancelled = false,
            outcomes = listOf(
                OutputOutcome("a.tif", "a.jpg", "success", backend = "gpu-ewa", durationMs = 1500),
                OutputOutcome("b.tif", "b.jpg", "success", backend = "gpu-ewa"),
                OutputOutcome("c.tif", "c.jpg", "skipped", message = "Already exists"),
            ),
        )
        assertEquals("gpu-ewa x2", backendSummary(result))
        assertNull(fallbackSummary(result))
    }

    @Test
    fun fallbackSummaryDeduplicatesReasons() {
        val result = BatchResult(
            total = 2,
            succeeded = 2,
            skipped = 0,
            failed = 0,
            cancelled = false,
            outcomes = listOf(
                OutputOutcome("a.tif", "a.jpg", "success", backend = "cpu-ewa", fallbackReason = "GPU unavailable"),
                OutputOutcome("b.tif", "b.jpg", "success", backend = "cpu-ewa", fallbackReason = "GPU unavailable"),
            ),
        )
        assertEquals("GPU unavailable", fallbackSummary(result))
    }

    @Test
    fun reportIncludesBackendFallbackTimingAndWarnings() {
        val result = BatchResult(
            total = 1,
            succeeded = 1,
            skipped = 0,
            failed = 0,
            cancelled = false,
            outcomes = listOf(
                OutputOutcome(
                    inputName = "DSCF7889.tif",
                    outputName = "DSCF7889.jpg",
                    status = "success",
                    backend = "cpu-ewa",
                    fallbackReason = "GPU unavailable: no adapter",
                    width = 7833,
                    height = 6216,
                    outputBytes = 28_616_081,
                    durationMs = 166_640,
                    warnings = listOf("XMP fallback used"),
                ),
            ),
            manifestSchema = 1,
            manifestProfile = "gpanor-v0",
            coreDurationMs = 166_640,
        )
        val report = buildDiagnosticReport(metadata, 180, null, result)
        assertTrue(report.contains("GPanoR diagnostics"))
        assertTrue(report.contains("App: 0.1.1 (2)"))
        assertTrue(report.contains("Native core: 0.1.0"))
        assertTrue(report.contains("Manifest: schema=1 profile=gpanor-v0"))
        assertTrue(report.contains("Backend: cpu-ewa x1"))
        assertTrue(report.contains("Fallback: GPU unavailable: no adapter"))
        assertTrue(report.contains("dimensions: 7833 x 6216"))
        assertTrue(report.contains("output: 27.29 MiB"))
        assertTrue(report.contains("duration: 2m 46.6s"))
        assertTrue(report.contains("warnings:"))
        assertTrue(report.contains("XMP fallback used"))
    }

    @Test
    fun reportWithoutResultKeepsError() {
        val report = buildDiagnosticReport(metadata, 5, "service failed", null)
        assertTrue(report.contains("Error: service failed"))
        assertTrue(report.contains("Manifest: not available"))
        assertTrue(report.contains("Elapsed: 5.00 s"))
    }

    @Test
    fun formatsMillisecondsAndBytes() {
        assertEquals("999 ms", formatMilliseconds(999))
        assertEquals("1.50 s", formatMilliseconds(1500))
        assertEquals("2m 46.6s", formatMilliseconds(166_640))
        assertEquals("1024 bytes", formatBytes(1024))
        assertEquals("1.00 MiB", formatBytes(1024 * 1024))
    }
}
