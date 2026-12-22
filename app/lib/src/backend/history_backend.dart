import '../rust/api/graph.dart';

/// Automatic snapshots, page versions and restore (`synapse-history`). Null in [GraphServices] when unavailable.
abstract class HistoryBackend {}

HistoryBackend? openHistoryBackend(SynapseGraph graph) => null;
