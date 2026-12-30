import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';
import 'package:url_launcher/url_launcher.dart';

import '../backend/update_backend.dart';
import '../rust/api/update.dart';

/// Set by the release workflow (`--dart-define`).
const appVersion = String.fromEnvironment('SYNAPSE_VERSION');

/// Desktop replaces its own bundle (the Rust core does it); Android hands the APK to the
/// system installer through the `synapse/update` channel.
class AppUpdater implements UpdateBackend {
  static const _channel = MethodChannel('synapse/update');

  late final Updater _updater = Updater();
  AppRelease? _found;

  /// Directory the desktop app was unpacked in.
  String get _bundle => File(Platform.resolvedExecutable).parent.path;

  @override
  String get currentVersion => appVersion;

  @override
  Future<AvailableUpdate?> check() async {
    final found = _found = await _updater.check(current: currentVersion);
    if (found == null) return null;
    return AvailableUpdate(
      version: found.version,
      pageUrl: found.pageUrl,
      installable:
          found.packageSize != null &&
          (Platform.isAndroid || canApplyUpdate(bundle: _bundle)),
    );
  }

  @override
  Future<String> download(void Function(double) onProgress) async {
    final size = _found?.packageSize?.toInt() ?? 0;
    // Desktop: a new private directory, as the shared one of the system could be prepared by
    // another user.
    final dir = Platform.isAndroid
        ? '${(await getTemporaryDirectory()).path}/updates'
        : (await Directory.systemTemp.createTemp('synapse-update-')).path;
    final ticks = Timer.periodic(const Duration(milliseconds: 200), (_) {
      if (size > 0) onProgress(_updater.received().toInt() / size);
    });
    try {
      return await _updater.download(dir: dir);
    } finally {
      ticks.cancel();
    }
  }

  @override
  Future<InstallOutcome> install(String package) async {
    if (Platform.isAndroid) {
      final result = await _channel.invokeMethod<String>('install', {
        'path': package,
      });
      return result == 'permission'
          ? InstallOutcome.needsPermission
          : InstallOutcome.handedOver;
    }
    await applyUpdate(package: package, bundle: _bundle);
    // Unpacked by now.
    await File(package).parent.delete(recursive: true);
    return InstallOutcome.restart;
  }

  @override
  set onInstallFailed(void Function(String message) listener) {
    if (!Platform.isAndroid) return;
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'failed') listener('${call.arguments}');
    });
  }

  @override
  Future<void> restart() async => exit(0);

  @override
  Future<void> cleanUp() async {
    if (!Platform.isAndroid) return cleanUpUpdate(bundle: _bundle);
    final dir = Directory('${(await getTemporaryDirectory()).path}/updates');
    if (await dir.exists()) await dir.delete(recursive: true);
  }

  @override
  void openPage(String url) {
    launchUrl(Uri.parse(url), mode: LaunchMode.externalApplication);
  }
}
