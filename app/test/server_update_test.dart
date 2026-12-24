import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/sync_backend.dart';
import 'package:synapse/src/platform/secret_store.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/server_update_controller.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/server_update.dart';

import 'support/memory_backend.dart';
import 'support/sync_fake.dart';

const url = 'https://h.example';

ServerUpdate reply(ServerUpdatePhase phase, [String log = '']) =>
    ServerUpdate(phase: phase, logTail: log);

void main() {
  late FakeSync fake;
  late MemorySecretStore secrets;
  late AppState app;

  setUp(() {
    fake = FakeSync();
    secrets = MemorySecretStore();
    app = AppState(
      MemoryBackend()..services.sync = fake,
      settings: MemorySettings(),
      secrets: secrets,
    );
  });

  ServerUpdateController controller() => ServerUpdateController(
    app,
    pollEvery: const Duration(milliseconds: 1),
    maxMisses: 3,
  );

  Future<void> ended(ServerUpdateController c) async {
    while (c.running) {
      await Future<void>.delayed(const Duration(milliseconds: 2));
    }
  }

  test('follows an update through the restart and saves the token', () async {
    fake.updates.addAll([
      reply(ServerUpdatePhase.running),
      reply(ServerUpdatePhase.running, 'building'),
      reply(ServerUpdatePhase.succeeded, 'installed'),
      reply(ServerUpdatePhase.unreachable),
      reply(ServerUpdatePhase.idle),
    ]);
    final c = controller();
    await c.update(url, 'update-token');
    expect(c.running, isTrue);
    fake.version = '1.3.0';
    await ended(c);
    expect(c.message, 'Server updated to 1.3.0.');
    expect(c.failed, isFalse);
    expect(c.log, 'installed');
    expect(secrets.values[serverUpdateTokenSecret], 'update-token');
  });

  test('reports a failed build', () async {
    fake.updates.addAll([
      reply(ServerUpdatePhase.running),
      reply(ServerUpdatePhase.failed, 'error: no space'),
    ]);
    final c = controller();
    await c.update(url, 't');
    await ended(c);
    expect(c.failed, isTrue);
    expect(c.message, startsWith('The update failed.'));
    expect(c.log, 'error: no space');
  });

  test('gives up on a server that does not come back', () async {
    fake.updates.addAll([
      reply(ServerUpdatePhase.running),
      reply(ServerUpdatePhase.unreachable),
    ]);
    final c = controller();
    await c.update(url, 't');
    await ended(c);
    expect(c.failed, isTrue);
    expect(c.message, startsWith('The server has not come back.'));
  });

  test('a refused token is not saved', () async {
    for (final phase in [
      ServerUpdatePhase.unauthorized,
      ServerUpdatePhase.disabled,
    ]) {
      fake.updates
        ..clear()
        ..add(reply(phase));
      final c = controller();
      await c.update(url, 'wrong');
      expect(c.running, isFalse);
      expect(c.failed, isTrue);
    }
    expect(secrets.values, isEmpty);
    final c = controller();
    await c.update(url, '');
    expect(c.message, 'Enter the update token of the server.');
  });

  test('shows an update that another device started', () async {
    await secrets.write(serverUpdateTokenSecret, 't');
    fake.updates.addAll([
      reply(ServerUpdatePhase.running),
      reply(ServerUpdatePhase.upToDate),
    ]);
    final c = controller();
    await c.load(url);
    expect(c.running, isTrue);
    await ended(c);
    expect(c.message, 'The server was already up to date.');
    expect(fake.calls, isEmpty, reason: 'loading must not start an update');
  });

  testWidgets('asks before updating', (tester) async {
    fake.updates.add(reply(ServerUpdatePhase.upToDate));
    await tester.pumpWidget(
      MaterialApp(
        theme: buildTheme(Brightness.dark),
        home: Scaffold(body: ServerUpdateSection(controller(), url: url)),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Version: 1.2.1'), findsOneWidget);
    await tester.enterText(
      find.byKey(const ValueKey('server-update-token')),
      'update-token',
    );
    await tester.tap(find.byKey(const ValueKey('server-update')));
    await tester.pumpAndSettle();
    expect(fake.calls, isEmpty);
    await tester.tap(find.byKey(const ValueKey('server-update-confirm')));
    await tester.pumpAndSettle();
    expect(fake.calls, ['startUpdate $url update-token']);
    expect(find.text('The server was already up to date.'), findsOneWidget);
  });
}
