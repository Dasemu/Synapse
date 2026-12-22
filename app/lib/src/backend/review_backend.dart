import '../rust/api/graph.dart';
import '../rust/api/review.dart';

export '../rust/api/review.dart'
    show
        CardGrade,
        CardLineDto,
        ForgottenDto,
        MemoryDto,
        QueryHitDto,
        QueryResultDto,
        ReviewCardDto,
        SuggestionsDto;

/// Flashcards, resurfacing and queries (`synapse-core`). Null in [GraphServices] when unavailable.
abstract class ReviewBackend {
  Future<QueryResultDto> runQuery(String source);

  /// Cards to review today.
  Future<List<ReviewCardDto>> dueCards();
  Future<void> answerCard(String blockId, CardGrade grade);
  Future<SuggestionsDto> suggestions();

  /// Hides the suggestion of a page for a while.
  Future<void> dismiss(String pageId);
}

ReviewBackend? openReviewBackend(SynapseGraph graph) =>
    _FfiReviewBackend(graph);

class _FfiReviewBackend implements ReviewBackend {
  _FfiReviewBackend(this._graph);

  final SynapseGraph _graph;
  late final Future<ReviewService> _service = ReviewService.open(graph: _graph);

  @override
  Future<QueryResultDto> runQuery(String source) async =>
      (await _service).runQuery(source: source);

  @override
  Future<List<ReviewCardDto>> dueCards() async => (await _service).dueCards();

  @override
  Future<void> answerCard(String blockId, CardGrade grade) async =>
      (await _service).answerCard(blockId: blockId, grade: grade);

  @override
  Future<SuggestionsDto> suggestions() async => (await _service).suggestions();

  @override
  Future<void> dismiss(String pageId) async =>
      (await _service).dismiss(pageId: pageId);
}
