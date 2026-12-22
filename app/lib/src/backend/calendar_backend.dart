import '../rust/api/graph.dart';

/// CalDAV accounts, events and tasks (`synapse-caldav`). Null in [GraphServices] when unavailable.
abstract class CalendarBackend {}

CalendarBackend? openCalendarBackend(SynapseGraph graph) => null;
