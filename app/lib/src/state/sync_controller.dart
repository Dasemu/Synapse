import 'dart:async';
import 'dart:math';

import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter/widgets.dart' show EditableText, FocusManager;

import '../backend/sync_backend.dart';
import '../widgets/pickers.dart' show errorText;
import 'app_service.dart';
import 'app_state.dart';

/// Name of the token in the keystore.
const syncTokenSecret = 'sync.token';

/// Name of the key of an encrypted graph in the keystore.
String syncKeySecret(String graphId) => 'sync.key.$graphId';

/// Name of the keystore entry with the id of the encrypted graph that this installation uses.
const syncEncryptedSecret = 'sync.encrypted';

/// Shortest passphrase accepted for a new encrypted graph (also checked in Rust).
const minPassphraseLength = 12;

/// Replication with a self-hosted server: state and background work behind the UI.
///
/// The client runs in Rust; this polls its status while the app is visible. When remote
/// changes arrive the views are refreshed, but never while a text field has focus or a write
/// is queued, so nothing being typed is lost.
class SyncController extends AppService {
  SyncController(
    super.app, {
    this.pollEvery = const Duration(seconds: 1),
    this.reloadEvery = const Duration(seconds: 10),
    this.isEditing = _textFieldHasFocus,
  });

  final Duration pollEvery;

  /// Least time between refreshes of the views while a sync is still bringing changes.
  final Duration reloadEvery;
  final bool Function() isEditing;

  SyncBackend? get backend => app.backend.services.sync;

  bool get enabled => app.pref('sync.enabled') == true;
  String get url => app.pref('sync.url') as String? ?? '';
  String get graphId => _locked ?? app.pref('sync.graph') as String? ?? '';

  /// The saved graph is end-to-end encrypted. While this is set nothing is sent unencrypted,
  /// even if the key is missing.
  bool get encrypted => _locked != null || app.pref('sync.encrypted') == true;

  /// What [SyncBackend.encryptedGraph] said last. It wins over the preferences, which another
  /// instance of the app may have overwritten with older ones.
  String? _locked;

  /// What the keystore says about it. Unlike the graph and the preferences, it does not go back
  /// when an older copy of the notes is restored.
  String? _remembered;

  /// Syncing unencrypted needs the user to confirm it.
  bool get needsConsent => encrypted || _remembered != null;

  /// The unencrypted graph that the encrypted one replaced: it is still on the server.
  String? get oldPlainGraph => app.pref('sync.plain_graph') as String?;

  /// Unsaved values of the settings form (they survive the view being rebuilt). Passphrases
  /// are not among them.
  String? draftUrl, draftGraph;
  bool? draftEncrypted;
  String draftToken = '';

  /// Last polled state; null while not connected.
  SyncSnapshot? snapshot;

  /// Why the last action failed.
  String? error;

  /// A token is stored in the keystore.
  bool hasToken = false;

  /// The key of the saved encrypted graph is in the keystore.
  bool hasKey = false;

  bool busy = false;

  bool _connected = false;
  bool _hidden = false;
  bool _stale = false;
  bool _disposed = false;
  int _seenChanges = 0;
  Timer? _poll;

  bool get connected => _connected;

  @override
  void start() {
    if (backend == null) return;
    app.queue.revision.addListener(_localWrite);
    _readLock();
    if (!enabled) return;
    (encrypted ? enableEncrypted(url, graphId, '') : enable(url, graphId, ''))
        .ignore();
  }

  /// Reads the keystore to know whether a token and a key are already saved.
  Future<void> loadSecrets() async {
    _readLock();
    try {
      _remembered = await _secret(syncEncryptedSecret);
      hasToken = (await app.secrets.read(syncTokenSecret))?.isNotEmpty ?? false;
      hasKey = encrypted && await _savedKey(graphId) != null;
    } catch (e) {
      error = _describe(e);
    }
    _notify();
  }

  void _readLock() {
    try {
      _locked = backend?.encryptedGraph();
    } catch (e) {
      error = _describe(e);
    }
  }

  /// Connects unencrypted with these settings and saves them. An empty [token] keeps the
  /// saved one. If the notes were synced encrypted on this device ([needsConsent]) it needs
  /// [allowUnencrypted]: only after the user confirms it.
  Future<bool> enable(
    String url,
    String graphId,
    String token, {
    bool allowUnencrypted = false,
  }) => _action(() async {
    url = url.trim();
    graphId = graphId.trim();
    final remembered = _remembered = await _secret(syncEncryptedSecret);
    if (graphId == remembered || encrypted && graphId == this.graphId) {
      throw const _UserError(
        'This graph is encrypted. To sync without encryption, use another graph ID.',
      );
    }
    if (remembered != null && !encrypted && !allowUnencrypted) {
      throw _UserError(
        'This device syncs its notes encrypted, as the graph "$remembered", but these notes '
        'and settings are from before that. Nothing was sent. Turn on encryption and join '
        'that graph, or enable sync here to confirm that you want it without encryption.',
      );
    }
    final used = await _token(token);
    if (remembered != null && allowUnencrypted) {
      await app.secrets.delete(syncEncryptedSecret);
      _remembered = null;
    }
    await backend!.connect(
      url,
      graphId,
      used,
      allowUnencrypted: allowUnencrypted,
    );
    await _saveConnection(url, graphId, token, encrypted: false);
  });

