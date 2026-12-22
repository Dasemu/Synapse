import '../backend/calendar_backend.dart';
import 'app_service.dart';

/// CalDAV accounts, events and tasks: state and background work behind the UI.
class CalendarController extends AppService {
  CalendarController(super.app);

  CalendarBackend? get backend => app.backend.services.calendar;
}
