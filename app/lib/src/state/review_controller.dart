import '../backend/review_backend.dart';
import 'app_service.dart';

/// Flashcards, resurfacing and queries: state and background work behind the UI.
class ReviewController extends AppService {
  ReviewController(super.app);

  ReviewBackend? get backend => app.backend.services.review;

  /// Cards left to review today, in session order (null until loaded).
  List<ReviewCardDto>? due;
  SuggestionsDto? suggestions;
  Object? error;

  int _seq = 0;
  bool _disposed = false;
  bool _answering = false;

  /// Reloads cards and suggestions, after any queued writes.
  Future<void> refresh() async {
    final backend = this.backend;
    if (backend == null) return;
    final seq = ++_seq;
    try {
      final (cards, found) = await app.queue.run(
        () async => (await backend.dueCards(), await backend.suggestions()),
        report: false,
      );
      if (_disposed || seq != _seq) return;
      // A card answered "again" stays at the end of the session.
      final order = [for (final c in due ?? const []) c.blockId];
      int rank(ReviewCardDto c) {
        final i = order.indexOf(c.blockId);
        return i < 0 ? order.length : i;
      }

      due = [...cards]..sort((a, b) => rank(a).compareTo(rank(b)));
      suggestions = found;
      error = null;
    } catch (e) {
      if (_disposed || seq != _seq) return;
      error = e;
    }
    notifyListeners();
  }

  /// Grades the first card. Ignored while the previous answer is being saved.
  Future<void> answer(ReviewCardDto card, CardGrade grade) async {
    final backend = this.backend;
    if (backend == null || _answering) return;
    _answering = true;
    try {
      await app.queue.run(() => backend.answerCard(card.blockId, grade));
      if (_disposed) return;
      _seq++; // A refresh that started earlier is out of date.
      final rest = [
        for (final c in due ?? const <ReviewCardDto>[])
          if (c.blockId != card.blockId) c,
      ];
      due = [...rest, if (grade == CardGrade.again) card];
      error = null;
    } catch (e) {
      error = e;
    } finally {
      _answering = false;
    }
    if (!_disposed) notifyListeners();
  }

  Future<void> dismiss(String pageId) async {
    final backend = this.backend;
    if (backend == null) return;
    try {
      await app.queue.run(() => backend.dismiss(pageId));
    } catch (e) {
      error = e;
      if (!_disposed) notifyListeners();
      return;
    }
    await refresh();
  }

  @override
  void onResume() {
    // The day may have changed while the app was hidden.
    if (due != null) refresh();
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}
