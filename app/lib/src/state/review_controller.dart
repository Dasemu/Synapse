import '../backend/review_backend.dart';
import 'app_service.dart';

/// Flashcards, resurfacing and queries: state and background work behind the UI.
class ReviewController extends AppService {
  ReviewController(super.app);

  ReviewBackend? get backend => app.backend.services.review;
}
