import 'package:synapse/src/backend/history_backend.dart';

/// In-memory [HistoryBackend]: records calls, answers with what the test sets.
class FakeHistory implements HistoryBackend {
  final calls = <String>[];
  final taken = <HistorySnapshot>[];
  final versions = <String, List<HistoryPageVersion>>{};
  String diff = '--- before\n+++ after\n@@ -1 +1 @@\n-old line\n+new line\n';

  /// Set to make the next calls fail.
  Object? failure;

  /// Whether there is something to snapshot.
  bool changed = true;

  static HistorySnapshot snapshotOf(String id, [String summary = 'edited']) =>
      HistorySnapshot(id: id, time: 1800000000, summary: summary);

  void _call(String call) {
    calls.add(call);
    if (failure != null) throw failure!;
  }

  HistorySnapshot? _take() {
    if (!changed) return null;
    changed = false;
    final s = snapshotOf('s${taken.length + 1}');
    taken.insert(0, s);
    return s;
  }

  @override
  Future<HistorySnapshot?> snapshot() async {
    _call('snapshot');
    return _take();
  }

  @override
  Future<HistorySnapshot?> maybeSnapshot({
    required int minSecs,
    required int maxSecs,
    required int idleSecs,
  }) async {
    _call('maybe $minSecs $maxSecs $idleSecs');
    return _take();
  }

  @override
  Future<List<HistorySnapshot>> snapshots({required int limit}) async =>
      taken.take(limit).toList();

  @override
  Future<List<HistoryPageVersion>> pageHistory(String title) async {
    _call('pageHistory $title');
    return versions[title] ?? [];
  }

  @override
  Future<String> diffPage(String title, String rev) async {
    _call('diff $title $rev');
    return diff;
  }

  @override
  Future<HistoryRestore> restorePage(String title, String rev) async {
    _call('restorePage $title $rev');
    return const HistoryRestore(restored: 1, removed: 0);
  }

  @override
  Future<HistoryRestore> restoreGraph(String rev) async {
    _call('restoreGraph $rev');
    return const HistoryRestore(restored: 2, removed: 1);
  }

  @override
  Future<HistoryPush> push({
    required String url,
    required String branch,
    required String username,
    String? token,
  }) async {
    _call('push $url $branch $username $token');
    return const HistoryPush(objects: 3, updated: true);
  }
}
