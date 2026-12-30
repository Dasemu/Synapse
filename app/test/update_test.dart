import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/update_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/state/update_controller.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/update_settings.dart';
import 'package:synapse/src/widgets/update_banner.dart';

import 'support/memory_backend.dart';
import 'support/update_fake.dart';

void main() {
  late FakeUpdates fake;
  late AppState app;

  setUp(() {
    fake = FakeUpdates();
    app = AppState(
      MemoryBackend()..services.updates = fake,
      settings: MemorySettings(),
    );
  });

  Future<void> show(WidgetTester tester, Widget child) => tester.pumpWidget(
    AppScope(
      state: app,
      child: MaterialApp(
        theme: buildTheme(Brightness.light),
        home: Scaffold(body: child),
      ),
    ),
  );

  testWidgets('offers a new release and installs it', (tester) async {
    await show(tester, const UpdateBanner());
    expect(find.byKey(const ValueKey('update-banner')), findsNothing);

    await app.updates.check(quiet: true);
    await tester.pump();
    expect(find.text('Synapse 1.5.0 is available.'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('update-install')));
    await tester.pumpAndSettle();
    expect(fake.log, ['download', 'install package', 'restart']);
  });

  testWidgets('only tells when it cannot install it', (tester) async {
    fake.installable = false;
    await app.updates.check(quiet: true);
    await show(tester, const UpdateBanner());
    expect(find.byKey(const ValueKey('update-install')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('update-page')));
    expect(fake.log, ['open https://example.test/1.5.0']);
  });

  testWidgets('a version put off stays quiet until the next one', (
    tester,
  ) async {
    await app.updates.check(quiet: true);
    await show(tester, const UpdateBanner());
    await tester.tap(find.byKey(const ValueKey('update-later')));
    await tester.pump();
    expect(find.byKey(const ValueKey('update-banner')), findsNothing);
    expect(app.pref(dismissedUpdatePref), '1.5.0');

    fake.latest = '1.6.0';
    await app.updates.check(quiet: true);
    await tester.pump();
    expect(find.text('Synapse 1.6.0 is available.'), findsOneWidget);
  });

  testWidgets('a failed download says why and offers the page', (tester) async {
    fake.downloadError = 'no space left';
    await app.updates.check(quiet: true);
    await show(tester, const UpdateBanner());
    await tester.tap(find.byKey(const ValueKey('update-install')));
    await tester.pumpAndSettle();
    expect(find.textContaining('no space left'), findsOneWidget);
    expect(find.byKey(const ValueKey('update-page')), findsOneWidget);
    expect(app.updates.installing, isFalse);
  });

  testWidgets('asks for the permission to install', (tester) async {
    fake.outcome = InstallOutcome.needsPermission;
    await app.updates.check(quiet: true);
    await show(tester, const UpdateBanner());
    await tester.tap(find.byKey(const ValueKey('update-install')));
    await tester.pumpAndSettle();
    expect(find.textContaining('Allow Synapse'), findsOneWidget);
    expect(fake.log, isNot(contains('restart')));
  });

  testWidgets('checks from the settings', (tester) async {
    fake.latest = null;
    await show(tester, const SingleChildScrollView(child: UpdateSettings()));
    expect(find.text('Version 1.4.0'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('update-check')));
    await tester.pumpAndSettle();
    expect(find.text('Synapse is up to date.'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('update-auto')));
    await tester.pump();
    expect(app.updates.automatic, isFalse);
  });

  test(
    'looks at start unless turned off, never in a development build',
    () async {
      app.updates.start();
      await Future<void>.delayed(Duration.zero);
      expect(app.updates.available?.version, '1.5.0');

      app.updates.available = null;
      app.setPref(autoUpdateCheckPref, false);
      app.updates.start();
      await Future<void>.delayed(Duration.zero);
      expect(app.updates.available, isNull);

      fake.currentVersion = '';
      await app.updates.check();
      expect(app.updates.available, isNull);
      app.dispose();
    },
  );
}
