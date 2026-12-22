import '../backend/ai_backend.dart';
import 'app_service.dart';

/// AI providers and graph features: state and background work behind the UI.
class AiController extends AppService {
  AiController(super.app);

  AiBackend? get backend => app.backend.services.ai;
}
