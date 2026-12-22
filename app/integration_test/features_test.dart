// Runs the real app (Rust core over FFI) on a new graph and exercises undo, history, search,
// queries, flashcards and the Logseq importer.
// flutter test integration_test/features_test.dart -d linux [--dart-define=SHOTS=/dir]
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:synapse/src/app.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/backend/review_backend.dart';
import 'package:synapse/src/backend/search_backend.dart';
import 'package:synapse/src/rust/frb_generated.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/views/shell.dart';

const shots = String.fromEnvironment('SHOTS');

Future<void> wait(WidgetTester tester, Duration d) async {
  final end = DateTime.now().add(d);
  while (DateTime.now().isBefore(end)) {
    await tester.pump(const Duration(milliseconds: 16));
  }
}

Future<void> shot(WidgetTester tester, String name) async {
  expect(tester.takeException(), isNull);
  if (shots.isEmpty) return;
  final boundary = tester.renderObject<RenderRepaintBoundary>(
    find
        .ancestor(
          of: find.byType(Shell),
          matching: find.byType(RepaintBoundary),
        )
        .first,
  );
  final image = await boundary.toImage();
  final png = await image.toByteData(format: ui.ImageByteFormat.png);
  File('$shots/$name.png').writeAsBytesSync(png!.buffer.asUint8List());
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('features over the real core', (tester) async {
    final tmp = Directory.systemTemp.createTempSync('synapse-features');
    addTearDown(() => tmp.deleteSync(recursive: true));
    await RustLib.init();
    final backend = await FfiGraphBackend.open('${tmp.path}/graph');
    final services = backend.services;
    await tester.pumpWidget(SynapseApp(backend: backend));
    const second = Duration(seconds: 1);
    await wait(tester, second);
    final app = AppScope.read(tester.element(find.byType(Shell)));
    Future<List<String>> texts(String title) async => [
      for (final b in (await backend.pageByTitle(title))!.blocks) b.content,
    ];

    // Undo: one queue task is one step.
    const end = Place(kind: PlaceKind.lastChildOf);
    final page = (await backend.openPage('Garden')).page;
    await app.queue.run(() async {
      await backend.insertBlock(page.id, end, 'TODO water the tomatoes');
      await backend.insertBlock(page.id, end, 'What is it? #card');
    });
    await app.undo.undo();
    expect(await texts('Garden'), isEmpty);
    await app.undo.redo();
    expect(await texts('Garden'), hasLength(2));

    // Flashcards: an answer is not an undo step.
    final card = (await backend.pageByTitle('Garden'))!.blocks.last;
    await app.queue.run(
      () => backend.insertBlock(
        page.id,
        Place(kind: PlaceKind.lastChildOf, anchor: card.id),
        'A fruit',
      ),
    );
    final review = services.review!;
    expect(await review.dueCards(), hasLength(1));
    await app.queue.run(() => review.answerCard(card.id, CardGrade.good));
    expect(await review.dueCards(), isEmpty);
    await app.undo.undo();
    expect(await texts('Garden'), hasLength(2), reason: 'undid the edit');
    await app.undo.redo();

    // History: snapshot, edit, restore; undo skips the restore.
    final history = services.history!;
    final before = (await history.snapshot())!;
    await app.queue.run(
      () => backend.insertBlock(page.id, end, 'TODO buy seeds'),
    );
    await history.snapshot();
    expect(await history.pageHistory('Garden'), hasLength(2));
    await app.history.restorePage('Garden', before.id);
    expect(await texts('Garden'), isNot(contains('TODO buy seeds')));

    // Query: over the FFI and rendered in a page.
    const query = '{{query (task TODO)}}';
    await app.queue.run(
      () async => backend.insertBlock(
        (await backend.openPage('Tasks')).page.id,
        end,
        query,
      ),
    );
    final found = await review.runQuery('(task TODO)');
    expect(found.error, isNull);
    expect(found.hits, hasLength(1));
    app.openTitle('Tasks');
    await wait(tester, second * 2);
    expect(find.textContaining('water the tomatoes'), findsWidgets);
    await shot(tester, 'it-query');

    // Import: preview, run, and not undoable.
    final logseq = Directory('${tmp.path}/logseq');
    Directory('${logseq.path}/pages').createSync(recursive: true);
    Directory('${logseq.path}/journals').createSync();
    File('${logseq.path}/pages/Compost.md')
        .writeAsStringSync('- turn the heap [[Garden]]\n  - weekly\n');
    File('${logseq.path}/journals/2024_01_02.md')
        .writeAsStringSync('- started the [[Compost]]\n');
    expect((await services.importer!.preview(logseq.path)).journals, 1);
    final result = await app.importer.run(
      logseq.path,
      skipExisting: true,
      keepLegacy: false,
    );
    expect(result.error, isNull);
    expect(result.report!.pages, 1);
    await app.undo.undo();
    expect(await texts('Compost'), hasLength(2));
    app.openTitle('Compost');
    await wait(tester, second * 2);
    expect(find.textContaining('turn the heap'), findsWidgets);
    await shot(tester, 'it-imported');

    // Search: the background index catches up and finds the imported note.
    final search = services.search!;
    while (!(await search.syncStep()).ready) {}
    final hits = await search.search(
      'compost',
      const NoteSearchOptions(
        scope: SearchScope.all,
        journals: SearchJournals.any,
      ),
    );
    expect(hits.hits.map((h) => h.pageTitle), contains('Compost'));
    app.go(const SearchRoute());
    await wait(tester, second);
    await shot(tester, 'it-search');
  });
}
