package com.aio.un360

import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.IOException

class MainActivity : FlutterActivity() {
    private var pendingGalleryResult: MethodChannel.Result? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "com.aio.un360/gallery",
        ).setMethodCallHandler { call, result ->
            if (call.method == "saveImage") {
                val path = call.argument<String>("path")
                val name = call.argument<String>("name")
                if (path.isNullOrBlank()) {
                    result.error("gallery_invalid_path", "No image path was provided.", null)
                    return@setMethodCallHandler
                }
                Thread {
                    try {
                        saveGalleryImage(path, name)
                        runOnUiThread { result.success(true) }
                    } catch (error: SecurityException) {
                        runOnUiThread {
                            result.error(
                                "gallery_permission_denied",
                                "Allow photo access to save images to the gallery.",
                                null,
                            )
                        }
                    } catch (error: Exception) {
                        runOnUiThread {
                            result.error(
                                "gallery_save_failed",
                                error.message ?: "Could not save the image to the gallery.",
                                null,
                            )
                        }
                    }
                }.start()
                return@setMethodCallHandler
            }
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

    private fun saveGalleryImage(path: String, name: String?) {
        val source = File(path)
        if (!source.isFile) {
            throw IOException("The exported image file is unavailable.")
        }
        val rawName = (name ?: "")
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .trim()
            .let { if (it.isEmpty() || it == "." || it == "..") "un-360.jpg" else it }
        val displayName = if (rawName.endsWith(".jpg", ignoreCase = true) ||
            rawName.endsWith(".jpeg", ignoreCase = true)
        ) {
            rawName
        } else {
            "$rawName.jpg"
        }
        val collection = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, displayName)
            put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg")
            put(
                MediaStore.Images.Media.RELATIVE_PATH,
                Environment.DIRECTORY_PICTURES + File.separator + "Un-360",
            )
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val destination = contentResolver.insert(collection, values)
            ?: throw IOException("The gallery could not create a new image entry.")
        try {
            val output = contentResolver.openOutputStream(destination)
                ?: throw IOException("The gallery image could not be opened for writing.")
            output.use { stream ->
                source.inputStream().use { input -> input.copyTo(stream) }
            }
            values.clear()
            values.put(MediaStore.Images.Media.IS_PENDING, 0)
            contentResolver.update(destination, values, null, null)
        } catch (error: Exception) {
            runCatching { contentResolver.delete(destination, null, null) }
            throw error
        }
    }

    companion object {
        private const val REQUEST_PICK_IMAGE = 54321
    }
}
