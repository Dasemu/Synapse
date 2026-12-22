package dev.dasemu.synapse

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.security.KeyStore
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Channel `synapse/secrets`: values are encrypted with an AES-GCM key that never leaves the
 * Android Keystore; only the ciphertext is stored, in preferences excluded from backups
 * (res/xml/backup_rules.xml and data_extraction_rules.xml).
 */
class SecretStoreChannel(context: Context, messenger: BinaryMessenger) {
    private val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())

    init {
        MethodChannel(messenger, "synapse/secrets").setMethodCallHandler(::handle)
    }

    private fun handle(call: MethodCall, result: MethodChannel.Result) {
        val name = call.argument<String>("name")
        val value = call.argument<String>("value")
        if (call.method !in listOf("read", "write", "delete")) {
            result.notImplemented()
            return
        }
        if (name == null || (call.method == "write" && value == null)) {
            result.error("bad_args", "missing argument", null)
            return
        }
        worker.execute {
            try {
                val out: String? = when (call.method) {
                    "read" -> read(name)
                    "write" -> {
                        write(name, value!!)
                        null
                    }
                    else -> {
                        check(prefs.edit().remove(name).commit()) { "could not save preferences" }
                        null
                    }
                }
                main.post { result.success(out) }
            } catch (e: Exception) {
                // Only the exception type: never anything that could carry the value.
                main.post { result.error("keystore", "Android Keystore: ${e.javaClass.simpleName}", null) }
            }
        }
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    /** Stored as `base64(iv):base64(ciphertext)`; the name is bound as associated data. */
    private fun write(name: String, value: String) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(name.toByteArray())
        val data = cipher.doFinal(value.toByteArray())
        val stored = encode(cipher.iv) + ":" + encode(data)
        check(prefs.edit().putString(name, stored).commit()) { "could not save preferences" }
    }

    private fun read(name: String): String? {
        val stored = prefs.getString(name, null) ?: return null
        val (iv, data) = stored.split(":", limit = 2).map { Base64.decode(it, Base64.NO_WRAP) }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, iv))
        cipher.updateAAD(name.toByteArray())
        return String(cipher.doFinal(data))
    }

    private fun encode(bytes: ByteArray) = Base64.encodeToString(bytes, Base64.NO_WRAP)

    private companion object {
        const val PREFS = "synapse_secrets"
        const val KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "synapse.secrets"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
    }
}
