import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/calendar_backend.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/platform/secret_store.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/calendar_controller.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/calendar_account_dialog.dart';
import 'package:synapse/src/views/shell.dart';
import 'package:synapse/src/widgets/calendar_events.dart';

import 'support/calendar_fake.dart';
import 'support/memory_backend.dart';

const account = CalendarAccount(
  id: 'a',
  name: 'Home',
  url: 'https://dav.example.com',
  username: 'ana',
);

Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 8; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

Future<(AppState, FakeCalendarBackend, MemoryBackend)> pump(
  WidgetTester tester, {
  AppRoute? route,
  bool configured = true,
  Size size = const Size(1400, 3000),
  String? todayText,
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final backend = MemoryBackend();
  final fake = FakeCalendarBackend()
    ..allSources = [source('a', 'Personal'), source('a', 'Todo', tasks: true)];
  backend.services.calendar = fake;
  if (todayText != null) {
    final journal = await backend.journal(backend.today());
    await backend.insertBlock(
      journal.page.id,
      const Place(kind: PlaceKind.lastChildOf),
      todayText,
    );
  }
  final app = AppState(backend);
  if (configured) {
    await app.secrets.write('calendar.password.a', 'app-pw');
    app.setPref('calendar.accounts', [account.toJson()]);
    app.setPref('calendar.interval', 0);
    fake.known = [...fake.allSources];
  }
  if (route != null) app.go(route);
  await tester.pumpWidget(
    AppScope(
      state: app,
      child: MaterialApp(
        theme: buildTheme(Brightness.light),
        home: const Shell(),
      ),
    ),
  );
  await settle(tester);
  return (app, fake, backend);
}

Future<void> tapKey(WidgetTester tester, String key) async {
  final finder = find.byKey(ValueKey(key));
  await tester.ensureVisible(finder);
  await tester.tap(finder);
  await settle(tester);
}

Future<void> type(WidgetTester tester, String key, String text) =>
    tester.enterText(find.byKey(ValueKey(key)), text);

void main() {
  test('time shown for events inside and across days', () {
    final f = event('x', '2026-10-21').fields;
    expect(eventTime(f, '2026-10-21'), '10:00–10:30');
    expect(eventTime(f, '2026-10-20'), 'All day');
  });

  testWidgets('adding an account stores the password only in the keystore', (
    tester,
  ) async {
    final (app, fake, _) = await pump(
      tester,
      route: const SettingsRoute(),
      configured: false,
    );
    pickCaFile = () async => '-----BEGIN CERTIFICATE-----\nAA\n';
    await tapKey(tester, 'calendar-add-account');
    await tapKey(tester, 'calendar-account-save');
    expect(find.text('Enter the address of the server.'), findsOneWidget);
    await type(tester, 'calendar-account-url', 'dav.example.com');
    await type(tester, 'calendar-account-user', 'ana');
    await type(tester, 'calendar-account-password', 's3cret');
    await tapKey(tester, 'calendar-account-ca');
    await tapKey(tester, 'calendar-account-test');
    expect(find.text('Connected: Personal, Todo'), findsOneWidget);
    expect(app.calendar.accounts, isEmpty, reason: 'testing saves nothing');
    await tapKey(tester, 'calendar-account-save');

    final saved = app.calendar.accounts.single;
    expect(saved.url, 'https://dav.example.com');
    expect(saved.name, 'dav.example.com');
    expect(saved.caPem, contains('BEGIN CERTIFICATE'));
    expect(app.pref('calendar.accounts').toString(), isNot(contains('s3cret')));
    final secrets = app.secrets as MemorySecretStore;
    expect(secrets.values.values, ['s3cret']);
    expect(fake.lastAccount!.password, 's3cret');
    expect(fake.calls, contains('sync ana create=true list=null'));
    expect(find.text('Todo'), findsOneWidget);

    await tapKey(tester, 'calendar-source-${saved.id}-Todo');
    expect(fake.calls, contains('enable ${saved.id} Todo false'));

    await tapKey(tester, 'calendar-remove-${saved.id}');
    await tapKey(tester, 'calendar-remove-confirm');
    expect(app.calendar.accounts, isEmpty);
    expect(secrets.values, isEmpty);
    expect(fake.calls, contains('remove ${saved.id}'));
    app.dispose();
  });

  testWidgets('sync errors are shown', (tester) async {
    final (app, fake, _) = await pump(tester, route: const SettingsRoute());
    fake.failure = Exception('server answered 401');
    await tapKey(tester, 'calendar-sync-now');
    expect(find.text('Home: server answered 401'), findsOneWidget);
    expect(find.textContaining('Last sync'), findsOneWidget);
    app.dispose();
  });

  testWidgets('settings fit a phone', (tester) async {
    final (app, _, _) = await pump(
      tester,
      route: const SettingsRoute(),
      size: const Size(420, 3000),
    );
    expect(find.text('Sync now'), findsOneWidget);
    await tapKey(tester, 'calendar-edit-a');
    expect(find.text('Edit account'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    app.dispose();
  });

  testWidgets('journal days list events and edit them', (tester) async {
    final (app, fake, backend) = await pump(tester);
    final today = backend.today();
    fake.byDay[today] = [event('Standup', today, instance: '${today}T10:00')];
    await app.calendar.syncNow();
    await settle(tester);
    expect(find.text('Standup'), findsOneWidget);
    expect(find.text('10:00–10:30'), findsOneWidget);

    await tester.tap(find.text('Standup'));
    await settle(tester);
    await type(tester, 'calendar-event-title', 'Standup moved');
    await tester.tap(find.text('All events'));
    await settle(tester);
    await tapKey(tester, 'calendar-event-save');
    expect(fake.calls, contains('update Standup series=true'));
    expect(fake.saved!.summary, 'Standup moved');
    expect(fake.saved!.start, '${today}T10:00');

    fake.result = CalendarSaveResult.kept;
    await tester.tap(find.text('Standup'));
    await settle(tester);
    await tapKey(tester, 'calendar-event-delete');
    await tapKey(tester, 'calendar-event-delete-confirm');
    expect(fake.calls, contains('delete Standup series=false'));
    expect(
      find.text('Not deleted: the event had changed on the server.'),
      findsOneWidget,
    );
    await tester.pump(const Duration(seconds: 5));
    app.dispose();
  });

  testWidgets('new events, on a phone', (tester) async {
    final (app, fake, backend) = await pump(
      tester,
      size: const Size(360, 780),
      // The empty-outline hint is wider than a phone in the test font.
      todayText: 'x',
    );
    final today = backend.today();
    await app.calendar.loadSources();
    await tapKey(tester, 'calendar-add-$today');
    await type(tester, 'calendar-event-title', 'Lunch');
    await tapKey(tester, 'calendar-event-save');
    expect(fake.calls, contains('create Personal'));
    expect(fake.saved!.start, '${today}T09:00');
    expect(fake.saved!.end, '${today}T10:00');
    app.dispose();
  });

  testWidgets('a sync refreshes blocks without losing what is being typed', (
    tester,
  ) async {
    final (app, fake, backend) = await pump(tester);
    final journal = await backend.journal(backend.today());
    await backend.insertBlock(
      journal.page.id,
      const Place(kind: PlaceKind.lastChildOf),
      'TODO first',
    );
    await backend.insertBlock(
      journal.page.id,
      const Place(kind: PlaceKind.lastChildOf),
      'TODO second',
    );
    app.reload();
    await settle(tester);
    final ids = [for (final b in await backend.outline(journal.page.id)) b.id];
    await tester.tap(find.textContaining('second', findRichText: true).first);
    await settle(tester);
    fake.gate = null;
    fake.onSync = () async {
      await backend.updateBlock(ids.first, 'TODO first, advanced');
    };
    // Typed but not yet saved when the sync ends.
    await tester.enterText(find.byType(TextField).first, 'TODO second typed');
    await app.calendar.syncNow();
    await settle(tester);
    expect(
      find.textContaining('first, advanced', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.textContaining('second typed', findRichText: true),
      findsOneWidget,
    );
    expect(
      (await backend.outline(journal.page.id)).last.content,
      'TODO second typed',
    );
    app.dispose();
  });
}
