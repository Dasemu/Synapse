import '../backend/importer_backend.dart';
import 'app_service.dart';

/// Logseq import: state and background work behind the UI.
class ImporterController extends AppService {
  ImporterController(super.app);

  ImporterBackend? get backend => app.backend.services.importer;
}
