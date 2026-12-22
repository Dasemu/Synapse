import '../rust/api/graph.dart';

/// Flashcards, resurfacing and queries (`synapse-core`). Null in [GraphServices] when unavailable.
abstract class ReviewBackend {}

ReviewBackend? openReviewBackend(SynapseGraph graph) => null;
