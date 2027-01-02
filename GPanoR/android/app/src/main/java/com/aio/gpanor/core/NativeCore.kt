package com.aio.gpanor.core

/** The Rust core shipped as libgpanor_android.so; paths are app-private files. */
object NativeCore {
    init {
        System.loadLibrary("gpanor_android")
    }

    external fun runBatch(
        inputs: Array<String>,
        inputFds: IntArray,
        outputDir: String,
        manifestPath: String,
        skipExisting: Boolean,
        overwrite: Boolean,
        jobs: Int,
        backend: String,
    ): String

    external fun pollProgress(): String
    external fun resetProgress()
    external fun cancel()
    external fun version(): String
    external fun profileJson(): String
}
