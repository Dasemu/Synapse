import '../backend/history_backend.dart';
import 'app_service.dart';

/// Automatic snapshots, page versions and restore: state and background work behind the UI.
class HistoryController extends AppService {
  HistoryController(super.app);

  HistoryBackend? get backend => app.backend.services.history;
}
