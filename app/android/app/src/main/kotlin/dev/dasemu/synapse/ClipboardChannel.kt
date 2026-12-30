package dev.dasemu.synapse

import android.content.ClipboardManager
import android.content.Context
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/** `synapse/clipboard`: `readHtml` returns the clipboard's HTML as UTF-8 bytes, or null. */
object ClipboardChannel {
    fun register(context: Context, messenger: BinaryMessenger) {
        MethodChannel(messenger, "synapse/clipboard").setMethodCallHandler { call, result ->
            if (call.method == "readHtml") {
                val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = manager.primaryClip
                val item = if (clip != null && clip.itemCount > 0) clip.getItemAt(0) else null
                result.success(item?.htmlText?.toByteArray(Charsets.UTF_8))
            } else {
                result.notImplemented()
            }
        }
    }
}
