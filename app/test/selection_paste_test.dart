import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/editor/html_markdown.dart';
import 'package:synapse/src/editor/paste.dart';

import 'editor_keys_test.dart' show Harness, edit, pumpOutline;

/// A clipboard holding `text` and, optionally, `html`. Returns what was copied to it.
List<String> clipboard(WidgetTester tester, {String? text, String? html}) {
  final copied = <String>[];
  final messenger = tester.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') {
      copied.add((call.arguments as Map)['text'] as String);
    }
    return call.method == 'Clipboard.getData' && text != null
        ? {'text': text}
        : null;
  });
  const channel = MethodChannel('synapse/clipboard');
  messenger.setMockMethodCallHandler(
    channel,
    (_) async => html == null ? null : Uint8List.fromList(utf8.encode(html)),
  );
  addTearDown(() {
    messenger.setMockMethodCallHandler(SystemChannels.platform, null);
    messenger.setMockMethodCallHandler(channel, null);
  });
  return copied;
}

Future<void> press(
  WidgetTester tester,
  LogicalKeyboardKey key, {
  bool ctrl = false,
  bool shift = false,
  bool alt = false,
}) async {
  final mods = [
    if (ctrl) LogicalKeyboardKey.controlLeft,
    if (shift) LogicalKeyboardKey.shiftLeft,
    if (alt) LogicalKeyboardKey.altLeft,
  ];
  for (final m in mods) {
    await tester.sendKeyDownEvent(m);
  }
  await tester.sendKeyEvent(key);
  for (final m in mods.reversed) {
    await tester.sendKeyUpEvent(m);
  }
  await tester.pump();
  await tester.pump();
}

/// Lets the delayed save and the structure check run.
Future<void> settle(WidgetTester tester) async {
  await tester.pump(const Duration(milliseconds: 700));
  await tester.pumpAndSettle();
}

List<String> selected(Harness h) => [
  for (final n in h.controller.nodes)
    if (h.controller.selection.contains(n)) n.content,
];

const rows = [(0, 'one'), (0, 'two'), (1, 'child'), (0, 'three')];

