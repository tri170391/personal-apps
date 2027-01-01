package com.aio.un360

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity : FlutterActivity() {
    private var pendingGalleryResult: MethodChannel.Result? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "com.aio.un360/gallery",
        ).setMethodCallHandler { call, result ->
            if (call.method != "pickImage") {
                result.notImplemented()
                return@setMethodCallHandler
            }
            if (pendingGalleryResult != null) {
                result.error("gallery_busy", "A gallery picker is already open.", null)
                return@setMethodCallHandler
            }
            pendingGalleryResult = result
            val picker = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                Intent(MediaStore.ACTION_PICK_IMAGES).apply {
                    // Single selection is the photo picker default. A max of 1
                    // is invalid for EXTRA_PICK_IMAGES_MAX (it is the
                    // multi-select extra and requires a value above 1);
                    // passing it makes the picker return multi-select
                    // ClipData or fail outright on some releases.
                    type = "image/*"
                }
            } else {
                Intent(Intent.ACTION_GET_CONTENT).apply {
                    type = "image/*"
                    addCategory(Intent.CATEGORY_OPENABLE)
                }
            }
            try {
                startActivityForResult(picker, REQUEST_PICK_IMAGE)
            } catch (error: Exception) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    try {
                        startActivityForResult(
                            Intent(Intent.ACTION_GET_CONTENT).apply {
                                type = "image/*"
                                addCategory(Intent.CATEGORY_OPENABLE)
                            },
                            REQUEST_PICK_IMAGE,
                        )
                        return@setMethodCallHandler
                    } catch (_: Exception) {
                    }
                }
                pendingGalleryResult = null
                result.error("gallery_unavailable", "No gallery picker is available on this device.", null)
            }
        }
    }

    @Deprecated("Deprecated in Android API 30, but FlutterActivity still delivers results here.")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST_PICK_IMAGE) {
            super.onActivityResult(requestCode, resultCode, data)
            return
        }
        val result = pendingGalleryResult
        pendingGalleryResult = null
        if (result == null) return
        // Single-selection results normally arrive as data.data, but some
        // picker implementations return the selection as the first ClipData
        // item instead. Read both shapes so choosing a photo always resolves
        // to a readable URI.
        val uri = data?.data
            ?: data?.clipData
                ?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)
                ?.uri
        if (resultCode != Activity.RESULT_OK || uri == null) {
            result.success(null)
            return
        }
        Thread {
            try {
                val picked = copyGalleryImage(uri)
                runOnUiThread { result.success(picked) }
            } catch (error: Exception) {
                runOnUiThread {
                    result.error(
                        "gallery_read_failed",
                        error.message ?: "Could not read the selected photo.",
                        null,
                    )
                }
            }
        }.start()
    }

    private fun copyGalleryImage(uri: Uri): Map<String, String> {
        val rawName = displayName(uri) ?: fallbackName(uri)
        val safeName = rawName
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .ifBlank { fallbackName(uri) }
            .let { if (it == "." || it == "..") fallbackName(uri) else it }
        val directory = File(cacheDir, "un360-gallery")
        if (directory.exists()) {
            directory.listFiles()?.forEach { it.delete() }
        } else {
            directory.mkdirs()
        }
        val destination = File(directory, "${System.currentTimeMillis()}-$safeName")
        contentResolver.openInputStream(uri).use { input ->
            if (input == null) throw IllegalStateException("The selected photo could not be opened.")
            destination.outputStream().use { output -> input.copyTo(output) }
        }
        return mapOf("path" to destination.absolutePath, "name" to safeName)
    }

    private fun displayName(uri: Uri): String? {
        return runCatching {
            contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null,
            )?.use { cursor ->
                if (!cursor.moveToFirst()) return@use null
                val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (index < 0) null else cursor.getString(index)
            }
        }.getOrNull()
    }

    private fun fallbackName(uri: Uri): String {
        return runCatching { contentResolver.getType(uri) }.getOrNull()?.let { type ->
            when (type) {
                "image/png" -> "gallery.png"
                "image/webp" -> "gallery.webp"
                "image/heic" -> "gallery.heic"
                "image/heif" -> "gallery.heif"
                else -> "gallery.jpg"
            }
        } ?: "gallery.jpg"
    }

    companion object {
        private const val REQUEST_PICK_IMAGE = 54321
    }
}
