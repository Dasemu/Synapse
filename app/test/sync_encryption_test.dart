import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/platform/secret_store.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/state/sync_controller.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/settings_view.dart';
import 'package:synapse/src/views/sync_settings.dart';

import 'support/memory_backend.dart';
import 'support/sync_fake.dart';

const _url = 'https://h.example';
const _passphrase = 'correct horse battery';

class _BrokenKeystore extends MemorySecretStore {
  @override
  Future<void> write(String name, String value) async =>
      throw PlatformException(code: 'keystore', message: 'no keyring');
}

void main() {
  late FakeSync fake;
  late MemorySettings settings;
  late MemorySecretStore secrets;

  AppState newApp() => AppState(
    MemoryBackend()..services.sync = fake,
    settings: settings,
    secrets: secrets,
  );

  setUp(() {
    fake = FakeSync();
    settings = MemorySettings();
    secrets = MemorySecretStore();
  });

  test('creates an encrypted graph, keeps the key and reconnects', () async {
    final first = newApp();
    expect(
      await first.sync.enableEncrypted(
        _url,
        ' g ',
        's3cret',
        passphrase: _passphrase,
        create: true,
      ),
      isTrue,
    );
    expect(fake.calls, [
      'createEncrypted g',
      'connectEncrypted $_url g s3cret key-g',
    ]);
    expect(secrets.values, {
      syncTokenSecret: 's3cret',
      syncKeySecret('g'): 'key-g',
    });
    final saved = '${settings.data}';
    expect(saved, contains('sync.encrypted'));
    expect(saved, isNot(contains('key-g')));
    expect(saved, isNot(contains(_passphrase)));
    first.dispose();

    fake.calls.clear();
    final second = newApp();
    second.sync.start();
    await pumpEventQueue();
    expect(fake.calls, ['connectEncrypted $_url g s3cret key-g']);
    second.dispose();
  });

  test('never falls back to plaintext', () async {
    final app = newApp();
    await app.sync.enableEncrypted(
      _url,
      'g',
      't',
      passphrase: _passphrase,
      create: true,
    );
    expect(await app.sync.enable(_url, 'g', ''), isFalse);
    expect(app.sync.error, contains('is encrypted'));
    expect(app.sync.encrypted, isTrue);
    app.dispose();

    // The keystore was reset: no key, so no connection of any kind.
    secrets.values.remove(syncKeySecret('g'));
    fake.calls.clear();
    final again = newApp();
    again.sync.start();
    await pumpEventQueue();
    expect(fake.calls, isEmpty);
    expect(again.sync.connected, isFalse);
    expect(again.sync.error, contains('Join it with its passphrase'));
    // The passphrase brings it back.
    expect(
      await again.sync.enableEncrypted(_url, 'g', '', passphrase: _passphrase),
      isTrue,
    );
    expect(secrets.values[syncKeySecret('g')], 'key-g');
    again.dispose();
  });

  test('a wrong passphrase or a broken keystore changes nothing', () async {
    fake.graphs['g'] = _passphrase;
    final app = newApp();
    expect(
      await app.sync.enableEncrypted(_url, 'g', 't', passphrase: 'wrong'),
      isFalse,
    );
    expect(app.sync.error, 'wrong passphrase');
    expect(app.sync.enabled || app.sync.encrypted, isFalse);
    expect(secrets.values, isEmpty);
    app.dispose();

    secrets = _BrokenKeystore();
    final broken = newApp();
    expect(
      await broken.sync.enableEncrypted(
        _url,
        'g',
        't',
        passphrase: _passphrase,
      ),
      isFalse,
    );
    expect(broken.sync.error, 'no keyring');
    expect(fake.calls.where((c) => c.startsWith('connect')), isEmpty);
    broken.dispose();
  });

  test('checks new passphrases', () {
    expect(passphraseProblem('short', 'short'), contains('12'));
    expect(passphraseProblem(' ' * 20, ' ' * 20), isNotNull);
    expect(passphraseProblem(_passphrase, 'other'), contains('different'));
    expect(passphraseProblem(_passphrase, _passphrase), isNull);
  });

  Future<AppState> openSettings(WidgetTester tester) async {
    tester.view.physicalSize = const Size(360, 2400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final app = newApp();
    await tester.pumpWidget(
      AppScope(
        state: app,
        child: MaterialApp(
          theme: buildTheme(Brightness.light),
          home: const Scaffold(body: SettingsView()),
        ),
      ),
    );
    await tester.pumpAndSettle();
    return app;
  }

  Finder key(String name) => find.byKey(ValueKey(name));
  String text(WidgetTester tester, String name) =>
      tester.widget<TextField>(key(name)).controller!.text;
  // The status is polled for ever while connected: pumpAndSettle would not end.
  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  testWidgets('moves a plaintext graph to a new encrypted one', (tester) async {
    settings.data = {
      'prefs': {
        'sync.enabled': true,
        'sync.url': _url,
        'sync.graph': 'old-graph',
      },
    };
    secrets.values[syncTokenSecret] = 't';
    final app = await openSettings(tester);
    expect(key('sync-passphrase'), findsNothing);

    await tester.tap(key('sync-encrypt'));
    await settle(tester);
    expect(text(tester, 'sync-graph'), isNot('old-graph'));
    expect(find.textContaining('nobody can recover'), findsOneWidget);
    expect(
      find.textContaining('does not encrypt the notes on this device'),
      findsOneWidget,
    );

    await tester.enterText(key('sync-passphrase'), _passphrase);
    await tester.enterText(key('sync-passphrase-repeat'), 'something else');
    await tester.tap(key('sync-enable'));
    await settle(tester);
    expect(find.text('The two passphrases are different.'), findsOneWidget);
    expect(fake.calls, isEmpty);

    await tester.enterText(key('sync-passphrase-repeat'), _passphrase);
    await tester.tap(key('sync-enable'));
    await settle(tester);
    final id = app.sync.graphId;
    expect(fake.graphs, {id: _passphrase});
    expect(app.sync.encrypted, isTrue);
    expect(find.textContaining('"old-graph" is still on the server'), findsOne);
    expect(find.textContaining('This graph is encrypted.'), findsOneWidget);
    expect(key('sync-passphrase'), findsNothing);
    await tester.tap(find.text('I have deleted it'));
    await settle(tester);
    expect(find.textContaining('old-graph'), findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    app.dispose();
  });

  testWidgets('joins, shows the recovery key and changes the passphrase', (
    tester,
  ) async {
    fake.graphs['shared'] = _passphrase;
    final app = await openSettings(tester);
    await tester.enterText(key('sync-url'), _url);
    await tester.enterText(key('sync-graph'), 'shared');
    await tester.enterText(key('sync-token'), 't');
    await tester.tap(find.text('Test connection'));
    await settle(tester);
    expect(find.textContaining('join it with its passphrase'), findsOneWidget);
    await tester.tap(key('sync-encrypt'));
    await settle(tester);
    expect(text(tester, 'sync-graph'), 'shared');
    await tester.tap(find.text('Already encrypted'));
    await settle(tester);
    expect(key('sync-passphrase-repeat'), findsNothing);

    await tester.enterText(key('sync-passphrase'), 'not this one');
    await tester.tap(key('sync-enable'));
    await settle(tester);
    expect(find.text('wrong passphrase'), findsOneWidget);
    expect(app.sync.enabled, isFalse);

    await tester.enterText(key('sync-passphrase'), _passphrase);
    await tester.tap(key('sync-enable'));
    await settle(tester);
    expect(app.sync.connected, isTrue);
    expect(find.textContaining('is still on the server'), findsNothing);

    await tester.tap(find.text('Recovery key…'));
    await settle(tester);
    expect(find.text('key-shared'), findsOneWidget);
    await tester.tap(find.text('Close'));
    await settle(tester);

    await tester.tap(find.text('Change passphrase…'));
    await settle(tester);
    await tester.enterText(key('passphrase-new'), 'short');
    await tester.enterText(key('passphrase-repeat'), 'short');
    await tester.tap(find.text('Change'));
    await settle(tester);
    expect(find.textContaining('at least 12'), findsOneWidget);
    await tester.enterText(key('passphrase-new'), 'a brand new passphrase');
    await tester.enterText(key('passphrase-repeat'), 'a brand new passphrase');
    await tester.tap(find.text('Change'));
    await settle(tester);
    expect(fake.graphs['shared'], 'a brand new passphrase');
    expect(find.text('Change passphrase'), findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    app.dispose();
  });

  testWidgets('going back to plaintext asks and needs another graph', (
    tester,
  ) async {
    settings.data = {
      'prefs': {
        'sync.enabled': true,
        'sync.encrypted': true,
        'sync.url': _url,
        'sync.graph': 'g',
      },
    };
    secrets.values.addAll({syncTokenSecret: 't', syncKeySecret('g'): 'key-g'});
    final app = await openSettings(tester);
    expect(find.textContaining('This graph is encrypted.'), findsOneWidget);
    await tester.tap(key('sync-encrypt'));
    await settle(tester);
    expect(text(tester, 'sync-graph'), isEmpty);
    expect(find.textContaining('readable on the server'), findsOneWidget);
    await tester.enterText(key('sync-graph'), 'open');
    await tester.tap(key('sync-enable'));
    await settle(tester);
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(fake.calls, isEmpty);
    await tester.tap(key('sync-enable'));
    await settle(tester);
    await tester.tap(find.text('Sync unencrypted'));
    await settle(tester);
    expect(fake.calls, ['connect $_url open t']);
    expect(app.sync.encrypted, isFalse);
    await tester.pumpWidget(const SizedBox());
    app.dispose();
  });
}
