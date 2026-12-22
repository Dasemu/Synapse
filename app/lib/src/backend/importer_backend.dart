import '../rust/api/graph.dart';

/// Logseq import (`synapse-import`). Null in [GraphServices] when unavailable.
abstract class ImporterBackend {}

ImporterBackend? openImporterBackend(SynapseGraph graph) => null;
