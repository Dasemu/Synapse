package dev.dasemu.synapse

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import android.widget.Toast
import java.io.File
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

/**
 * Share target. It runs in the sharing app's task, so it must not host a second Flutter engine:
 * it copies what was shared into the inbox (while its URI permission lasts) and brings the main
 * activity, running or not, to the front.
 */
class ShareActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Recreated (rotation): the first instance is already copying.
        if (savedInstanceState != null) return finish()
        val title = intent.getStringExtra(Intent.EXTRA_SUBJECT).orEmpty()
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
        val uris = sharedUris(intent)
        Thread {
            val saved = runCatching { save(title, text, uris) }.getOrDefault(false)
            runOnUiThread {
                if (saved) {
                    startActivity(
                        Intent(this, MainActivity::class.java).addFlags(
                            Intent.FLAG_ACTIVITY_NEW_TASK or
                                Intent.FLAG_ACTIVITY_CLEAR_TOP or
                                Intent.FLAG_ACTIVITY_SINGLE_TOP,
                        ),
                    )
                    CaptureChannel.notifyPending()
                } else {
                    Toast.makeText(this, "Synapse could not read what was shared", Toast.LENGTH_LONG)
                        .show()
                }
                finish()
            }
        }.start()
    }

    @Suppress("DEPRECATION")
    private fun sharedUris(intent: Intent): List<Uri> = when (intent.action) {
        Intent.ACTION_SEND ->
            listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
        Intent.ACTION_SEND_MULTIPLE ->
            intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        else -> emptyList()
    }

    /** False when there is nothing to keep. */
    private fun save(title: String, text: String, uris: List<Uri>): Boolean {
        val id = "${System.currentTimeMillis()}-${UUID.randomUUID()}"
        val dir = File(CaptureChannel.inbox(this), id)
        check(dir.mkdirs())
        val files = JSONArray()
        var failed = 0
        uris.forEachIndexed { i, uri ->
            // Only content providers of other apps: a `file:` URI or one of ours could
            // make us copy our private files into the graph.
            val foreign = uri.scheme == "content" &&
                uri.authority?.startsWith(packageName) != true
            val copied = foreign && runCatching {
                // Kept under its own name: that is the asset's original name in the graph.
                val name = displayName(uri).replace(Regex("[/\\\\\\x00]"), "_").takeLast(100)
                val target = File(File(dir, "$i").apply { check(mkdirs()) }, name)
                contentResolver.openInputStream(uri)!!.use { input ->
                    target.outputStream().use { input.copyTo(it) }
                }
                files.put(
                    JSONObject()
                        .put("file", "$i/$name")
                        .put("name", name)
                        .put("mime", contentResolver.getType(uri).orEmpty()),
                )
            }.isSuccess
            if (!copied) failed++
        }
        if (files.length() == 0 && text.isBlank()) {
            dir.deleteRecursively()
            return false
        }
        val manifest = JSONObject()
            .put("title", title)
            .put("text", text)
            .put("failed", failed)
            .put("files", files)
        val partial = File(dir, "share.json.part")
        partial.writeText(manifest.toString())
        check(partial.renameTo(File(dir, "share.json")))
        return true
    }

    /** The provider's file name, with an extension when it has none. */
    private fun displayName(uri: Uri): String {
        val name = contentResolver
            .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
            ?: "image"
        if (name.contains('.')) return name
        val ext = MimeTypeMap.getSingleton()
            .getExtensionFromMimeType(contentResolver.getType(uri))
        return if (ext == null) name else "$name.$ext"
    }
}