void main() {
  const up = LogicalKeyboardKey.arrowUp;
  const down = LogicalKeyboardKey.arrowDown;

  testWidgets('Shift+Up/Down selects blocks and reaches further', (t) async {
    final h = await pumpOutline(t, rows);
    await edit(t, h, 'one');
    await press(t, down, shift: true);
    expect(h.controller.focusedId, isNull);
    expect(selected(h), ['one']);
    await press(t, down, shift: true);
    expect(selected(h), ['one', 'two', 'child']);
    // Past the child, which was already selected with its parent.
    await press(t, down, shift: true);
    expect(selected(h), ['one', 'two', 'child', 'three']);
    await press(t, up, shift: true);
    expect(selected(h), ['one', 'two', 'child']);
    await press(t, down);
    expect(selected(h), ['three']);
    await press(t, LogicalKeyboardKey.enter);
    expect(h.controller.focusedId, h.controller.nodes.last.id);
    expect(h.controller.hasSelection, isFalse);
    await settle(t);
  });

  testWidgets('copy, cut and delete act on the whole selection', (t) async {
    final copied = clipboard(t);
    final h = await pumpOutline(t, rows);
    await edit(t, h, 'two');
    await press(t, down, shift: true);
    await press(t, LogicalKeyboardKey.keyC, ctrl: true);
    expect(copied.single, '- two\n\t- child');
    await press(t, down, shift: true);
    await press(t, LogicalKeyboardKey.keyX, ctrl: true);
    await settle(t);
    expect(copied.last, '- two\n\t- child\n- three');
    expect(h.local, [(0, 'one')]);
    expect(h.stored, [(0, 'one')]);
  });

  testWidgets('Tab, Shift+Tab and Alt+Shift move the selection', (t) async {
    final h = await pumpOutline(t, [(0, 'a'), (0, 'b'), (0, 'c'), (0, 'd')]);
    await edit(t, h, 'b');
    await press(t, down, shift: true);
    await press(t, down, shift: true);
    await press(t, LogicalKeyboardKey.tab);
    await settle(t);
    expect(h.stored, [(0, 'a'), (1, 'b'), (1, 'c'), (0, 'd')]);
    expect(h.local, h.stored);
    await press(t, LogicalKeyboardKey.tab, shift: true);
    await settle(t);
    expect(h.stored, [(0, 'a'), (0, 'b'), (0, 'c'), (0, 'd')]);
    await press(t, up, alt: true, shift: true);
    await settle(t);
    expect(h.stored, [(0, 'b'), (0, 'c'), (0, 'a'), (0, 'd')]);
    expect(h.local, h.stored);
    expect(selected(h), ['b', 'c']);
    await press(t, LogicalKeyboardKey.escape);
    expect(h.controller.hasSelection, isFalse);
  });

  testWidgets('pasting a list makes blocks', (t) async {
    clipboard(t, text: '- x\n\t- y\n- z');
    final h = await pumpOutline(t, [(0, ''), (0, 'end')]);
    await edit(t, h, '');
    await press(t, LogicalKeyboardKey.keyV, ctrl: true);
    await settle(t);
    expect(h.stored, [(0, 'x'), (1, 'y'), (0, 'z'), (0, 'end')]);
    expect(h.local, h.stored);
    expect(h.controller.byId(h.controller.focusedId!)!.content, 'z');
  });

  testWidgets('pasting after selected blocks', (t) async {
    clipboard(t, text: 'new');
    final h = await pumpOutline(t, rows);
    await edit(t, h, 'two');
    await press(t, down, shift: true);
    await press(t, LogicalKeyboardKey.keyV, ctrl: true);
    await settle(t);
    expect(h.stored, [
      (0, 'one'),
      (0, 'two'),
      (1, 'child'),
      (0, 'new'),
      (0, 'three'),
    ]);
    expect(h.local, h.stored);
  });

  testWidgets('formatted paste, and Ctrl+Shift+V for plain', (t) async {
    clipboard(
      t,
      text: 'bold and link',
      html: '<p><b>bold</b> and <a href="https://example.com">link</a></p>',
    );
    final h = await pumpOutline(t, [(0, '> ')]);
    await edit(t, h, '> ');
    await press(t, LogicalKeyboardKey.keyV, ctrl: true);
    expect(
      h.controller.nodes.single.content,
      '> **bold** and [link](https://example.com)',
    );
    h.controller.replaceText(h.controller.nodes.single, '', caret: 0);
    await t.pump();
    await press(t, LogicalKeyboardKey.keyV, ctrl: true, shift: true);
    expect(h.controller.nodes.single.content, 'bold and link');
    await settle(t);
  });

  group('HTML to Markdown', () {
    test('headings, nested lists and inline marks', () {
      expect(
        htmlToMarkdown(
          '<meta charset="utf-8"><h2>Title</h2><ul><li><p><em>a</em></p>'
          '<ul><li>b &amp; c</li></ul></li><li><del>d</del></li></ul>'
          '<pre><code>x = 1\n  y</code></pre>',
        ),
        '## Title\n\n- *a*\n\t- b & c\n- ~~d~~\n\n```\nx = 1\n  y\n```',
      );
    });

    test('Google Docs styles', () {
      expect(
        htmlToMarkdown(
          '<b style="font-weight:normal"><p><span style="font-weight:700">A'
          '</span><span style="font-weight:400"> b</span></p></b>',
        ),
        '**A** b',
      );
    });

    test('code editors keep their plain text', () {
      expect(
        htmlToMarkdown('<div><div><span>  if (a) b();</span></div></div>'),
        isNull,
      );
    });

    test('CF_HTML fragments and UTF-16', () {
      final windows = utf8.encode(
        'Version:0.9\r\nStartHTML:1\r\n<html><!--StartFragment-->'
        '<i>a</i><!--EndFragment--></html>',
      );
      expect(decodeClipboardHtml(Uint8List.fromList(windows)), '<i>a</i>');
      final firefox = [0xff, 0xfe];
      for (final c in '<i>ñ</i>'.codeUnits) {
        firefox.addAll([c & 0xff, c >> 8]);
      }
      expect(decodeClipboardHtml(Uint8List.fromList(firefox)), '<i>ñ</i>');
    });
  });

  group('parsing blocks', () {
    test('paragraphs and code', () {
      expect(parseBlocks('a\nb\n\nc').map((b) => b.content), ['a\nb', 'c']);
      expect(parseBlocks('def f():\n\n    pass'), hasLength(1));
    });

    test('a copied list reads back', () {
      final list = [
        PasteBlock('TODO a\nmore', [PasteBlock('```\n- not a bullet\n```')]),
        PasteBlock('1. b'),
      ];
      final text = blocksToMarkdown(list);
      expect(blocksToMarkdown(parseBlocks(text)), text);
      expect(parseBlocks('- [x] done').single.content, 'DONE done');
    });
  });
}
