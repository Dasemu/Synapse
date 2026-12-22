import '../rust/api/graph.dart';

/// Full-text, semantic search and link suggestions (`synapse-search`). Null in [GraphServices] when unavailable.
abstract class SearchBackend {}

SearchBackend? openSearchBackend(SynapseGraph graph) => null;
