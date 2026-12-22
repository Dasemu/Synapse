import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/search_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/quick_switcher.dart';
import 'package:synapse/src/views/search_settings.dart';
import 'package:synapse/src/views/search_view.dart';
import 'package:synapse/src/views/shell.dart';
import 'package:synapse/src/widgets/unlinked_references.dart';

import 'support/memory_backend.dart';
import 'support/search_fake.dart';

late FakeSearch fake;

AppState appWithSearch([MemoryBackend? backend]) {
  final b = backend ?? MemoryBackend();
  b.services.search = fake = FakeSearch();
  return AppState(b);
}

Future<void> pump(WidgetTester tester, AppState app, Widget child) =>
    tester.pumpWidget(
      AppScope(
        state: app,
        child: MaterialApp(
          theme: buildTheme(Brightness.light),
          home: Scaffold(body: child),
        ),
      ),
    );

Future<void> type(WidgetTester tester, String text) async {
  await tester.enterText(find.byKey(const ValueKey('search-field')), text);
  await tester.pump(SearchView.debounce);
  await tester.pumpAndSettle();
}

const mention = LinkHint(
  blockId: 'b1',
  pageId: 'p9',
  pageTitle: 'Notes',
  isJournal: false,
  targetId: 'p1',
  targetTitle: 'Rust',
  matched: 'rust',
  start: 9,
  end: 13,
  snippet: [SnippetPart(text: 'learning rust', hit: false)],
);

void main() {
  testWidgets('the shell lets the field of a view take the focus', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1400, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final app = appWithSearch();
    await tester.pumpWidget(
      AppScope(
        state: app,
        child: MaterialApp(
          theme: buildTheme(Brightness.light),
          home: const Shell(),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(app.route, isA<SearchRoute>());
    final field = find.descendant(
      of: find.byKey(const ValueKey('search-field')),
      matching: find.byType(EditableText),
    );
    expect(tester.widget<EditableText>(field).focusNode.hasFocus, isTrue);
  });

  testWidgets('searches after a pause, once, and opens a result', (
    tester,
  ) async {
    final app = appWithSearch();
    fake.results['guitar'] = [
      noteHit('p1', 'Music', [('my ', false), ('guitar', true)]),
    ];
    await pump(tester, app, const SearchView());
    final field = find.byKey(const ValueKey('search-field'));
    await tester.enterText(field, 'gui');
    await tester.pump(const Duration(milliseconds: 50));
    await type(tester, 'guitar');
    expect([for (final q in fake.queries) q.$1], ['guitar']);
    expect(find.textContaining('my guitar'), findsOneWidget);
    await tester.tap(find.text('Music'));
    await tester.pumpAndSettle();
    expect((app.route as PageTarget).id, 'p1');
  });

  testWidgets('a late answer to an older query is dropped', (tester) async {
    final app = appWithSearch();
    fake.results['old'] = [noteHit('p1', 'Old page', [])];
    fake.results['new'] = [noteHit('p2', 'New page', [])];
    fake.hold('old');
    await pump(tester, app, const SearchView());
    await type(tester, 'old');
    await type(tester, 'new');
    fake.release('old');
    await tester.pumpAndSettle();
    expect(find.text('New page'), findsOneWidget);
    expect(find.text('Old page'), findsNothing);
  });

  testWidgets('filters are sent with the query and errors are shown', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 800);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final app = appWithSearch();
    await pump(tester, app, const SearchView(query: 'x'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Blocks'));
    await tester.tap(find.text('No journals'));
    await tester.pumpAndSettle();
    final options = fake.queries.last.$2;
    expect(options.scope, SearchScope.blocks);
    expect(options.journals, SearchJournals.exclude);
    expect(find.text('Nothing found.'), findsOneWidget);

    fake.failure = 'disk full';
    await type(tester, 'y');
    expect(find.textContaining('disk full'), findsOneWidget);
  });

  testWidgets('Ctrl+Shift+F opens the search view', (tester) async {
    final app = appWithSearch();
    await pump(tester, app, const Shell());
    await tester.pumpAndSettle();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(app.route, isA<SearchRoute>());
    expect(find.byKey(const ValueKey('search-field')), findsOneWidget);
  });

  testWidgets('the quick switcher uses the index and offers the full search', (
    tester,
  ) async {
    final app = appWithSearch();
    fake.quick = QuickResults(
      titles: const [],
      blocks: [
        noteHit('p1', 'Recipes', [('cebolla', true)]),
      ],
    );
    await pump(tester, app, const QuickSwitcher());
    await tester.enterText(find.byType(TextField), 'ceb');
    await tester.pumpAndSettle();
    expect(find.text('Recipes'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('search-all')));
    await tester.pumpAndSettle();
    expect((app.route as SearchRoute).query, 'ceb');
  });

  testWidgets('the quick switcher scans when the index fails', (tester) async {
    final b = MemoryBackend();
    final page = b.createPage('Recipes');
    b.seed(page.id, [(0, 'Tortilla con cebolla')]);
    final app = appWithSearch(b);
    fake.failure = 'broken';
    await pump(tester, app, const QuickSwitcher());
    await tester.enterText(find.byType(TextField), 'cebolla');
    await tester.pumpAndSettle();
    expect(find.text('Recipes'), findsOneWidget);
  });

  testWidgets('unlinked references load on demand and link in one tap', (
    tester,
  ) async {
    final app = appWithSearch();
    fake.mentions = [mention];
    var refreshed = 0;
    await pump(
      tester,
      app,
      UnlinkedReferences(pageId: 'p1', onLinked: () => refreshed++),
    );
    expect(fake.mentionLoads, 0);
    await tester.tap(find.byKey(const ValueKey('unlinked-toggle')));
    await tester.pumpAndSettle();
    expect(find.text('Notes'), findsOneWidget);
    await tester.tap(find.text('Link'));
    await tester.pumpAndSettle();
    expect(fake.linked, [mention]);
    expect(refreshed, 1);
    expect(find.text('No unlinked mentions.'), findsOneWidget);
  });

  testWidgets('a stale mention is reported and nothing is refreshed', (
    tester,
  ) async {
    final app = appWithSearch();
    fake
      ..mentions = [mention]
      ..stale = true;
    var refreshed = 0;
    await pump(
      tester,
      app,
      UnlinkedReferences(pageId: 'p1', onLinked: () => refreshed++),
    );
    await tester.tap(find.byKey(const ValueKey('unlinked-toggle')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Link'));
    await tester.pumpAndSettle();
    expect(find.textContaining('nothing was linked'), findsOneWidget);
    expect(refreshed, 0);
    expect(fake.mentionLoads, 2);
  });

  testWidgets('settings show the index, change stemming and rebuild', (
    tester,
  ) async {
    final app = appWithSearch();
    await pump(tester, app, const SearchSettings());
    await tester.pumpAndSettle();
    expect(find.textContaining('3 pages and blocks'), findsOneWidget);
    await tester.tap(find.text('Spanish'));
    await tester.pumpAndSettle();
    expect(fake.indexStatus.stemming, SearchStemming.spanish);
    await tester.tap(find.byKey(const ValueKey('search-rebuild')));
    await tester.pumpAndSettle();
    expect(fake.rebuilds, 1);
  });
}
