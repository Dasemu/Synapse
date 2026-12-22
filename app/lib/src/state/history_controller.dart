import 'dart:async';

import '../backend/history_backend.dart';
import '../widgets/pickers.dart' show errorText;
import 'app_service.dart';

/// Automatic snapshots, page versions and restore: state and background work behind the UI.
///
/// Snapshots are on unless the user turns them off. A failure never stops the app: it is
/// kept in [error] (shown in settings) and announced once.
class HistoryController extends AppService {
  HistoryController(super.app);

  /// Where the push token lives in [AppState.secrets].
  static const tokenSecret = 'history.pushToken';

  /// How often the policy is checked.
  static const tickEvery = Duration(seconds: 30);

  /// Longer than the editor's save debounce, so text typed just before hiding is included.
  static const hideDelay = Duration(milliseconds: 500);

  HistoryBackend? get backend => app.backend.services.history;

  bool get enabled => app.pref('history.enabled') != false;
  int get minMinutes => _minutes('history.minMinutes', 5);
  int get maxMinutes => _minutes('history.maxMinutes', 60);
  int get idleMinutes => _minutes('history.idleMinutes', 2);
  String get remoteUrl => _text('history.remoteUrl', '');
  String get remoteBranch => _text('history.remoteBranch', 'main');
  String get remoteUser => _text('history.remoteUser', '');

  int _minutes(String key, int fallback) {
    final v = app.pref(key);
    return v is int && v >= 0 ? v : fallback;
  }

  String _text(String key, String fallback) {
    final v = app.pref(key);
    return v is String && v.isNotEmpty ? v : fallback;
  }

  /// Why the last snapshot failed; null once one works again.
  String? error;

  /// Bumped when the list of snapshots may have changed.
  int revision = 0;

  Timer? _timer;
  Timer? _hide;
  Future<bool>? _running;
  bool _started = false;
  bool _disposed = false;

  @override
  void start() {
    _started = true;
    _schedule();
    tick();
  }

  void _schedule() {
    _timer?.cancel();
    _timer = _started && enabled && backend != null
        ? Timer.periodic(tickEvery, (_) => tick())
        : null;
  }

  void setEnabled(bool on) {
    app.setPref('history.enabled', on ? null : false);
    if (!on) error = null;
    _schedule();
    _changed();
    if (on && _started) tick();
  }

  void setIntervals({int? minMinutes, int? maxMinutes}) {
    if (minMinutes != null) app.setPref('history.minMinutes', minMinutes);
    if (maxMinutes != null) app.setPref('history.maxMinutes', maxMinutes);
    _changed();
  }

  /// Snapshots if it is time to; skipped while another snapshot runs.
  Future<void> tick() async {
    if (!enabled || _running != null) return;
    await _take(
      (b) => b.maybeSnapshot(
        minSecs: minMinutes * 60,
        maxSecs: maxMinutes * 60,
        idleSecs: idleMinutes * 60,
      ),
    );
  }

  /// Takes a snapshot right away (also with automatic snapshots off); false if it failed.
  Future<bool> snapshotNow() async {
    while (_running != null) {
      await _running;
    }
    return _take((b) => b.snapshot());
  }

  Future<bool> _take(Future<HistorySnapshot?> Function(HistoryBackend) take) {
    final b = backend;
    if (b == null) return Future.value(false);
    final done = () async {
      try {
        await app.queue.idle;
        final taken = await take(b);
        final recovered = error != null;
        error = null;
        if (taken != null) revision++;
        if (taken != null || recovered) _changed();
        return true;
      } catch (e) {
        final first = error == null;
        error = errorText(e);
        _changed();
        if (first && !_disposed) {
          app.showNotice('Could not back up your notes: $error');
        }
        return false;
      }
    }();
    _running = done;
    return done.whenComplete(() => _running = null);
  }

  @override
  void onHide() {
    if (!enabled) return;
    _hide?.cancel();
    _hide = Timer(hideDelay, snapshotNow);
  }

  @override
  void onResume() {
    _hide?.cancel();
    tick();
  }

  /// Puts every page back as it was at [rev]. Throws if it fails.
  Future<HistoryRestore> restoreGraph(String rev) =>
      _restore((b) => b.restoreGraph(rev));

  /// Puts one page back as it was at [rev]. Throws if it fails.
  Future<HistoryRestore> restorePage(String title, String rev) =>
      _restore((b) => b.restorePage(title, rev));

  Future<HistoryRestore> _restore(
    Future<HistoryRestore> Function(HistoryBackend) restore,
  ) async {
    final b = backend!;
    // In the write queue: after pending edits, and before any made meanwhile.
    final report = await app.queue.run(() => restore(b), report: false);
    revision++;
    _changed();
    app.reload();
    return report;
  }

  /// Saves where to push; an empty [token] keeps the saved one. Credentials in the URL are
  /// refused, as preferences are not secret.
  Future<void> saveRemote({
    required String url,
    required String branch,
    required String user,
    String token = '',
  }) async {
    final u = url.trim();
    if (u.isNotEmpty) {
      final uri = Uri.tryParse(u);
      if (uri == null || !(uri.isScheme('http') || uri.isScheme('https'))) {
        throw 'Use an http(s) repository URL.';
      }
      if (uri.userInfo.isNotEmpty) {
        throw 'Put the user and token in their own fields, not in the URL.';
      }
    }
    if (token.isNotEmpty) await app.secrets.write(tokenSecret, token);
    app.setPref('history.remoteUrl', u.isEmpty ? null : u);
    app.setPref(
      'history.remoteBranch',
      branch.trim().isEmpty ? null : branch.trim(),
    );
    app.setPref('history.remoteUser', user.trim().isEmpty ? null : user.trim());
    _changed();
  }

  Future<bool> hasToken() async =>
      (await app.secrets.read(tokenSecret))?.isNotEmpty ?? false;

  Future<void> forgetToken() async {
    await app.secrets.delete(tokenSecret);
    _changed();
  }

  /// Snapshots what is pending and pushes to the saved remote. Throws if it fails.
  Future<HistoryPush> push() async {
    final b = backend!;
    if (remoteUrl.isEmpty) throw 'No remote repository is set.';
    if (!await snapshotNow()) throw error ?? 'The snapshot failed.';
    return b.push(
      url: remoteUrl,
      branch: remoteBranch,
      username: remoteUser,
      token: await app.secrets.read(tokenSecret),
    );
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    _hide?.cancel();
    super.dispose();
  }
}
