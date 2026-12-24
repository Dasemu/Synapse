import 'package:synapse/src/backend/sync_backend.dart';

SyncSnapshot snapshot({
  SyncPhase phase = SyncPhase.idle,
  String? message,
  int pendingOps = 0,
  int refusedAssets = 0,
  bool readOnly = false,
  int remoteChanges = 0,
}) => SyncSnapshot(
  phase: phase,
  message: message,
  pendingOps: pendingOps,
  quarantinedOps: 0,
  skippedAssets: 0,
  failedBlobs: 0,
  refusedAssets: refusedAssets,
  readOnly: readOnly,
  remoteChanges: remoteChanges,
);

class FakeSync implements SyncBackend {
  final calls = <String>[];
  SyncSnapshot current = snapshot();

  /// Thrown by [connect] and [test] when set.
  Object? failure;

  @override
  Future<void> connect(
    String url,
    String graphId,
    String token, {
    bool allowUnencrypted = false,
  }) async {
    if (failure != null) throw failure!;
    if (allowUnencrypted) locked = null;
    if (locked != null) throw Exception('only syncs encrypted');
    calls.add('connect $url $graphId $token');
  }

  /// The encrypted graph the local one is bound to.
  String? locked;

  @override
  String? encryptedGraph() => locked;

  /// Encrypted graphs on the fake server: id → passphrase. Their key is `key-<id>`.
  final graphs = <String, String>{};

  @override
  Future<void> connectEncrypted(
    String url,
    String graphId,
    String token,
    String key, {
    required bool setup,
  }) async {
    if (failure != null) throw failure!;
    if (!setup && locked != null && locked != graphId) {
      throw Exception('moved to $locked');
    }
    locked = graphId;
    calls.add('connectEncrypted $url $graphId $token $key');
  }

  @override
  Future<String> createEncrypted(
    String url,
    String graphId,
    String token,
    String passphrase,
  ) async {
    if (failure != null) throw failure!;
    calls.add('createEncrypted $graphId');
    if (graphs.putIfAbsent(graphId, () => passphrase) != passphrase) {
      throw Exception('already encrypted with another passphrase');
    }
    return 'key-$graphId';
  }

  @override
  Future<String> unlock(
    String url,
    String graphId,
    String token,
    String passphrase,
  ) async {
    if (failure != null) throw failure!;
    calls.add('unlock $graphId');
    if (graphs[graphId] != passphrase) throw Exception('wrong passphrase');
    return 'key-$graphId';
  }

  @override
  Future<void> setPassphrase(
    String url,
    String graphId,
    String token,
    String key,
    String passphrase,
  ) async {
    if (failure != null) throw failure!;
    calls.add('setPassphrase $graphId $key');
    graphs[graphId] = passphrase;
  }

  @override
  Future<void> disconnect() async => calls.add('disconnect');

  @override
  Future<SyncProbe> test(String url, String graphId, String token) async {
    if (failure != null) throw failure!;
    final encrypted = graphs.containsKey(graphId);
    return SyncProbe(
      graphExists: encrypted,
      readOnly: false,
      encrypted: encrypted,
    );
  }

  String version = '1.2.1';

  /// What the update requests answer, in order; the last one repeats.
  final updates = <ServerUpdate>[];

  ServerUpdate _update() => updates.length > 1
      ? updates.removeAt(0)
      : updates.firstOrNull ??
            const ServerUpdate(phase: ServerUpdatePhase.idle, logTail: '');

  @override
  Future<String> serverVersion(String url) async => version;

  @override
  Future<ServerUpdate> startUpdate(String url, String token) async {
    calls.add('startUpdate $url $token');
    return _update();
  }

  @override
  Future<ServerUpdate> updateStatus(String url, String token) async =>
      _update();

  @override
  Future<void> syncNow() async => calls.add('syncNow');

  @override
  void trigger() => calls.add('trigger');

  @override
  SyncSnapshot status() => current;
}
