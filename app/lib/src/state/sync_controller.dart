import '../backend/sync_backend.dart';
import 'app_service.dart';

/// Replication with a self-hosted server: state and background work behind the UI.
class SyncController extends AppService {
  SyncController(super.app);

  SyncBackend? get backend => app.backend.services.sync;
}
