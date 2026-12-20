package com.local.purehtml

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

class RecentFilesStore(private val context: Context) {

    data class Item(val uri: String, val name: String, val openedAt: Long)

    private val prefs = context.getSharedPreferences("purehtml", Context.MODE_PRIVATE)

    var items: List<Item> = emptyList()
        private set

    private val maxItems = 6

    init {
        load()
        pruneInvalid()
    }

    private fun load() {
        val raw = prefs.getString("recentFiles", null) ?: return
        try {
            val array = JSONArray(raw)
            val loaded = ArrayList<Item>(array.length())
            for (i in 0 until array.length()) {
                val obj = array.getJSONObject(i)
                loaded.add(
                    Item(
                        uri = obj.getString("uri"),
                        name = obj.optString("name"),
                        openedAt = obj.optLong("openedAt")
                    )
                )
            }
            items = loaded
        } catch (_: Exception) {
            items = emptyList()
        }
    }

    private fun save() {
        val array = JSONArray()
        for (item in items) {
            val obj = JSONObject()
            obj.put("uri", item.uri)
            obj.put("name", item.name)
            obj.put("openedAt", item.openedAt)
            array.put(obj)
        }
        prefs.edit().putString("recentFiles", array.toString()).apply()
    }

    fun add(uri: Uri, displayName: String?) {
        val existing = items.firstOrNull { it.uri == uri.toString() }
        val name = displayName
            ?: existing?.name
            ?: queryDisplayName(uri)
            ?: uri.lastPathSegment
            ?: "Untitled.html"

        val rest = items.filter { it.uri != uri.toString() }
        items = (listOf(Item(uri.toString(), name, System.currentTimeMillis())) + rest).take(maxItems)
        save()
    }

    fun remove(item: Item) {
        items = items.filter { it.uri != item.uri }
        save()
    }

    fun resolve(item: Item): Uri? {
        val uri = Uri.parse(item.uri)
        return if (isReadable(uri)) uri else null
    }

    fun pruneInvalid() {
        val kept = items.filter { isReadable(Uri.parse(it.uri)) }
        if (kept.size != items.size) {
            items = kept
            save()
        }
    }

    fun isReadable(uri: Uri): Boolean {
        return try {
            if (uri.scheme == "file") {
                val path = uri.path ?: return false
                File(path).isFile
            } else {
                context.contentResolver.openInputStream(uri)?.use { true } ?: false
            }
        } catch (_: Exception) {
            false
        }
    }

    fun queryDisplayName(uri: Uri): String? {
        return try {
            if (uri.scheme == "file") {
                uri.lastPathSegment
            } else {
                context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                    ?.use { cursor ->
                        if (cursor.moveToFirst()) {
                            val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            if (index >= 0) cursor.getString(index) else null
                        } else {
                            null
                        }
                    }
            }
        } catch (_: Exception) {
            null
        }
    }
}
