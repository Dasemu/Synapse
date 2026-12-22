import 'dart:async';

import 'package:synapse/src/backend/calendar_backend.dart';

CalendarSourceData source(
  String account,
  String href, {
  bool events = true,
  bool tasks = false,
}) => CalendarSourceData(
  account: account,
  href: href,
  name: href,
  events: events,
  tasks: tasks,
  enabled: true,
);

CalendarEventData event(
  String summary,
  String day, {
  String account = 'a',
  String? instance,
}) => CalendarEventData(
  account: account,
  calendar: 'Personal',
  calendarName: 'Personal',
  href: 'Personal/$summary.ics',
  uid: summary,
  instance: instance,
  fields: CalendarEventFields(
    summary: summary,
    start: '${day}T10:00',
    end: '${day}T10:30',
    allDay: false,
    location: '',
    description: '',
  ),
);

/// Records calls; [allSources] are what a sync discovers.
class FakeCalendarBackend implements CalendarBackend {
  List<CalendarSourceData> allSources = [];
  List<CalendarSourceData> known = [];
  final byDay = <String, List<CalendarEventData>>{};
  final calls = <String>[];
  CalendarAccountData? lastAccount;
  CalendarEventFields? saved;
  CalendarSaveResult result = CalendarSaveResult.saved;
  Object? failure;

  /// Runs during a sync, e.g. to change blocks as a real one would.
  Future<void> Function()? onSync;

  /// Holds a sync until completed.
  Completer<void>? gate;

  void _check(String call) {
    calls.add(call);
    if (failure case final f?) throw f;
  }

  @override
  Future<List<CalendarSourceData>> test(CalendarAccountData account) async {
    lastAccount = account;
    _check('test ${account.url}');
    return allSources;
  }

  @override
  Future<List<CalendarSourceData>> sources() async => [...known];

  @override
  Future<void> setSourceEnabled(
    String account,
    String href,
    bool enabled,
  ) async {
    _check('enable $account $href $enabled');
  }

  @override
  Future<void> removeAccount(String account) async {
    _check('remove $account');
    known.removeWhere((s) => s.account == account);
  }

  @override
  Future<CalendarSyncOutcome> sync(
    CalendarAccountData account, {
    required bool createTasks,
    String? taskList,
  }) async {
    lastAccount = account;
    _check('sync ${account.username} create=$createTasks list=$taskList');
    await gate?.future;
    await onSync?.call();
    known = [
      for (final s in allSources)
        CalendarSourceData(
          account: account.id,
          href: s.href,
          name: s.name,
          events: s.events,
          tasks: s.tasks,
          enabled: true,
        ),
    ];
    return CalendarSyncOutcome(
      calendars: known.length,
      changed: onSync != null,
      conflicts: 0,
      warnings: const [],
    );
  }

  @override
  Future<List<CalendarEventData>> events(String day) async => byDay[day] ?? [];

  @override
  Future<void> createEvent(
    CalendarAccountData account,
    String calendar,
    CalendarEventFields fields,
  ) async {
    _check('create $calendar');
    saved = fields;
  }

  @override
  Future<CalendarSaveResult> updateEvent(
    CalendarAccountData account,
    CalendarEventData event,
    CalendarEventFields fields, {
    required bool series,
  }) async {
    _check('update ${event.uid} series=$series');
    saved = fields;
    return result;
  }

  @override
  Future<CalendarSaveResult> deleteEvent(
    CalendarAccountData account,
    CalendarEventData event, {
    required bool series,
  }) async {
    _check('delete ${event.uid} series=$series');
    return result;
  }
}
