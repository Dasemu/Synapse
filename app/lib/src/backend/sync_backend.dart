import '../rust/api/graph.dart';
import '../rust/api/sync.dart';

export '../rust/api/sync.dart'
    show ServerUpdate, ServerUpdatePhase, SyncPhase, SyncProbe, SyncSnapshot;

/// Replication with a self-hosted server (`synapse-sync`). Null in [GraphServices] when unavailable.
abstract class SyncBackend {
  /// Starts syncing in the background, replacing any previous connection. Refused if this graph
  /// only syncs encrypted ([encryptedGraph]), unless [allowUnencrypted]: the user decided so.
  Future<void> connect(
    String url,
    String graphId,
    String token, {
    bool allowUnencrypted = false,
  });

  /// The id of the encrypted graph this one syncs with, or null. Kept in the graph itself: it
  /// holds even if the preferences were lost or are out of date.
  String? encryptedGraph();

  /// Like [connect], for an end-to-end encrypted graph: nothing leaves this device
  /// unencrypted, whatever the server says. Refused if this graph syncs with another encrypted
  /// one, or with another key, unless [setup]: the user has just created or joined this one.
  Future<void> connectEncrypted(
    String url,
    String graphId,
    String token,
    String key, {
    required bool setup,
  });

  /// Creates an encrypted graph and returns its key. If another device did it first with the
  /// same passphrase, returns that key.
  Future<String> createEncrypted(
    String url,
    String graphId,
    String token,
    String passphrase,
  );

  /// The key of an existing encrypted graph, from its passphrase or recovery key.
  Future<String> unlock(
    String url,
    String graphId,
    String token,
    String passphrase,
  );

  /// Changes the passphrase; the key stays the same.
  Future<void> setPassphrase(
    String url,
    String graphId,
    String token,
    String key,
    String passphrase,
  );

  Future<void> disconnect();

  /// Checks the server and the token without changing anything.
  Future<SyncProbe> test(String url, String graphId, String token);

  /// The version the server runs.
  Future<String> serverVersion(String url);

  /// Asks the server to update itself. [token] is its update token, not a sync token.
  Future<ServerUpdate> startUpdate(String url, String token);

  Future<ServerUpdate> updateStatus(String url, String token);

  /// Runs a full cycle now and waits for it.
  Future<void> syncNow();

  /// Asks for a sync soon (after local edits).
  void trigger();

  SyncSnapshot status();
}

class FfiSyncBackend implements SyncBackend {
  FfiSyncBackend(this._service);
  final SyncService _service;

  @override
  Future<void> connect(
    String url,
    String graphId,
    String token, {
    bool allowUnencrypted = false,
  }) => _service.connect(
    url: url,
    graphId: graphId,
    token: token,
    allowUnencrypted: allowUnencrypted,
  );
  @override
  String? encryptedGraph() => _service.encryptedGraph();
  @override
  Future<void> connectEncrypted(
    String url,
    String graphId,
    String token,
    String key, {
    required bool setup,
  }) => _service.connectEncrypted(
    url: url,
    graphId: graphId,
    token: token,
    key: key,
    setup: setup,
  );
  @override
  Future<String> createEncrypted(
    String url,
    String graphId,
    String token,
    String passphrase,
  ) => _service.createEncrypted(
    url: url,
    graphId: graphId,
    token: token,
    passphrase: passphrase,
  );
  @override
  Future<String> unlock(
    String url,
    String graphId,
    String token,
    String passphrase,
  ) => _service.unlock(
    url: url,
    graphId: graphId,
    token: token,
    passphrase: passphrase,
  );
  @override
  Future<void> setPassphrase(
    String url,
    String graphId,
    String token,
    String key,
    String passphrase,
  ) => _service.setPassphrase(
    url: url,
    graphId: graphId,
    token: token,
    key: key,
    passphrase: passphrase,
  );
  @override
  Future<void> disconnect() => _service.disconnect();
  @override
  Future<SyncProbe> test(String url, String graphId, String token) =>
      _service.test(url: url, graphId: graphId, token: token);
  @override
  Future<String> serverVersion(String url) => _service.serverVersion(url: url);
  @override
  Future<ServerUpdate> startUpdate(String url, String token) =>
      _service.startUpdate(url: url, token: token);
  @override
  Future<ServerUpdate> updateStatus(String url, String token) =>
      _service.updateStatus(url: url, token: token);
  @override
  Future<void> syncNow() => _service.syncNow();
  @override
  void trigger() => _service.trigger();
  @override
  SyncSnapshot status() => _service.status();
}

SyncBackend? openSyncBackend(SynapseGraph graph) =>
    FfiSyncBackend(SyncService.open(graph: graph));
