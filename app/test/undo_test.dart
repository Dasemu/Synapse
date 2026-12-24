import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/state/outline_controller.dart';
import 'package:synapse/src/state/write_queue.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/shell.dart';

import 'support/editing_fake.dart';
import 'support/memory_backend.dart';

Future<void> settle(WidgetTester tester, [int ms = 1200]) async {
  for (var i = 0; i < ms ~/ 100; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

Future<AppState> pump(
  WidgetTester tester,
  MemoryBackend b, {
  AppRoute? route,
  Size size = const Size(1600, 1000),
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final app = AppState(b);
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
  return app;
}

Future<void> chord(
  WidgetTester tester,
  LogicalKeyboardKey key, {
  bool shift = false,
}) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  if (shift) await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
  await tester.sendKeyEvent(key);
  if (shift) await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await settle(tester);
}

/// The text field of the block being edited (the page title is a field too).
Finder blockField(String text) => find.byWidgetPredicate(
  (w) =>
      w is TextField &&
      w.focusNode?.hasFocus == true &&
      w.controller!.text == text,
);

List<String> texts(MemoryBackend b, String page) => [
  for (final n in b.outlines[page]!) n.content,
];

/// Answers `outline` when told to.
class _SlowBackend extends MemoryBackend {
  Completer<void>? gate;

  @override
  Future<List<BlockDto>> outline(String pageId) async {
    final read = await super.outline(pageId);
    await gate?.future;
    return read;
  }
}

void main() {
  test('refreshing keeps what is written while the page is read', () async {
    final b = _SlowBackend();
    final p = b.createPage('P');
    final ids = b.seed(p.id, [(0, 'one'), (0, 'two')]);
    final c = OutlineController(
      backend: b,
      queue: WriteQueue(),
      pageId: p.id,
      blocks: (await b.page(p.id))!.blocks,
      saveDelay: const Duration(milliseconds: 1),
    );
    addTearDown(c.dispose);
    // Changed outside the editor.
    await b.updateBlock(ids[0], 'one!');
    final gate = b.gate = Completer<void>();
    final done = c.refresh();
    await pumpEventQueue();
    // Meanwhile: text that is also saved, and a new block.
    c.setText(c.nodes[1], 'two, typed');
    c.flushAll();
    c.split(c.nodes[1], 'two, typed'.length);
    final concurrent = c.refresh(); // must not make the two chase each other
    b.gate = null;
    gate.complete();
    await Future.wait([done, concurrent]).timeout(const Duration(seconds: 5));
    expect([for (final n in c.nodes) n.content], ['one!', 'two, typed', '']);
    expect(texts(b, p.id), ['one!', 'two, typed', '']);
    expect(c.focusedId, c.nodes.last.id);
  });

  test(
    'one queue task is one step, and a failing hook never fails a write',
    () async {
      final q = WriteQueue();
      final log = <String>[];
      q.onBefore = () async => log.add('(');
      q.onAfter = () async {
        log.add(')');
        throw StateError('undo is broken');
      };
      expect(
        await q.run(() async {
          log.addAll(['a', 'b']);
          return 7;
        }),
        7,
      );
      await expectLater(q.run<void>(() async => throw 'no'), throwsA('no'));
      expect(log.join(), '(ab)()');
    },
  );

  testWidgets('Ctrl+Z saves pending text first and keeps the editor open', (
    tester,
  ) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    final p = b.createPage('Page');
    b.seed(p.id, [(0, 'one'), (0, 'two')]);
    await pump(tester, b, route: PageTarget(id: p.id));
    await tester.tap(find.text('one'));
    await settle(tester, 300);
    await tester.enterText(blockField('one'), 'one more');
    // Not saved yet: undo flushes it, then reverts it.
    expect(texts(b, p.id), ['one', 'two']);
    await chord(tester, LogicalKeyboardKey.keyZ);
    expect(texts(b, p.id), ['one', 'two']);
    expect(blockField('one'), findsOneWidget);

    await chord(tester, LogicalKeyboardKey.keyZ, shift: true);
    expect(texts(b, p.id), ['one more', 'two']);
    expect(blockField('one more'), findsOneWidget);
    await chord(tester, LogicalKeyboardKey.keyZ);
    await chord(tester, LogicalKeyboardKey.keyY);
    expect(texts(b, p.id), ['one more', 'two']);
    expect(fake.steps, 1);
  });

  testWidgets('Ctrl+Z right after fast typing undoes through the app too', (
    tester,
  ) async {
    final b = MemoryBackend();
    FakeEditing(b);
    final p = b.createPage('Page');
    b.seed(p.id, [(0, 'one')]);
    final app = await pump(tester, b, route: PageTarget(id: p.id));
    await tester.tap(find.text('one'));
    await settle(tester, 300);
    // The platform inserts the x after the app has seen Ctrl+Z.
    await tester.sendKeyEvent(LogicalKeyboardKey.keyX, character: 'x');
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyZ);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    tester.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: 'onex',
        selection: TextSelection.collapsed(offset: 4),
      ),
    );
    await settle(tester);
    expect(blockField('one'), findsOneWidget);
    expect(texts(b, p.id), ['one']);
    expect(app.undo.canRedo, isTrue);
  });

  testWidgets('splitting a block is one step', (tester) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    final p = b.createPage('Page');
    b.seed(p.id, [(0, 'one two')]);
    await pump(tester, b, route: PageTarget(id: p.id));
    await tester.tap(find.text('one two'));
    await settle(tester, 300);
    tester.widget<TextField>(blockField('one two')).controller!.selection =
        const TextSelection.collapsed(offset: 3);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester);
    expect(texts(b, p.id), ['one', ' two']);
    expect(fake.steps, 1);
    await chord(tester, LogicalKeyboardKey.keyZ);
    expect(texts(b, p.id), ['one two']);
    expect(find.text('one two'), findsOneWidget);
    expect(find.text(' two'), findsNothing);
  });

  testWidgets('undo opens the affected page and leaves deleted ones', (
    tester,
  ) async {
    final b = MemoryBackend();
    FakeEditing(b);
    final p = b.createPage('Page');
    final ids = b.seed(p.id, [(0, 'text')]);
    final app = await pump(tester, b, route: const AllPagesRoute());
    await app.queue.run(() => b.updateBlock(ids.single, 'changed'));
    await app.undo.undo();
    await settle(tester);
    expect((app.route as PageTarget).id, p.id);
    expect(find.text('text'), findsOneWidget);

    final made = await app.queue.run(() => b.openPage('New'));
    app.openId(made.page.id);
    await settle(tester);
    await app.undo.undo();
    await settle(tester);
    expect(b.pages.values.map((p) => p.title), isNot(contains('New')));
    expect((app.route as PageTarget).id, p.id);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a conflict is reported and changes nothing', (tester) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    final p = b.createPage('Page');
    final ids = b.seed(p.id, [(0, 'text')]);
    final app = await pump(tester, b, route: PageTarget(id: p.id));
    await app.queue.run(() => b.updateBlock(ids.single, 'theirs'));
    fake.conflict = true;
    await app.undo.undo();
    await settle(tester, 300);
    expect(find.textContaining("Can't undo"), findsOneWidget);
    expect(texts(b, p.id), ['theirs']);
  });

  testWidgets('a title field keeps its own undo', (tester) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    final p = b.createPage('Page');
    final ids = b.seed(p.id, [(0, 'text')]);
    final app = await pump(tester, b, route: PageTarget(id: p.id));
    await app.queue.run(() => b.updateBlock(ids.single, 'changed'));
    await tester.tap(find.widgetWithText(TextField, 'Page'));
    await settle(tester, 300);
    await chord(tester, LogicalKeyboardKey.keyZ);
    expect(fake.steps, 1);
    expect(texts(b, p.id), ['changed']);
  });

  testWidgets('phones undo from the drawer and the page menu', (tester) async {
    final b = MemoryBackend();
    FakeEditing(b);
    final p = b.createPage('Page');
    final ids = b.seed(p.id, [(0, 'a')]);
    final app = await pump(
      tester,
      b,
      route: PageTarget(id: p.id),
      size: const Size(360, 720),
    );
    await app.queue.run(() => b.updateBlock(ids.single, 'b'));
    await tester.tap(find.byIcon(Icons.menu_rounded));
    await settle(tester, 500);
    await tester.tap(find.byKey(const ValueKey('undo-button')));
    await settle(tester);
    expect(texts(b, p.id), ['a']);
    expect(find.byKey(const ValueKey('undo-button')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('page-menu')));
    await settle(tester, 500);
    expect(find.byKey(const ValueKey('page-undo')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('page-redo')));
    await settle(tester);
    expect(texts(b, p.id), ['b']);
    expect(find.text('b'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
