package dev.dasemu.synapse

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        CaptureChannel.register(this, flutterEngine.dartExecutor.binaryMessenger)
        ClipboardChannel.register(applicationContext, flutterEngine.dartExecutor.binaryMessenger)
        UpdateChannel.register(this, flutterEngine.dartExecutor.binaryMessenger)
        SecretStoreChannel(applicationContext, flutterEngine.dartExecutor.binaryMessenger)
    }
}
