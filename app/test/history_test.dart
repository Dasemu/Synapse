import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/backend/history_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/history_controller.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/shell.dart';

import 'support/history_fake.dart';
import 'support/memory_backend.dart';

(AppState, FakeHistory, MemorySettings) setup() {
  final backend = MemoryBackend();
  final history = FakeHistory();
  backend.services.history = history;
  final settings = MemorySettings();
  return (AppState(backend, settings: settings), history, settings);
}

HistoryPageVersion version(String id) =>
    HistoryPageVersion(snapshot: FakeHistory.snapshotOf(id), exists: true);

Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 8; i++) {
    await tester.pump(const Duration(milliseconds: 60));
  }
}

Future<void> pump(
  WidgetTester tester,
  AppState app, {
  Size size = const Size(1200, 2400),
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    AppScope(
      state: app,
      child: ListenableBuilder(
        listenable: app,
        builder: (context, _) => MaterialApp(
          theme: buildTheme(Brightness.light),
          home: const Shell(),
        ),
      ),
    ),
  );
  await settle(tester);
}

Future<void> tapKey(WidgetTester tester, String key) async {
  final finder = find.byKey(ValueKey(key));
  await tester.ensureVisible(finder);
  await tester.pump();
  await tester.tap(finder);
  await settle(tester);
}

