import 'dart:async';

import '../backend/sync_backend.dart';
import '../widgets/pickers.dart' show errorText;
import 'app_service.dart';

/// Name of the server's update token in the keystore.
const serverUpdateTokenSecret = 'sync.update_token';

/// Updates the sync server from the app and follows how it goes, also while the settings are
/// closed. The update runs on the server: this only starts it and asks about it.
class ServerUpdateController extends AppService {
  ServerUpdateController(
    super.app, {
    this.pollEvery = const Duration(seconds: 5),
    this.maxMisses = 60,
  });

  /// The server accepts 20 update requests a minute, from all devices together.
  final Duration pollEvery;

  /// Polls in a row without a running server before giving up (5 minutes).
  final int maxMisses;

  SyncBackend? get _backend => app.backend.services.sync;

  /// The server all of this is about.
  String _url = '';

  /// The version it runs; null while unknown.
  String? version;

  /// An update was started (here or on another device) and has not ended.
  bool running = false;

  /// Waiting for the server: no other action until it answers.
  bool busy = false;

  /// What to tell the user, and whether it is a problem.
  String? message;
  bool failed = false;

  /// End of the output of the server's update script.
  String log = '';

  bool hasToken = false;

  String? _versionBefore;
  int _misses = 0;
  bool _loadFailed = false;
  Timer? _timer;
  bool _disposed = false;

  /// Reads the version of the server at [url] and, with a saved token, whether it is updating.
  Future<void> load(String url) async {
    if (_backend == null) return;
    if (url != _url) _reset(url);
    if (running || busy) return;
    try {
      final token = await _savedToken();
      hasToken = token != null;
      final found = await _backend!.serverVersion(url);
      if (url != _url || running || busy) return;
      version = found;
      // The server answers again: an old complaint about that no longer applies.
      if (_loadFailed) {
        message = null;
        failed = _loadFailed = false;
      }
      if (token != null) {
        final now = await _backend!.updateStatus(url, token);
        if (url != _url || running || busy) return;
        if (now.phase == ServerUpdatePhase.running) {
          _versionBefore = version;
          _follow(token, now);
        }
      }
    } catch (e) {
      if (url != _url) return;
      _say(errorText(e), problem: true);
      _loadFailed = true;
    }
    _notify();
  }

  /// Starts an update of the server at [url]. An empty [typed] uses the saved token.
  Future<void> update(String url, String typed) async {
    if (_backend == null) return;
    if (url != _url) _reset(url);
    if (running || busy) return;
    busy = true;
    message = null;
    failed = false;
    log = '';
    _notify();
    try {
      final token = typed.isNotEmpty ? typed : await _savedToken();
      if (token == null) {
        _say('Enter the update token of the server.', problem: true);
        return;
      }
      _versionBefore = version = await _backend!.serverVersion(url);
      final reply = await _backend!.startUpdate(url, token);
      if (url != _url) return;
      final problem = _refusal(reply.phase);
      if (problem != null) {
        _say(problem, problem: true);
        return;
      }
      if (typed.isNotEmpty) {
        await app.secrets.write(serverUpdateTokenSecret, typed);
        hasToken = true;
      }
      _follow(token, reply);
    } catch (e) {
      _say(errorText(e), problem: true);
    } finally {
      busy = false;
      _notify();
    }
  }

  static String? _refusal(ServerUpdatePhase phase) => switch (phase) {
    ServerUpdatePhase.disabled =>
      'This server does not accept updates from the app: set SYNAPSE_UPDATE_TOKEN on it '
          '(docs/server.md).',
    ServerUpdatePhase.unauthorized => 'The server refused the update token.',
    ServerUpdatePhase.rateLimited => 'The server was asked to update a moment ago. Wait a minute and try again.',
    ServerUpdatePhase.unreachable => 'The server does not answer.',
    _ => null,
  };

  void _follow(String token, ServerUpdate first) {
    running = true;
    failed = false;
    _misses = 0;
    message = 'Updating the server. Building it can take several minutes.';
    _apply(token, first);
  }

  void _schedule(String token) {
    _timer?.cancel();
    _timer = Timer(pollEvery, () => _poll(token));
  }

  Future<void> _poll(String token) async {
    final url = _url;
    ServerUpdate next;
    try {
      next = await _backend!.updateStatus(url, token);
    } catch (e) {
      if (_disposed || url != _url) return;
      if (++_misses >= maxMisses) {
        _finish(errorText(e), problem: true);
      } else {
        _schedule(token);
      }
      return;
    }
    if (_disposed || url != _url) return;
    await _apply(token, next);
  }

  Future<void> _apply(String token, ServerUpdate next) async {
    if (next.logTail.isNotEmpty) log = next.logTail;
    switch (next.phase) {
      case ServerUpdatePhase.running:
        _misses = 0;
      case ServerUpdatePhase.rateLimited:
        break;
      case ServerUpdatePhase.succeeded:
        message = 'Installed. The server is restarting…';
        _misses++;
      case ServerUpdatePhase.unreachable:
        _misses++;
      // A new process knows of no update: the server has restarted.
      case ServerUpdatePhase.idle:
        return _restarted();
      case ServerUpdatePhase.upToDate:
        return _finish('The server was already up to date.');
      case ServerUpdatePhase.failed:
        return _finish(
          'The update failed. The server keeps running the version it had.',
          problem: true,
        );
      case ServerUpdatePhase.disabled || ServerUpdatePhase.unauthorized:
        return _finish(_refusal(next.phase)!, problem: true);
    }
    if (_misses >= maxMisses) {
      return _finish(
        'The server has not come back. Check it on the machine it runs on.',
        problem: true,
      );
    }
    _schedule(token);
    _notify();
  }

  Future<void> _restarted() async {
    final url = _url;
    String? found;
    try {
      found = await _backend!.serverVersion(url);
    } catch (_) {
      // Shown without the version.
    }
    if (_disposed || url != _url) return;
    version = found;
    _finish(
      found == null
          ? 'The server has restarted.'
          : found != _versionBefore
          ? 'Server updated to $found.'
          : 'The server has restarted and runs version $found.',
    );
  }

  void _finish(String text, {bool problem = false}) {
    _timer?.cancel();
    running = false;
    _say(text, problem: problem);
    _notify();
  }

  void _say(String text, {bool problem = false}) {
    _loadFailed = false;
    message = text;
    failed = problem;
  }

  void _reset(String url) {
    _timer?.cancel();
    _url = url;
    version = null;
    message = null;
    log = '';
    running = failed = false;
  }

  Future<String?> _savedToken() async {
    final saved = await app.secrets.read(serverUpdateTokenSecret);
    return saved == null || saved.isEmpty ? null : saved;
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