  /// Connects to an encrypted graph and saves the settings. With a [passphrase] it creates
  /// the graph ([create]) or joins it (a recovery key works too); without one it uses the key
  /// in the keystore.
  Future<bool> enableEncrypted(
    String url,
    String graphId,
    String token, {
    String passphrase = '',
    bool create = false,
  }) => _action(() async {
    url = url.trim();
    graphId = graphId.trim();
    final used = await _token(token);
    final String key;
    if (passphrase.isEmpty) {
      final saved = await _savedKey(graphId);
      if (saved == null) {
        if (graphId == this.graphId) hasKey = false;
        throw const _UserError(
          'The key of this graph is not on this device. Join it with its passphrase.',
        );
      }
      key = saved;
    } else {
      key = create
          ? await backend!.createEncrypted(url, graphId, used, passphrase)
          : await backend!.unlock(url, graphId, used, passphrase);
      // Before anything is sent: without the key saved there is no going on.
      await app.secrets.write(syncKeySecret(graphId), key);
      await app.secrets.write(syncEncryptedSecret, graphId);
    }
    await backend!.connectEncrypted(
      url,
      graphId,
      used,
      key,
      setup: passphrase.isNotEmpty,
    );
    // Only now: old settings may have been refused.
    if (await _secret(syncEncryptedSecret) != graphId) {
      await app.secrets.write(syncEncryptedSecret, graphId);
    }
    _remembered = graphId;
    await _saveConnection(url, graphId, token, encrypted: true);
  });

  /// Keeps the settings of the connection just started.
  Future<void> _saveConnection(
    String url,
    String graphId,
    String token, {
    required bool encrypted,
  }) async {
    _connected = true;
    _seenChanges = 0;
    if (token.isNotEmpty) {
      try {
        await app.secrets.write(syncTokenSecret, token);
      } catch (_) {
        await _disconnect();
        rethrow;
      }
    }
    hasToken = true;
    hasKey = encrypted;
    draftUrl = draftGraph = null;
    draftEncrypted = null;
    draftToken = '';
    final before = app.pref('sync.graph') as String? ?? '';
    if (encrypted &&
        app.pref('sync.encrypted') != true &&
        before.isNotEmpty &&
        before != graphId) {
      app.setPref('sync.plain_graph', before);
    }
    app
      ..setPref('sync.encrypted', encrypted ? true : null)
      ..setPref('sync.url', url)
      ..setPref('sync.graph', graphId);
    // Each one writes them all.
    final saved = app.setPref('sync.enabled', true);
    poll();
    _startPolling();
    if (!saved) {
      throw const _UserError(
        'Sync is on, but these settings could not be saved: the app will not remember them '
        'when it is opened again. Check the disk space and the permissions of its folder.',
      );
    }
  }

  /// Changes the passphrase of the saved graph. Works on any device that has the key, also
  /// when the old passphrase is lost.
  Future<bool> changePassphrase(String passphrase) => _action(() async {
    final key = await recoveryKey();
    await backend!.setPassphrase(
      url,
      graphId,
      await _token(''),
      key,
      passphrase,
    );
    if (_connected) backend!.trigger();
  });

  /// The key of the saved graph, for the user to keep in a safe place.
  Future<String> recoveryKey() async {
    final key = await _savedKey(graphId);
    if (key == null) {
      throw const _UserError('The key of this graph is not on this device.');
    }
    return key;
  }

  /// Removes the key from this device; the passphrase is needed to sync again.
  Future<bool> forgetKey() => _action(() async {
    await app.secrets.delete(syncKeySecret(graphId));
    hasKey = false;
  });

  /// The user knows that the old graph has to be deleted on the server.
  void dismissOldPlainGraph() {
    app.setPref('sync.plain_graph', null);
    _notify();
  }

  Future<bool> disable() => _action(() async {
    final saved = app.setPref('sync.enabled', null);
    await _disconnect();
    if (!saved) {
      throw const _UserError(
        'Sync is off, but this could not be saved: it will be on again when the app is '
        'opened. Check the disk space and the permissions of its folder.',
      );
    }
  });

  Future<bool> forgetToken() => _action(() async {
    await app.secrets.delete(syncTokenSecret);
    hasToken = false;
  });

  /// Returns a message for the user, or null if the check failed (see [error]).
  Future<String?> test(String url, String graphId, String token) async {
    String? message;
    await _action(() async {
      final probe = await backend!.test(
        url.trim(),
        graphId.trim(),
        await _token(token),
      );
      message = probe.encrypted
          ? 'Connection works. The graph is encrypted: join it with its passphrase.'
          : !probe.graphExists
          ? 'Connection works. The graph will be created on the server.'
          : probe.readOnly
          ? 'Connection works. This token is read-only.'
          : 'Connection works.';
    });
    return message;
  }

