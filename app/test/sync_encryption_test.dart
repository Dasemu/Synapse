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

class _FullDisk extends MemorySettings {
  @override
  bool save(Map<String, dynamic> d) => false;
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
      syncEncryptedSecret: 'g',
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

  test('old preferences do not take the graph back to plaintext', () async {
    final app = newApp();
    await app.sync.enable(_url, 'old', 't');
    final before = {
      ...settings.data,
      'prefs': {...settings.data['prefs'] as Map},
    };
    await app.sync.enableEncrypted(
      _url,
      'new',
      '',
      passphrase: _passphrase,
      create: true,
    );
    app.dispose();

    // Another instance of the app wrote the preferences it had read before the move.
    settings.data = {
      ...before,
      'prefs': Map<String, dynamic>.from(before['prefs'] as Map),
    };
    fake.calls.clear();
    final again = newApp();
    again.sync.start();
    await pumpEventQueue();
    expect(fake.calls, ['connectEncrypted $_url new t key-new']);
    expect(again.sync.graphId, 'new');
    expect(again.pref('sync.encrypted'), isTrue);
    expect(again.pref('sync.graph'), 'new');
    expect(again.sync.oldPlainGraph, 'old');
    // A key that is still saved is not enough to move to another encrypted graph.
    secrets.values[syncKeySecret('older')] = 'key-older';
    expect(await again.sync.enableEncrypted(_url, 'older', ''), isFalse);
    expect(fake.locked, 'new');
    expect(secrets.values[syncEncryptedSecret], 'new');
    // Only an explicit decision goes back.
    expect(await again.sync.enable(_url, 'open', ''), isFalse);
    expect(again.sync.encrypted, isTrue);
    expect(
      await again.sync.enable(_url, 'open', '', allowUnencrypted: true),
      isTrue,
    );
    expect(again.sync.encrypted, isFalse);
    again.dispose();
  });

  test('a copy of the graph from before the move needs a decision', () async {
    final app = newApp();
    await app.sync.enable(_url, 'old', 't');
    final before = Map<String, dynamic>.from(settings.data['prefs'] as Map);
    await app.sync.enableEncrypted(
      _url,
      'new',
      '',
      passphrase: _passphrase,
      create: true,
    );
    app.dispose();

    // The folder of the notes and the preferences are restored, the keystore is not.
    fake.locked = null;
    settings.data = {'prefs': before};
    fake.calls.clear();
    final again = newApp();
    again.sync.start();
    await pumpEventQueue();
    expect(fake.calls, isEmpty);
    expect(again.sync.error, contains('"new"'));
    expect(again.sync.needsConsent, isTrue);
    expect(
      await again.sync.enable(_url, 'new', '', allowUnencrypted: true),
      isFalse,
    );
    expect(
      await again.sync.enable(_url, 'old', '', allowUnencrypted: true),
      isTrue,
    );
    expect(again.sync.needsConsent, isFalse);
    again.dispose();

    // The decision is remembered.
    fake.calls.clear();
    final later = newApp();
    later.sync.start();
    await pumpEventQueue();
    expect(fake.calls, ['connect $_url old t']);
    later.dispose();
  });

  test('says when the settings could not be saved', () async {
    settings = _FullDisk();
    final app = newApp();
    expect(
      await app.sync.enableEncrypted(
        _url,
        'g',
        't',
        passphrase: _passphrase,
        create: true,
      ),
      isFalse,
    );
    expect(app.sync.connected, isTrue);
    expect(app.sync.error, contains('could not be saved'));
    expect(await app.sync.disable(), isFalse);
    expect(app.sync.connected, isFalse);
    expect(app.sync.error, contains('could not be saved'));
    app.dispose();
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

  testWidgets('says that it is not encrypted while turning it on fails', (
    tester,
  ) async {
    settings.data = {
      'prefs': {'sync.url': _url, 'sync.graph': 'old-graph'},
    };
    secrets.values[syncTokenSecret] = 't';
    final app = await openSettings(tester);
    final warning = key('sync-not-encrypted');
    await app.sync.enable(_url, 'old-graph', '');
    await settle(tester);
    expect(find.text('Status: up to date'), findsOneWidget);
    expect(warning, findsNothing);

    await tester.tap(key('sync-encrypt'));
    await tester.pump();
    await tester.enterText(key('sync-passphrase'), _passphrase);
    await tester.enterText(key('sync-passphrase-repeat'), _passphrase);
    fake.failure = Exception('server says no');
    await tester.tap(key('sync-enable'));
    await settle(tester);
    expect(find.textContaining('server says no'), findsOneWidget);
    expect(warning, findsOneWidget);
    expect(find.text('Status: up to date, NOT encrypted'), findsOneWidget);

    fake.failure = null;
    await tester.tap(key('sync-enable'));
    await settle(tester);
    expect(warning, findsNothing);
    expect(find.text('Status: up to date'), findsOneWidget);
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
