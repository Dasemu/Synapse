import '../rust/api/graph.dart';
import '../rust/api/history.dart';

export '../rust/api/history.dart'
    show HistoryPageVersion, HistoryPush, HistoryRestore, HistorySnapshot;

/// Automatic snapshots, page versions and restore (`synapse-history`). Null in [GraphServices] when unavailable.
abstract class HistoryBackend {
  /// Takes a snapshot now; null when nothing changed.
  Future<HistorySnapshot?> snapshot();

  /// Snapshots if the intervals say so (called periodically).
  Future<HistorySnapshot?> maybeSnapshot({
    required int minSecs,
    required int maxSecs,
    required int idleSecs,
  });

  /// Newest first.
  Future<List<HistorySnapshot>> snapshots({required int limit});

  /// Snapshots that changed the page titled [title], newest first.
  Future<List<HistoryPageVersion>> pageHistory(String title);

  /// Unified diff of what snapshot [rev] changed in the page.
  Future<String> diffPage(String title, String rev);

  Future<HistoryRestore> restorePage(String title, String rev);
  Future<HistoryRestore> restoreGraph(String rev);

  /// Pushes to an `http(s)` Git remote; the token is only used for this call.
  Future<HistoryPush> push({
    required String url,
    required String branch,
    required String username,
    String? token,
  });
}

HistoryBackend? openHistoryBackend(SynapseGraph graph) =>
    FfiHistoryBackend(graph);

class FfiHistoryBackend implements HistoryBackend {
  FfiHistoryBackend(this._graph);

  final SynapseGraph _graph;
  Future<HistoryService>? _opened;

  /// Opened on first use; a failure is reported and tried again next time.
  Future<HistoryService> get _service async {
    try {
      return await (_opened ??= HistoryService.open(graph: _graph));
    } catch (_) {
      _opened = null;
      rethrow;
    }
  }

  @override
  Future<HistorySnapshot?> snapshot() async => (await _service).snapshot();

  @override
  Future<HistorySnapshot?> maybeSnapshot({
    required int minSecs,
    required int maxSecs,
    required int idleSecs,
  }) async => (await _service).maybeSnapshot(
    minSecs: minSecs,
    maxSecs: maxSecs,
    idleSecs: idleSecs,
  );

  @override
  Future<List<HistorySnapshot>> snapshots({required int limit}) async =>
      (await _service).snapshots(limit: limit);

  @override
  Future<List<HistoryPageVersion>> pageHistory(String title) async =>
      (await _service).pageHistory(title: title);

  @override
  Future<String> diffPage(String title, String rev) async =>
      (await _service).diffPage(title: title, rev: rev);

  @override
  Future<HistoryRestore> restorePage(String title, String rev) async =>
      (await _service).restorePage(title: title, rev: rev);

  @override
  Future<HistoryRestore> restoreGraph(String rev) async =>
      (await _service).restoreGraph(rev: rev);

  @override
  Future<HistoryPush> push({
    required String url,
    required String branch,
    required String username,
    String? token,
  }) async => (await _service).push(
    url: url,
    branch: branch,
    username: username,
    token: token,
  );
}
