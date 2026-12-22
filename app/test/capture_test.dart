import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/app.dart';
import 'package:synapse/src/state/capture_controller.dart';
import 'package:synapse/src/state/keymap.dart';
import 'package:synapse/src/state/settings.dart';
import 'package:synapse/src/views/capture_dialog.dart';
import 'package:synapse/src/views/capture_settings.dart';

import 'support/capture_fake.dart';

List<String> journal(AssetBackend b) => [
  for (final n in b.outlines['j-${b.todayDate}'] ?? const []) n.content,
];

void main() {
  group('blocks', () {
    test('a URL with a title becomes a link', () {
      expect(captureText('', ' https://a.dev/x '), 'https://a.dev/x');
      expect(
        captureText('A [draft]', 'https://a.dev/x_(1)'),
        '[A (draft)](https://a.dev/x_%281%29)',
      );
      expect(captureText('Title', 'some text'), 'Title\nsome text');
      expect(captureText('Title', 'Title and more'), 'Title and more');
      expect(captureText('', '  '), '');
    });

    test('images are embedded, other files linked', () {
      expect(captureFile('a.PNG', 'h'), '![a.PNG](asset://h)');
      expect(captureFile('photo', 'h', mime: 'image/jpeg'), startsWith('!'));
      expect(captureFile('n.txt', 'h'), '[n.txt](asset://h)');
    });

    test('hotkeys need a modifier and a known key', () {
      Combo c(LogicalKeyboardKey k, {bool ctrl = false}) =>
          Combo(k, ctrl: ctrl);
      expect(CaptureController.keyName(CaptureController.defaultHotkey), 'n');
      expect(CaptureController.keyName(c(LogicalKeyboardKey.f9)), 'F9');
      expect(
        CaptureController.keyName(c(LogicalKeyboardKey.space, ctrl: true)),
        'space',
      );
      expect(CaptureController.keyName(c(LogicalKeyboardKey.keyA)), isNull);
      expect(
        CaptureController.keyName(c(LogicalKeyboardKey.home, ctrl: true)),
        isNull,
      );
    });
  });

  testWidgets('a share is saved to today, then discarded', (tester) async {
    final runner = FakeCaptureRunner(tester)
      ..shares.add({
        'id': 's1',
        'title': 'Page',
        'text': 'https://a.dev',
        'files': [
          {'path': '/inbox/s1/0/cat.png', 'name': 'cat.png', 'mime': ''},
        ],
      });
    final backend = AssetBackend();
    await tester.pumpWidget(SynapseApp(backend: backend));
    await tester.pumpAndSettle();

    expect(journal(backend), [
      '[Page](https://a.dev)',
      '![cat.png](asset://hash1)',
    ]);
    expect(runner.discarded, ['s1']);
    expect(find.text("Added to today's journal"), findsOneWidget);
  });

  testWidgets('a share that cannot be saved is kept', (tester) async {
    final runner = FakeCaptureRunner(tester)
      ..shares.add({
        'id': 's1',
        'text': 'note',
        'files': [
          {'path': '/inbox/missing.png', 'name': 'missing.png'},
        ],
      });
    final backend = AssetBackend();
    await tester.pumpWidget(SynapseApp(backend: backend));
    await tester.pumpAndSettle();

    expect(journal(backend), isEmpty);
    expect(runner.discarded, isEmpty);
    expect(find.textContaining('Could not capture'), findsOneWidget);
  });

  testWidgets('a requested capture opens the dialog and saves', (tester) async {
    FakeCaptureRunner(tester).capture = true;
    final backend = AssetBackend();
    await tester.pumpWidget(SynapseApp(backend: backend));
    await tester.pumpAndSettle();

    expect(find.byType(CaptureDialog), findsOneWidget);
    await tester.enterText(
      find.byKey(const ValueKey('capture-text')),
      'remember this',
    );
    await tester.tap(find.text('Add to today'));
    await tester.pumpAndSettle();

    expect(find.byType(CaptureDialog), findsNothing);
    expect(journal(backend), contains('remember this'));
  });

  testWidgets('the in-app shortcut opens the dialog', (tester) async {
    FakeCaptureRunner(tester);
    await tester.pumpWidget(SynapseApp(backend: AssetBackend()));
    await tester.pumpAndSettle();

    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();

    expect(find.byType(CaptureDialog), findsOneWidget);
  });

  testWidgets(
    'the global hotkey is off until enabled and reports why it fails',
    (tester) async {
      tester.view.physicalSize = const Size(400, 2400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final runner = FakeCaptureRunner(tester);
      final store = MemorySettings()
        ..data = {
          'tabs': {
            'items': [
              {'t': 'settings'},
            ],
          },
        };
      await tester.pumpWidget(
        SynapseApp(backend: AssetBackend(), settings: store),
      );
      await tester.pumpAndSettle();
      final toggle = find.byKey(const ValueKey('capture-hotkey-enabled'));
      await tester.scrollUntilVisible(
        toggle,
        300,
        scrollable: find.descendant(
          of: find.byType(ListView).last,
          matching: find.byType(Scrollable),
        ),
      );
      expect(runner.hotkey, isNull);

      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(runner.hotkey, {
        'key': 'n',
        'ctrl': true,
        'shift': false,
        'alt': true,
      });

      runner.hotkeyError = PlatformException(
        code: 'unsupported',
        message: 'Not on Wayland',
      );
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(
        find.descendant(
          of: find.byType(CaptureSettings),
          matching: find.text('Not on Wayland'),
        ),
        findsOneWidget,
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.linux),
  );
}
