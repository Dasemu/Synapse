import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/settings_view.dart';
import 'package:synapse/src/views/shell.dart';

import 'support/memory_backend.dart';

/// Android 15 draws apps behind the status and navigation bars.
Future<void> pumpPhone(
  WidgetTester tester, {
  Brightness brightness = Brightness.light,
}) async {
  tester.view.physicalSize = const Size(400, 800);
  tester.view.devicePixelRatio = 1;
  tester.view.padding = const FakeViewPadding(top: 40, bottom: 24);
  tester.view.viewPadding = const FakeViewPadding(top: 40, bottom: 24);
  addTearDown(tester.view.reset);
  final app = AppState(MemoryBackend())..go(const SettingsRoute());
  await tester.pumpWidget(
    AppScope(
      state: app,
      child: MaterialApp(theme: buildTheme(brightness), home: const Shell()),
    ),
  );
  await tester.pump(const Duration(milliseconds: 300));
}

void main() {
  testWidgets('the top bar and the view stay clear of the system bars', (
    tester,
  ) async {
    await pumpPhone(tester);
    final menu = tester.getRect(find.byIcon(Icons.menu_rounded));
    expect(menu.top, greaterThanOrEqualTo(40));
    expect(
      tester.getRect(find.byType(SettingsView)).bottom,
      lessThanOrEqualTo(800 - 24),
    );
  });

  for (final (theme, icons) in [
    (Brightness.light, Brightness.dark),
    (Brightness.dark, Brightness.light),
  ]) {
    testWidgets('the system bar icons contrast with the $theme theme', (
      tester,
    ) async {
      await pumpPhone(tester, brightness: theme);
      final style = SystemChrome.latestStyle;
      expect(style?.statusBarIconBrightness, icons);
      expect(style?.systemNavigationBarIconBrightness, icons);
    });
  }
}