  Future<bool> syncNow() => _action(() async {
    try {
      await backend!.syncNow();
    } finally {
      poll();
    }
  });

  /// A random graph id (to type on the other devices).
  static String newGraphId() {
    final random = Random.secure();
    return [for (var i = 0; i < 16; i++) random.nextInt(16).toRadixString(16)]
        .join();
  }

  /// Runs since the views were last refreshed; null before the first time.
  Stopwatch? _sinceReload;

  /// Reads the client's state and refreshes the views if remote changes arrived.
  void poll() {
    if (!_connected || _disposed) return;
    final next = backend!.status();
    if (next.remoteChanges != _seenChanges) {
      _seenChanges = next.remoteChanges;
      _stale = true;
      // Another device may have installed or removed a module.
      unawaited(app.modules.load(onlyIfChanged: true));
    }
    if (next != snapshot) {
      snapshot = next;
      _notify();
    }
    // A long download brings changes all the time: show them now and then, and at the end.
    final wait =
        next.phase == SyncPhase.syncing &&
        _sinceReload != null &&
        _sinceReload!.elapsed < reloadEvery;
    // The settings view shows no notes: reloading it would only scroll it to the top.
    if (_stale &&
        !wait &&
        app.queue.isIdle &&
        app.route is! SettingsRoute &&
        !isEditing()) {
      _stale = false;
      _sinceReload = Stopwatch()..start();
      app.graphChangedElsewhere();
    }
  }

  @override
  void onHide() {
    _hidden = true;
    _poll?.cancel();
    if (_connected) backend!.trigger();
  }

  @override
  void onResume() {
    _hidden = false;
    if (!_connected) return;
    _startPolling();
    // Also retries at once if the client was backing off; failures show in the status.
    backend!.syncNow().then((_) => poll(), onError: (Object _) => poll());
  }

  @override
  void dispose() {
    _disposed = true;
    _poll?.cancel();
    app.queue.revision.removeListener(_localWrite);
    if (_connected) backend!.disconnect().ignore();
    super.dispose();
  }

  void _localWrite() {
    if (_connected) backend!.trigger();
  }

  void _startPolling() {
    _poll?.cancel();
    if (!_hidden) _poll = Timer.periodic(pollEvery, (_) => poll());
  }

  Future<void> _disconnect() async {
    _poll?.cancel();
    _connected = false;
    snapshot = null;
    await backend!.disconnect();
  }

  Future<String> _token(String typed) async {
    if (typed.isNotEmpty) return typed;
    final saved = await _secret(syncTokenSecret);
    if (saved == null) {
      throw const _UserError('Enter a token.');
    }
    return saved;
  }

  Future<String?> _savedKey(String graphId) => _secret(syncKeySecret(graphId));

  Future<String?> _secret(String name) async {
    final value = await app.secrets.read(name);
    return value == null || value.isEmpty ? null : value;
  }

  Future<bool> _action(Future<void> Function() run) async {
    if (backend == null || busy) return false;
    busy = true;
    error = null;
    _notify();
    var ok = true;
    try {
      await run();
    } catch (e) {
      error = _describe(e);
      ok = false;
    }
    _readLock();
    busy = false;
    _notify();
    return ok;
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  static String _describe(Object e) =>
      e is PlatformException ? e.message ?? e.code : errorText(e);

  static bool _textFieldHasFocus() {
    final context = FocusManager.instance.primaryFocus?.context;
    return context != null &&
        (context.widget is EditableText ||
            context.findAncestorWidgetOfExactType<EditableText>() != null);
  }
}

class _UserError implements Exception {
  const _UserError(this.message);
  final String message;

  @override
  String toString() => message;
}

/// Whether [url] sends the token and the notes unencrypted over a network that is not
/// private: `http://` to anything but this machine, a LAN or a VPN.
bool isInsecureUrl(String url) {
  final uri = Uri.tryParse(url.trim());
  if (uri == null || uri.scheme != 'http' || uri.host.isEmpty) return false;
  final host = uri.host.toLowerCase();
  if (host.contains(':')) {
    // IPv6: loopback, unique local (fc00::/7) and link local (fe80::/10).
    return !(host == '::1' || RegExp(r'^(f[cd]|fe[89ab])').hasMatch(host));
  }
  final ip = RegExp(r'^(\d+)\.(\d+)\.\d+\.\d+$').firstMatch(host);
  if (ip != null) {
    final a = int.parse(ip[1]!), b = int.parse(ip[2]!);
    return !(a == 10 ||
        a == 127 ||
        (a == 172 && b >= 16 && b < 32) ||
        (a == 192 && b == 168) ||
        (a == 169 && b == 254) ||
        // Carrier-grade NAT range, used by Tailscale.
        (a == 100 && b >= 64 && b < 128));
  }
  // Single-label names and private suffixes only resolve locally.
  return host.contains('.') &&
      !const [
        '.local',
        '.lan',
        '.internal',
        '.home.arpa',
        '.localhost',
      ].any(host.endsWith);
}
