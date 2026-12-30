package dev.dasemu.synapse

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import kotlin.concurrent.thread

/**
 * The `synapse/update` channel: installs the APK that Dart downloaded and verified. Android
 * only accepts it if it is signed with the key of the installed app.
 */
object UpdateChannel {
    private var channel: MethodChannel? = null

    fun register(activity: Activity, messenger: BinaryMessenger) {
        channel = MethodChannel(messenger, "synapse/update").apply {
            setMethodCallHandler { call, result ->
                val path = call.argument<String>("path")
                when {
                    call.method != "install" -> result.notImplemented()
                    path == null -> result.error("update", "no package", null)
                    // Before Android 8 the installer asks by itself.
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                        !activity.packageManager.canRequestPackageInstalls() -> {
                        activity.startActivity(
                            Intent(
                                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:${activity.packageName}"),
                            ),
                        )
                        result.success("permission")
                    }
                    else -> install(activity.applicationContext, File(path), result)
                }
            }
        }
    }

    /** Copies the APK into an installer session, off the main thread: it is large. */
    private fun install(context: Context, apk: File, result: MethodChannel.Result) {
        val main = Handler(Looper.getMainLooper())
        thread {
            try {
                val installer = context.packageManager.packageInstaller
                val params = PackageInstaller.SessionParams(
                    PackageInstaller.SessionParams.MODE_FULL_INSTALL,
                )
                params.setAppPackageName(context.packageName)
                val id = installer.createSession(params)
                installer.openSession(id).use { session ->
                    session.openWrite("synapse.apk", 0, apk.length()).use { out ->
                        apk.inputStream().use { it.copyTo(out) }
                        session.fsync(out)
                    }
                    // The system adds the result to the intent, so it must be mutable.
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                            PendingIntent.FLAG_MUTABLE
                        } else {
                            0
                        }
                    val done = PendingIntent.getBroadcast(
                        context,
                        id,
                        Intent(context, UpdateReceiver::class.java),
                        flags,
                    )
                    session.commit(done.intentSender)
                }
                main.post { result.success("started") }
            } catch (e: Exception) {
                main.post { result.error("update", e.message, null) }
            }
        }
    }

    fun failed(message: String) {
        channel?.invokeMethod("failed", message)
    }
}

/** What the installer says about the session: ask the user, or why it failed. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
                context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            PackageInstaller.STATUS_SUCCESS -> {}
            // The user said no: nothing to report.
            PackageInstaller.STATUS_FAILURE_ABORTED -> {}
            else -> UpdateChannel.failed(
                "Android could not install the update: " +
                    (intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "unknown error"),
            )
        }
    }
}