void main() {
  group('controller', () {
    testWidgets('snapshots on a timer by default, with the intervals', (
      tester,
    ) async {
      final (app, history, _) = setup();
      expect(app.history.enabled, isTrue);
      app.history.start();
      await tester.pump();
      expect(history.calls, ['maybe 300 3600 120']);
      app.history.setIntervals(minMinutes: 1, maxMinutes: 15);
      history.changed = true;
      await tester.pump(HistoryController.tickEvery);
      expect(history.calls.last, 'maybe 60 900 120');
      app.dispose();
    });

    testWidgets('off means no timer and nothing on hide', (tester) async {
      final (app, history, settings) = setup();
      app.history.start();
      await tester.pump();
      app.history.setEnabled(false);
      history.calls.clear();
      await tester.pump(HistoryController.tickEvery * 3);
      app.history.onHide();
      await tester.pump(HistoryController.hideDelay);
      expect(history.calls, isEmpty);
      // Remembered.
      final again = AppState(MemoryBackend(), settings: settings);
      expect(again.history.enabled, isFalse);
      app.dispose();
    });

    testWidgets('snapshots when hidden, after pending writes', (tester) async {
      final (app, history, _) = setup();
      app.history.onHide();
      app.queue.run(() async => history.calls.add('write')).ignore();
      await tester.pump(HistoryController.hideDelay);
      expect(history.calls, ['write', 'snapshot']);
      app.dispose();
    });

    testWidgets('a failure is announced once and cleared on success', (
      tester,
    ) async {
      final (app, history, _) = setup();
      history.failure = Exception('disk full');
      await pump(tester, app);
      expect(await app.history.snapshotNow(), isFalse);
      await settle(tester);
      expect(find.textContaining('Could not back up'), findsOneWidget);
      expect(app.history.error, contains('disk full'));
      var notices = 0;
      app.addListener(() => notices += app.notice == null ? 0 : 1);
      await app.history.tick();
      expect(notices, 0);
      history.failure = null;
      expect(await app.history.snapshotNow(), isTrue);
      expect(app.history.error, isNull);
      await tester.pump(const Duration(seconds: 5));
      await settle(tester);
    });

    test('the token is a secret and never a preference', () async {
      final (app, history, settings) = setup();
      expect(
        () => app.history.saveRemote(
          url: 'https://me:t0ken@example.com/n.git',
          branch: '',
          user: '',
        ),
        throwsA(contains('not in the URL')),
      );
      expect(
        () => app.history.saveRemote(url: 'git@x:y', branch: '', user: ''),
        throwsA(isA<String>()),
      );
      await app.history.saveRemote(
        url: 'https://example.com/n.git',
        branch: '',
        user: 'me',
        token: 't0ken',
      );
      await app.history.push();
      expect(history.calls, [
        'snapshot',
        'push https://example.com/n.git main me t0ken',
      ]);
      expect(jsonEncode(settings.data), isNot(contains('t0ken')));
      await app.history.forgetToken();
      expect(await app.history.hasToken(), isFalse);
    });
  });

  group('settings', () {
    for (final size in const [Size(1200, 2400), Size(380, 2400)]) {
      testWidgets('lists, snapshots and restores at ${size.width}', (
        tester,
      ) async {
        final (app, history, _) = setup();
        app.go(const SettingsRoute());
        await pump(tester, app, size: size);
        expect(find.text('No snapshots yet.'), findsOneWidget);
        await tapKey(tester, 'history-snapshot-now');
        // Let its snack bar go, so the restore's is shown next.
        await tester.pump(const Duration(seconds: 5));
        await settle(tester);
        expect(find.textContaining('Last snapshot:'), findsOneWidget);
        expect(find.byKey(const ValueKey('history-snapshot-s1')), findsOne);

        await tester.tap(find.text('Restore'));
        await settle(tester);
        await tester.tap(find.text('Cancel'));
        await settle(tester);
        expect(history.calls, isNot(contains('restoreGraph s1')));

        final generation = app.generation;
        await tester.tap(find.text('Restore'));
        await settle(tester);
        await tapKey(tester, 'history-restore-confirm');
        expect(history.calls, contains('restoreGraph s1'));
        expect(app.generation, greaterThan(generation));
        expect(find.text('Restoring your notes…'), findsNothing);
        expect(find.textContaining('Restored: 2 changed'), findsOneWidget);
        expect(tester.takeException(), isNull);
        await tester.pump(const Duration(seconds: 5));
        await settle(tester);
      });
    }

    testWidgets('the switch turns automatic snapshots off', (tester) async {
      final (app, _, _) = setup();
      app.go(const SettingsRoute());
      await pump(tester, app);
      expect(find.byKey(const ValueKey('history-min')), findsOneWidget);
      await tapKey(tester, 'history-enabled');
      expect(app.history.enabled, isFalse);
      expect(find.byKey(const ValueKey('history-min')), findsNothing);
    });

    testWidgets('pushes to a remote and reports failures', (tester) async {
      final (app, history, _) = setup();
      app.go(const SettingsRoute());
      await pump(tester, app);
      await tapKey(tester, 'history-remote');
      await tester.enterText(
        find.byKey(const ValueKey('history-url')),
        'https://example.com/n.git',
      );
      await tester.enterText(
        find.byKey(const ValueKey('history-token')),
        't0ken',
      );
      await tapKey(tester, 'history-push');
      expect(
        history.calls,
        contains('push https://example.com/n.git main  t0ken'),
      );
      expect(find.text('Pushed.'), findsOneWidget);
      history.failure = Exception('push: remote answered 401');
      await tapKey(tester, 'history-push');
      expect(find.textContaining('401'), findsWidgets);
    });

    testWidgets('is hidden without a history backend', (tester) async {
      final app = AppState(MemoryBackend())..go(const SettingsRoute());
      await pump(tester, app);
      expect(find.text('History'), findsNothing);
    });
  });

  for (final size in const [Size(1200, 1000), Size(380, 800)]) {
    testWidgets('page history shows the diff and restores at ${size.width}', (
      tester,
    ) async {
      final (app, history, _) = setup();
      final backend = app.backend as MemoryBackend;
      final page = backend.createPage('Ideas');
      // (The empty-page hint overflows a phone width with the test font.)
      await backend.insertBlock(
        page.id,
        const Place(kind: PlaceKind.lastChildOf),
        'An idea',
      );
      history.versions['Ideas'] = [version('v2'), version('v1')];
      app.go(PageTarget(id: page.id));
      await pump(tester, app, size: size);
      await tapKey(tester, 'page-menu');
      await tester.tap(find.text('Page history'));
      await settle(tester);
      expect(history.calls, ['snapshot', 'pageHistory Ideas']);

      await tapKey(tester, 'history-version-v1');
      expect(find.text('+new line'), findsOneWidget);
      expect(find.text('-old line'), findsOneWidget);
      await tapKey(tester, 'history-restore-v1');
      await tapKey(tester, 'history-restore-confirm');
      expect(history.calls.last, 'restorePage Ideas v1');
      expect(find.byType(AlertDialog), findsNothing);
      expect(tester.takeException(), isNull);
      await tester.pump(const Duration(seconds: 5));
      await settle(tester);
    });
  }
}
