import 'package:synapse/src/backend/review_backend.dart';

class FakeReviewBackend implements ReviewBackend {
  List<ReviewCardDto> cards = [];
  SuggestionsDto found = const SuggestionsDto(onThisDay: [], forgotten: []);
  final results = <String, QueryResultDto>{};
  final queries = <String>[];
  final answers = <(String, CardGrade)>[];
  final dismissed = <String>[];

  @override
  Future<QueryResultDto> runQuery(String source) async {
    queries.add(source);
    return results[source] ?? const QueryResultDto(hits: [], truncated: false);
  }

  @override
  Future<List<ReviewCardDto>> dueCards() async => [...cards];

  @override
  Future<void> answerCard(String blockId, CardGrade grade) async {
    answers.add((blockId, grade));
    if (grade != CardGrade.again)
      cards.removeWhere((c) => c.blockId == blockId);
  }

  @override
  Future<SuggestionsDto> suggestions() async => found;

  @override
  Future<void> dismiss(String pageId) async {
    dismissed.add(pageId);
    found = SuggestionsDto(
      onThisDay: [
        for (final d in found.onThisDay)
          if (d.pageId != pageId) d,
      ],
      forgotten: [
        for (final f in found.forgotten)
          if (f.pageId != pageId) f,
      ],
    );
  }
}
