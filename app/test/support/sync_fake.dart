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
  Future<void> connect(String url, String graphId, String token) async {
    if (failure != null) throw failure!;
    calls.add('connect $url $graphId $token');
  }

  @override
  Future<void> disconnect() async => calls.add('disconnect');

  @override
  Future<SyncProbe> test(String url, String graphId, String token) async {
    if (failure != null) throw failure!;
    return const SyncProbe(graphExists: false, readOnly: false);
  }

  @override
  Future<void> syncNow() async => calls.add('syncNow');

  @override
  void trigger() => calls.add('trigger');

  @override
  SyncSnapshot status() => current;
}
