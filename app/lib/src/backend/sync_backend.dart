import '../rust/api/graph.dart';

/// Replication with a self-hosted server (`synapse-sync`). Null in [GraphServices] when unavailable.
abstract class SyncBackend {}

SyncBackend? openSyncBackend(SynapseGraph graph) => null;
