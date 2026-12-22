import 'dart:async';

import 'package:flutter/gestures.dart' show kSecondaryButton;
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/ai_backend.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/editor/block_row.dart' show BlockRow;
import 'package:synapse/src/state/ai_controller.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/settings_view.dart';
import 'package:synapse/src/views/shell.dart';

import 'support/ai_fake.dart';
import 'support/memory_backend.dart';
import 'support/search_fake.dart';

Future<(AppState, FakeAi, MemoryBackend)> pump(
  WidgetTester tester, {
  AppRoute route = const AskRoute(),
  bool configured = true,
  Size size = const Size(1600, 1400),
  void Function(MemoryBackend b)? seed,
  Map<String, Object> prefs = const {},
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final ai = FakeAi();
  final b = MemoryBackend()..services.ai = ai;
  seed?.call(b);
  final app = AppState(b);
  if (configured) app.setPref('ai.chat.kind', 'openai_compatible');
  prefs.forEach(app.setPref);
  app.go(route);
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
  return (app, ai, b);
}

Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 8; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

Future<void> tap(WidgetTester tester, Finder f) async {
  await tester.ensureVisible(f);
  await tester.tap(f);
  await settle(tester);
}

Future<void> reveal(WidgetTester tester, Key key) async {
  await tester.scrollUntilVisible(
    find.byKey(key),
    300,
    scrollable: find
        .descendant(
          of: find.byType(SettingsView),
          matching: find.byType(Scrollable),
        )
        .first,
  );
  await settle(tester);
}

void main() {
  testWidgets('without a provider the ask view explains how to set one up', (
    tester,
  ) async {
    final (_, ai, _) = await pump(tester, configured: false);
    expect(find.textContaining('No AI provider is set up'), findsOneWidget);
    expect(find.byKey(const ValueKey('ai-question')), findsNothing);
    expect(ai.calls, isEmpty);
  });

  testWidgets('an answer streams in with citations that open the page', (
    tester,
  ) async {
    late String pageId;
    final (app, ai, _) = await pump(
      tester,
      seed: (b) => pageId = b.createPage('Homelab').id,
    );
    const block = '0190a1b2-0000-7000-8000-000000000001';
    await tester.enterText(
      find.byKey(const ValueKey('ai-question')),
      'Which OS?',
    );
    await tap(tester, find.text('Ask').last);
    expect(ai.calls, ['ask Which OS?']);

    ai.emit('Debian ');
    await settle(tester);
    expect(find.textContaining('Debian'), findsOneWidget);
    expect(find.text('Stop'), findsOneWidget);

    ai.emit('(($block))', done: false);
    ai.emit(
      '',
      done: true,
      citations: [
        AiCitation(
          blockId: block,
          pageId: pageId,
          pageTitle: 'Homelab',
          excerpt: 'Runs Debian',
        ),
      ],
    );
    await settle(tester);
    expect(find.byKey(const ValueKey('ai-cite-1')), findsOneWidget);
    expect(find.textContaining('9 tokens in'), findsOneWidget);
    await tap(tester, find.byKey(const ValueKey('ai-source-$block')));
    expect((app.route as PageTarget).id, pageId);
  });

  testWidgets('stopping cancels the request and keeps the partial answer', (
    tester,
  ) async {
    final (app, ai, _) = await pump(tester, size: const Size(380, 800));
    await tester.enterText(find.byKey(const ValueKey('ai-question')), 'q');
    await tap(tester, find.text('Ask').last);
    ai.emit('Partial');
    await settle(tester);
    await tap(tester, find.text('Stop'));
    expect(ai.cancelled, [app.ai.answer!.op]);
    expect(find.textContaining('Partial'), findsOneWidget);
    expect(find.text('Stopped'), findsOneWidget);
  });

  testWidgets('an answer is saved under its question in today\'s journal', (
    tester,
  ) async {
    final (_, ai, b) = await pump(tester);
    await tester.enterText(find.byKey(const ValueKey('ai-question')), 'Why?');
    await tap(tester, find.text('Ask').last);
    ai.emit('Because.', done: true);
    await settle(tester);
    await tap(tester, find.text("Save to today's journal"));
    final journal = await b.journal(b.today());
    expect(journal.blocks.map((x) => (x.depth, x.content)), [
      (0, 'Why?'),
      (1, 'Because.'),
    ]);
  });

  testWidgets(
    'keys go to the keystore and are dropped when the provider moves',
    (tester) async {
      final (app, ai, _) = await pump(tester, route: const SettingsRoute());
      await app.ai.save(AiRole.chat, kind: 'openai', key: 'sk-1');
      expect(await app.secrets.read('ai.chat.key'), 'sk-1');
      expect(ai.chat!.key, 'sk-1');
      expect(app.pref('ai.chat.key'), isNull);

      await app.ai.save(AiRole.chat, kind: 'openai', model: 'm');
      expect(ai.chat!.key, 'sk-1', reason: 'same provider keeps its key');

      await app.ai.save(
        AiRole.chat,
        kind: 'openai_compatible',
        baseUrl: 'http://elsewhere/v1',
      );
      expect(ai.chat!.key, isNull);
      expect(await app.secrets.read('ai.chat.key'), isNull);
      await settle(tester);
      await reveal(tester, const ValueKey('ai-chat-test'));
      await tap(tester, find.byKey(const ValueKey('ai-chat-test')));
      expect(find.text('It works: OK'), findsOneWidget);
    },
  );

  testWidgets('background indexing needs consent', (tester) async {
    final (app, ai, _) = await pump(
      tester,
      route: const SettingsRoute(),
      prefs: {'ai.embed.kind': 'openai_compatible'},
    );
    await reveal(tester, const ValueKey('ai-auto-index'));
    expect(find.textContaining('3 pending'), findsOneWidget);
    await tap(tester, find.byKey(const ValueKey('ai-auto-index')));
    expect(find.textContaining('Indexing sends the text'), findsOneWidget);
    await tap(tester, find.text('Cancel'));
    expect(app.ai.autoIndex, isFalse);
    expect(ai.calls, isEmpty);

    await tap(tester, find.byKey(const ValueKey('ai-auto-index')));
    await tap(tester, find.text('Send'));
    expect(app.ai.autoIndex, isTrue);
    expect(ai.calls, ['indexBatch', 'indexBatch', 'indexBatch']);
    expect(find.textContaining('0 pending'), findsOneWidget);
  });

  for (final longPress in [false, true]) {
    final how = longPress ? 'long press' : 'right click';
    testWidgets('a $how on a bullet extracts tasks, inserted once accepted', (
      tester,
    ) async {
      late MemoryBackend backend;
      late String id;
      final (app, ai, _) = await pump(
        tester,
        seed: (b) {
          backend = b;
          id = b.createPage('Trip').id;
        },
      );
      await backend.insertBlock(
        id,
        const Place(kind: PlaceKind.lastChildOf),
        'plan the trip',
      );
      app.openId(id);
      await settle(tester);
      ai.gate = Completer();
      // Past the collapse gutter, in the middle of the bullet.
      final bullet =
          tester.getTopLeft(find.byType(BlockRow)) + const Offset(27, 13);
      if (longPress) {
        await tester.longPressAt(bullet);
      } else {
        await tester.tapAt(bullet, buttons: kSecondaryButton);
      }
      await settle(tester);
      await tap(tester, find.text('Extract tasks…'));
      expect(find.text('Looking for tasks…'), findsOneWidget);
      ai.gate!.complete();
      await settle(tester);
      expect(ai.calls, ['extractTasks']);
      await tap(tester, find.text('Pack'));
      await tap(tester, find.text('Insert'));
      expect(ai.calls.last, 'insertTasks Book flights');
    });
  }

  testWidgets('page suggestions apply one at a time', (tester) async {
    late String id;
    final (_, ai, b) = await pump(
      tester,
      seed: (b) => id = b.createPage('Trip').id,
      route: const AskRoute(),
    );
    final app = AppScope.read(tester.element(find.byType(Shell)));
    app.openId(id);
    await settle(tester);
    await tap(tester, find.byKey(const ValueKey('page-menu')));
    await tap(tester, find.text('Suggest links and tags…'));
    expect(ai.calls, ['suggest']);
    await tap(tester, find.byKey(const ValueKey('ai-add-tag-travel')));
    expect(b.pages[id]!.tags, ['travel']);
    await tap(tester, find.byKey(const ValueKey('ai-add-link-Lisbon')));
    expect(ai.calls.last, 'applyLink Lisbon');
    await tap(tester, find.text('Done'));
  });

  testWidgets('the weekly card proposes a note and waits for acceptance', (
    tester,
  ) async {
    final (app, ai, _) = await pump(
      tester,
      route: const JournalsRoute(),
      prefs: {'ai.weeklyReminder': true},
    );
    expect(find.textContaining('Consolidate the week of'), findsOneWidget);
    expect(ai.calls, isEmpty);
    await tap(tester, find.text('Propose a note'));
    expect(ai.calls, ['consolidate ${app.ai.lastWeek}']);
    await tester.enterText(
      find.byKey(const ValueKey('ai-proposal-title')),
      'Better title',
    );
    await tap(tester, find.text('Create note'));
    expect(ai.calls.last, 'applyProposal Better title');
    expect(app.ai.weekDue, isFalse);
  });

  testWidgets('semantic search is opt-in and falls back to full text', (
    tester,
  ) async {
    late FakeSearch search;
    final (app, ai, _) = await pump(
      tester,
      route: const SearchRoute(query: 'kittens'),
      size: const Size(420, 900),
      seed: (b) {
        b.services.search = search = FakeSearch();
        (b.services.ai! as FakeAi).pending = 0;
      },
      prefs: {'ai.embed.kind': 'openai_compatible'},
    );
    expect(ai.calls, isEmpty, reason: 'nothing is sent until asked');
    await tap(tester, find.byKey(const ValueKey('search-semantic')));
    expect(ai.calls, ['semantic kittens']);
    expect(app.pref('ai.semanticSearch'), isTrue);

    ai.searchError = 'offline';
    final before = search.queries.length;
    await tester.enterText(find.byKey(const ValueKey('search-field')), 'cats');
    await tester.pump(const Duration(seconds: 1));
    await settle(tester);
    expect(find.textContaining('Semantic search failed'), findsOneWidget);
    expect(search.queries.length, before + 1);
  });

  testWidgets('a block links a related page from the index', (tester) async {
    late MemoryBackend backend;
    late String id;
    final (app, ai, _) = await pump(
      tester,
      seed: (b) {
        backend = b;
        id = b.createPage('Trip').id;
      },
      prefs: {'ai.embed.kind': 'openai_compatible'},
    );
    await backend.insertBlock(
      id,
      const Place(kind: PlaceKind.lastChildOf),
      'plan the trip',
    );
    app.openId(id);
    await settle(tester);
    await tester.tapAt(
      tester.getTopLeft(find.byType(BlockRow)) + const Offset(27, 13),
      buttons: kSecondaryButton,
    );
    await settle(tester);
    await tap(tester, find.text('Link related pages…'));
    await tap(tester, find.byKey(const ValueKey('ai-related-Lisbon')));
    expect(ai.calls.last, 'applyLink Lisbon');
  });
}
