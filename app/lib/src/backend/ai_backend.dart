import '../rust/api/graph.dart';

/// AI providers and graph features (`synapse-ai`). Null in [GraphServices] when unavailable.
abstract class AiBackend {}

AiBackend? openAiBackend(SynapseGraph graph) => null;
