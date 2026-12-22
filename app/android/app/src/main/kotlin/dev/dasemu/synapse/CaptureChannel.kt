package dev.dasemu.synapse

import android.content.Context
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import org.json.JSONObject

/**
 * The `synapse/capture` channel: hands what [ShareActivity] received to Dart. A share stays in
 * the inbox until Dart has saved it and calls `discard`.
 */
object CaptureChannel {
    private var channel: MethodChannel? = null

    fun inbox(context: Context) = File(context.filesDir, "capture_inbox")

    fun register(context: Context, messenger: BinaryMessenger) {
        val inbox = inbox(context.applicationContext)
        channel = MethodChannel(messenger, "synapse/capture").apply {
            setMethodCallHandler { call, result ->
                when (call.method) {
                    "takePending" -> result.success(
                        mapOf("capture" to false, "shares" to pending(inbox)),
                    )
                    "discard" -> {
                        val id = call.argument<String>("id")
                        // A plain directory name only: never delete outside the inbox.
                        if (id != null && id == File(id).name && id != "..") {
                            File(inbox, id).deleteRecursively()
                        }
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
        }
    }

    /** Tells a running app that there is something in the inbox. Call on the main thread. */
    fun notifyPending() {
        channel?.invokeMethod("pending", null)
    }

    /** Complete shares, oldest first. `share.json` is written last, so partial ones are skipped. */
    private fun pending(inbox: File): List<Map<String, Any?>> {
        val dirs = inbox.listFiles()?.sortedBy { it.name } ?: return emptyList()
        return dirs.mapNotNull { dir ->
            val manifest = File(dir, "share.json")
            if (!manifest.isFile) return@mapNotNull null
            val json = JSONObject(manifest.readText())
            val files = json.getJSONArray("files")
            mapOf(
                "id" to dir.name,
                "title" to json.optString("title"),
                "text" to json.optString("text"),
                "failed" to json.optInt("failed"),
                "files" to (0 until files.length()).map { i ->
                    val f = files.getJSONObject(i)
                    mapOf(
                        "path" to File(dir, f.getString("file")).absolutePath,
                        "name" to f.getString("name"),
                        "mime" to f.optString("mime"),
                    )
                },
            )
        }
    }
}
