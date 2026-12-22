import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/app.dart';
import 'package:synapse/src/platform/secret_store.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/state/sync_controller.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/settings_view.dart';

import 'support/memory_backend.dart';
import 'support/sync_fake.dart';

MemoryBackend backendWith(FakeSync fake) =>
    MemoryBackend()..services.sync = fake;

void main() {
  test('warns about unencrypted public addresses only', () {
    for (final url in [
      'http://notes.example.com',
      'http://8.8.8.8:7878',
      'http://172.32.0.1',
      'http://[2001:db8::1]',
    ]) {
      expect(isInsecureUrl(url), isTrue, reason: url);
    }
    for (final url in [
      'https://notes.example.com',
      'http://localhost:7878',
      'http://homelab',
      'http://nas.local',
      'http://10.0.0.2',
      'http://192.168.1.5:7878',
      'http://100.101.1.2',
      'http://[::1]:7878',
      'http://[fd00::2]',
      '',
    ]) {
      expect(isInsecureUrl(url), isFalse, reason: url);
    }
  });

  test('generated graph ids are valid and different', () {
    final id = SyncController.newGraphId();
    expect(id, matches(RegExp(r'^[0-9a-f]{16}$')));
    expect(SyncController.newGraphId(), isNot(id));
  });

  test('keeps the token in the keystore and reconnects at start', () async {
    final fake = FakeSync();
    final store = MemorySettings();
    final secrets = MemorySecretStore();
    final first = AppState(
      backendWith(fake),
      settings: store,
      secrets: secrets,
    );
    expect(first.sync.enabled, isFalse);
    expect(await first.sync.enable('https://h.example ', 'g', ''), isFalse);
    expect(first.sync.error, 'Enter a token.');
    expect(
      await first.sync.enable('https://h.example ', 'g', 's3cret'),
      isTrue,
    );
    expect(fake.calls, ['connect https://h.example g s3cret']);
    expect(secrets.values, {syncTokenSecret: 's3cret'});
    expect('${store.data}', isNot(contains('s3cret')));
    first.dispose();
    expect(fake.calls.last, 'disconnect');

    fake.calls.clear();
    final second = AppState(
      backendWith(fake),
      settings: store,
      secrets: secrets,
    );
    second.sync.start();
    await pumpEventQueue();
    expect(fake.calls, ['connect https://h.example g s3cret']);
    await second.queue.run(() async {});
    expect(fake.calls.last, 'trigger');
    second.sync.onHide();
    second.sync.onResume();
    expect(fake.calls.last, 'syncNow');
    expect(await second.sync.disable(), isTrue);
    expect(second.sync.enabled, isFalse);
    expect(second.sync.snapshot, isNull);
    second.dispose();
  });

  test('a rejected connection is shown and not saved', () async {
    final fake = FakeSync()
      ..failure = PlatformException(code: 'keystore', message: 'no keyring');
    final app = AppState(backendWith(fake));
    expect(await app.sync.enable('https://h.example', 'g', 't'), isFalse);
    expect(app.sync.error, 'no keyring');
    expect(app.sync.enabled, isFalse);
    app.dispose();
  });

  test('remote changes reload the views only when nothing is edited', () async {
    final fake = FakeSync();
    var editing = false;
    final app = AppState(backendWith(fake));
    final sync = SyncController(app, isEditing: () => editing);
    await sync.enable('https://h.example', 'g', 't');
    final start = app.generation;

    sync.poll();
    expect(app.generation, start);

    editing = true;
    fake.current = snapshot(remoteChanges: 3);
    sync.poll();
    expect(app.generation, start);
    editing = false;
    sync.poll();
    expect(app.generation, start + 1);
    sync.poll();
    expect(app.generation, start + 1);

    // Pending writes and the settings view defer it too.
    fake.current = snapshot(remoteChanges: 4);
    final write = app.queue.run(() => pumpEventQueue());
    sync.poll();
    expect(app.generation, start + 1);
    await write;
    app.go(const SettingsRoute());
    sync.poll();
    expect(app.generation, start + 1);
    app.back();
    sync.poll();
    expect(app.generation, start + 2);
    sync.dispose();
    app.dispose();
  });

  testWidgets('typed text survives a remote change', (tester) async {
    final fake = FakeSync();
    final backend = backendWith(fake);
    final settings = MemorySettings()
      ..data = {
        'prefs': {
          'sync.enabled': true,
          'sync.url': 'https://h.example',
          'sync.graph': 'g',
        },
      };
    final secrets = MemorySecretStore()..values[syncTokenSecret] = 't';
    await tester.pumpWidget(
      SynapseApp(backend: backend, settings: settings, secrets: secrets),
    );
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('sync-indicator')), findsOneWidget);

    await tester.tap(find.text('Click to start writing…').first);
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).first, 'half a sentence');
    final field = tester.state(find.byType(EditableText).first);
    fake.current = snapshot(remoteChanges: 1);
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(tester.state(find.byType(EditableText).first), same(field));
    expect(find.text('half a sentence'), findsOneWidget);

    // Once the field loses focus the view is rebuilt from the graph, text included.
    FocusManager.instance.primaryFocus!.unfocus();
    await tester.pump(const Duration(seconds: 1));
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.textContaining('half a sentence'), findsOneWidget);
    expect(find.byType(EditableText), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('settings: warns, tests, enables and shows the status', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final fake = FakeSync()
      ..current = snapshot(
        pendingOps: 2,
        refusedAssets: 1,
        readOnly: true,
        message: '1 attachment(s) not uploaded: too large',
      );
    final secrets = MemorySecretStore();
    final app = AppState(backendWith(fake), secrets: secrets);
    await tester.pumpWidget(
      AppScope(
        state: app,
        child: MaterialApp(
          theme: buildTheme(Brightness.light),
          home: const Scaffold(body: SettingsView()),
        ),
      ),
    );
    await tester.enterText(
      find.byKey(const ValueKey('sync-url')),
      'http://notes.example.com',
    );
    await tester.pump();
    expect(find.textContaining('not encrypted'), findsOneWidget);
    await tester.tap(find.text('Generate'));
    await tester.enterText(find.byKey(const ValueKey('sync-token')), 's3cret');
    await tester.tap(find.text('Test connection'));
    await tester.pump();
    expect(find.textContaining('will be created'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('sync-enable')));
    await tester.pump();
    await tester.pump();
    expect(app.sync.enabled, isTrue);
    expect(secrets.values[syncTokenSecret], 's3cret');
    expect(find.text('Changes waiting to be sent: 2'), findsOneWidget);
    expect(find.text('Files refused by the server: 1'), findsOneWidget);
    expect(find.textContaining('read-only'), findsOneWidget);
    expect(find.textContaining('too large'), findsOneWidget);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    app.dispose();
  });
}
