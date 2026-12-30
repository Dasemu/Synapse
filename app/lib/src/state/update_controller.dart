import 'dart:async';

import 'package:flutter/foundation.dart';

import '../backend/update_backend.dart';
import '../widgets/pickers.dart' show errorText;
import 'app_service.dart';

/// Preference: false stops looking for updates by itself.
const autoUpdateCheckPref = 'updates.auto';

/// Preference: the version the user chose not to be reminded of.
const dismissedUpdatePref = 'updates.dismissed';

/// Looks for new releases of the app (at start and daily) and installs them when asked.
class UpdateController extends AppService {
  UpdateController(super.app, {this.every = const Duration(hours: 24)});

  final Duration every;

  UpdateBackend? get _backend => app.backend.services.updates;

  /// This build is a release: it can be compared with the published ones.
  bool get supported => _backend?.currentVersion.isNotEmpty ?? false;

  String get currentVersion => _backend?.currentVersion ?? '';

  bool get automatic => app.pref(autoUpdateCheckPref) != false;

  /// The newer release, once a check has found one.
  AvailableUpdate? available;

  bool checking = false;
  bool installing = false;

  /// Fraction downloaded while installing.
  double progress = 0;

  /// What to tell the user, and whether it is a problem.
  String? message;
  bool failed = false;

  Timer? _timer;
  DateTime? _checked;
  bool _disposed = false;

  /// Whether to show the offer outside the settings.
  bool get announce =>
      available != null &&
      (installing || app.pref(dismissedUpdatePref) != available!.version);

  @override
  void start() {
    if (!supported) return;
    _backend!.onInstallFailed = (text) => _say(text, problem: true);
    _backend!.cleanUp().catchError((Object e) {
      debugPrint('update clean up failed: $e');
    });
    _timer = Timer.periodic(every, (_) => _automaticCheck());
    _automaticCheck();
  }

  /// A phone may keep the app in the background for days, without timers.
  @override
  void onResume() {
    final last = _checked;
    if (last != null && DateTime.now().difference(last) >= every) {
      _automaticCheck();
    }
  }

  void _automaticCheck() {
    if (automatic) check(quiet: true);
  }

  /// With [quiet], a failure (offline) goes unsaid and nothing is said if up to date.
  Future<void> check({bool quiet = false}) async {
    if (!supported || checking || installing) return;
    checking = true;
    _checked = DateTime.now();
    message = null;
    failed = false;
    _notify();
    try {
      available = await _backend!.check();
      if (!quiet && available == null) message = 'Synapse is up to date.';
    } catch (e) {
      debugPrint('update check failed: $e');
      if (!quiet) _say(errorText(e), problem: true);
    } finally {
      checking = false;
      _notify();
    }
  }

  void setAutomatic(bool value) {
    app.setPref(autoUpdateCheckPref, value ? null : false);
    _notify();
    if (value) check(quiet: true);
  }

  /// No more reminders of this version; the next one is announced again.
  void dismiss() {
    final version = available?.version;
    if (version != null) app.setPref(dismissedUpdatePref, version);
    _notify();
  }

  void openPage() {
    final update = available;
    if (update != null) _backend!.openPage(update.pageUrl);
  }

  Future<void> install() async {
    final update = available;
    if (update == null || !update.installable || installing) return;
    installing = true;
    progress = 0;
    message = null;
    failed = false;
    _notify();
    try {
      final package = await _backend!.download((done) {
        progress = done.clamp(0, 1);
        _notify();
      });
      progress = 1;
      _notify();
      await _saveEdits();
      switch (await _backend!.install(package)) {
        case InstallOutcome.restart:
          await _backend!.restart();
        case InstallOutcome.handedOver:
          break;
        case InstallOutcome.needsPermission:
          message =
              'Allow Synapse to install apps in the screen that opened, then '
              'press Update again.';
      }
    } catch (e) {
      _say(errorText(e), problem: true);
    } finally {
      installing = false;
      _notify();
    }
  }

  /// Text still waiting for its delayed save.
  Future<void> _saveEdits() async {
    for (final outline in app.queue.outlines.toList()) {
      outline.flushAll();
    }
    await app.queue.idle;
  }

  void _say(String text, {bool problem = false}) {
    message = text;
    failed = problem;
    _notify();
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
