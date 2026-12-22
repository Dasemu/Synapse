import '../rust/api/graph.dart';
import '../rust/api/sync.dart';

export '../rust/api/sync.dart' show SyncPhase, SyncProbe, SyncSnapshot;

/// Replication with a self-hosted server (`synapse-sync`). Null in [GraphServices] when unavailable.
abstract class SyncBackend {
  /// Starts syncing in the background, replacing any previous connection.
  Future<void> connect(String url, String graphId, String token);

  Future<void> disconnect();

  /// Checks the server and the token without changing anything.
  Future<SyncProbe> test(String url, String graphId, String token);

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
  Future<void> connect(String url, String graphId, String token) =>
      _service.connect(url: url, graphId: graphId, token: token);
  @override
  Future<void> disconnect() => _service.disconnect();
  @override
  Future<SyncProbe> test(String url, String graphId, String token) =>
      _service.test(url: url, graphId: graphId, token: token);
  @override
  Future<void> syncNow() => _service.syncNow();
  @override
  void trigger() => _service.trigger();
  @override
  SyncSnapshot status() => _service.status();
}

SyncBackend? openSyncBackend(SynapseGraph graph) =>
    FfiSyncBackend(SyncService.open(graph: graph));
