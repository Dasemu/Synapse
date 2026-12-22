import '../backend/search_backend.dart';
import 'app_service.dart';

/// Full-text, semantic search and link suggestions: state and background work behind the UI.
class NoteSearchController extends AppService {
  NoteSearchController(super.app);

  SearchBackend? get backend => app.backend.services.search;
}
