import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/editing_backend.dart';
import 'package:synapse/src/state/app_state.dart';

import 'support/editing_fake.dart';
import 'support/memory_backend.dart';
import 'undo_test.dart' show blockField, chord, pump, settle, texts;

TemplateDto template(String id, String name, {TemplateSource? source}) =>
    TemplateDto(
      id: id,
      name: name,
      source: source ?? TemplateSource.page,
      pageId: id,
      pageTitle: 'Host',
      journal: false,
    );

void main() {
  testWidgets('/template picks one and inserts it at the cursor', (
    tester,
  ) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    fake.templateList.addAll([
      template('t1', 'Meeting'),
      template('t2', 'Steps', source: TemplateSource.block),
    ]);
    fake.templateBlocks['t2'] = ['first', 'second'];
    final p = b.createPage('Page');
    b.seed(p.id, [(0, 'one'), (0, 'x'), (0, 'three')]);
    await pump(tester, b, route: PageTarget(id: p.id));
    await tester.tap(find.text('x'));
    await settle(tester, 300);
    await tester.enterText(blockField('x'), '/temp');
    await settle(tester, 300);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester, 500);
    expect(find.text('Insert a template'), findsOneWidget);
    expect(find.text('In Host'), findsOneWidget);
    await tester.enterText(
      find.widgetWithText(TextField, 'Search templates'),
      'ste',
    );
    await settle(tester, 200);
    expect(find.text('Meeting'), findsNothing);
    await tester.tap(find.byKey(const ValueKey('template-t2')));
    await settle(tester);
    expect(texts(b, p.id), ['one', 'first', 'second', 'three']);
    expect(blockField('first'), findsOneWidget);
    await chord(tester, LogicalKeyboardKey.keyZ);
    expect(texts(b, p.id), ['one', '', 'three']);
  });

  testWidgets('cancelling the picker goes back to the block', (tester) async {
    final b = MemoryBackend();
    FakeEditing(b);
    final p = b.createPage('Page');
    b.seed(p.id, [(0, 'x')]);
    await pump(tester, b, route: PageTarget(id: p.id));
    await tester.tap(find.text('x'));
    await settle(tester, 300);
    await tester.enterText(blockField('x'), 'x /template');
    await settle(tester, 300);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester, 500);
    expect(find.textContaining('No templates yet'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(texts(b, p.id), ['x ']);
    expect(blockField('x '), findsOneWidget);
  });

  testWidgets('the page menu marks and unmarks a template', (tester) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    final p = b.createPage('Page');
    await pump(tester, b, route: PageTarget(id: p.id));
    for (final (label, on) in [
      ('Use as template', true),
      ('Stop using as template', false),
    ]) {
      await tester.tap(find.byKey(const ValueKey('page-menu')));
      await settle(tester, 500);
      await tester.tap(find.text(label));
      await settle(tester, 500);
      expect(fake.templatePages.contains(p.id), on);
    }
    expect(tester.takeException(), isNull);
  });

  testWidgets('settings choose the journal template at phone width', (
    tester,
  ) async {
    final b = MemoryBackend();
    final fake = FakeEditing(b);
    fake.templateList.addAll([
      template('t1', 'Daily with a rather long name that does not fit'),
      template('t2', 'Steps', source: TemplateSource.block),
    ]);
    await pump(
      tester,
      b,
      route: const SettingsRoute(),
      size: const Size(360, 720),
    );
    await tester.scrollUntilVisible(
      find.byKey(const ValueKey('journal-template')),
      200,
      scrollable: find.byType(Scrollable).last,
    );
    await tester.ensureVisible(find.byKey(const ValueKey('journal-template')));
    await settle(tester, 300);
    await tester.tap(find.byKey(const ValueKey('journal-template')));
    await settle(tester, 500);
    await tester.tap(find.textContaining('Daily').last);
    await settle(tester, 500);
    expect(fake.journalTemplate, 't1');
    expect(tester.takeException(), isNull);
  });
}
