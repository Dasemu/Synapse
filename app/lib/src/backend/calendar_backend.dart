import '../rust/api/calendar.dart';
import '../rust/api/graph.dart';

export '../rust/api/calendar.dart' hide CalendarService;

/// CalDAV accounts, events and tasks (`synapse-caldav`). Null in [GraphServices] when unavailable.
abstract class CalendarBackend {
  /// Signs in and lists the account's calendars, without storing anything.
  Future<List<CalendarSourceData>> test(CalendarAccountData account);

  /// Calendars seen by past syncs, for every account.
  Future<List<CalendarSourceData>> sources();
  Future<void> setSourceEnabled(String account, String href, bool enabled);

  /// Forgets what is cached about an account. Task blocks stay.
  Future<void> removeAccount(String account);

  Future<CalendarSyncOutcome> sync(
    CalendarAccountData account, {
    required bool createTasks,
    String? taskList,
  });

  /// Events of a day (`YYYY-MM-DD`) from the local cache.
  Future<List<CalendarEventData>> events(String day);

  Future<void> createEvent(
    CalendarAccountData account,
    String calendar,
    CalendarEventFields fields,
  );
  Future<CalendarSaveResult> updateEvent(
    CalendarAccountData account,
    CalendarEventData event,
    CalendarEventFields fields, {
    required bool series,
  });
  Future<CalendarSaveResult> deleteEvent(
    CalendarAccountData account,
    CalendarEventData event, {
    required bool series,
  });
}

class FfiCalendarBackend implements CalendarBackend {
  FfiCalendarBackend(this._service);
  final CalendarService _service;

  @override
  Future<List<CalendarSourceData>> test(CalendarAccountData account) =>
      _service.test(account: account);
  @override
  Future<List<CalendarSourceData>> sources() => _service.sources();
  @override
  Future<void> setSourceEnabled(String account, String href, bool enabled) =>
      _service.setSourceEnabled(account: account, href: href, enabled: enabled);
  @override
  Future<void> removeAccount(String account) =>
      _service.removeAccount(account: account);
  @override
  Future<CalendarSyncOutcome> sync(
    CalendarAccountData account, {
    required bool createTasks,
    String? taskList,
  }) => _service.syncAccount(
    account: account,
    createTasks: createTasks,
    taskList: taskList,
  );
  @override
  Future<List<CalendarEventData>> events(String day) =>
      _service.events(day: day);
  @override
  Future<void> createEvent(
    CalendarAccountData account,
    String calendar,
    CalendarEventFields fields,
  ) => _service.createEvent(
    account: account,
    calendar: calendar,
    fields: fields,
  );
  @override
  Future<CalendarSaveResult> updateEvent(
    CalendarAccountData account,
    CalendarEventData event,
    CalendarEventFields fields, {
    required bool series,
  }) => _service.updateEvent(
    account: account,
    event: event,
    fields: fields,
    series: series,
  );
  @override
  Future<CalendarSaveResult> deleteEvent(
    CalendarAccountData account,
    CalendarEventData event, {
    required bool series,
  }) => _service.deleteEvent(account: account, event: event, series: series);
}

CalendarBackend? openCalendarBackend(SynapseGraph graph) =>
    FfiCalendarBackend(CalendarService.open(graph: graph));
