import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/importer_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/importer_settings.dart';

import 'support/history_fake.dart';
import 'support/importer_fake.dart';
import 'support/memory_backend.dart';

void main() {
  late FakeImporter fake;
  late AppState app;

  Future<void> pump(WidgetTester tester, {String? folder = '/logseq'}) async {
    tester.view.physicalSize = const Size(400, 800);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final previous = pickImportFolder;
    pickImportFolder = () async => folder;
    addTearDown(() => pickImportFolder = previous);
    final backend = MemoryBackend();
    fake = FakeImporter();
    backend.services.importer = fake;
    app = AppState(backend);
    await tester.pumpWidget(
      MaterialApp(
        theme: buildTheme(Brightness.light),
        home: AppScope(
          state: app,
          child: const Scaffold(body: ImporterSettings()),
        ),
      ),
    );
  }

  const report = ImportEvent(
    phase: '',
    done: 0,
    total: 0,
    cancelled: false,
    report: ImportReportData(
      pages: 3,
      journals: 1,
      blocks: 12,
      boards: 0,
      assets: 2,
      assetBytes: 2048,
      updated: 0,
      unchanged: 0,
      orgFiles: 1,
      skippedLegacy: [],
      unconvertedQueries: ['pages/a.md: {{query [:find ?b]}}'],
      warnings: ['pages/a.md: missing asset x.png'],
    ),
  );

  final desktop = TargetPlatformVariant.only(TargetPlatform.linux);

  test('a history snapshot is taken before importing', () async {
    final history = FakeHistory();
    final backend = MemoryBackend();
    backend.services.history = history;
    final state = AppState(backend);
    addTearDown(state.dispose);
    await state.importer.beforeImport();
    expect(history.calls, contains('snapshot'));
  });

  testWidgets('previews, imports with progress and reports', (tester) async {
    await pump(tester);
    var snapshots = 0;
    app.importer.beforeImport = () async => snapshots++;
    await tester.tap(find.byKey(const ValueKey('import-logseq')));
    await tester.pumpAndSettle();
    expect(find.text('Format: Markdown and org'), findsOneWidget);
    expect(find.textContaining('3 pages, 1 journal'), findsOneWidget);
    expect(fake.runs, isEmpty);

    await tester.tap(find.byKey(const ValueKey('import-skip-existing')));
    await tester.tap(find.byKey(const ValueKey('import-start')));
    await tester.pump();
    expect(fake.runs, [('/logseq', true, false)]);
    expect(snapshots, 1);
    fake.events.add(
      const ImportEvent(phase: 'blocks', done: 1, total: 4, cancelled: false),
    );
    await tester.pump();
    await tester.pump();
    expect(find.text('Writing blocks: 1 of 4'), findsOneWidget);
    // The dialog cannot be dismissed while importing.
    await tester.binding.handlePopRoute();
    await tester.pump();
    expect(find.text('Importing…'), findsOneWidget);

    final generation = app.generation;
    fake.events.add(report);
    fake.events.close();
    await tester.pumpAndSettle();
    expect(find.text('Import finished'), findsOneWidget);
    expect(find.text('Queries not converted (1)'), findsOneWidget);
    expect(app.generation, greaterThan(generation));
    await tester.tap(find.byKey(const ValueKey('import-close')));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
  }, variant: desktop);

  testWidgets('cancels a running import', (tester) async {
    await pump(tester);
    await tester.tap(find.byKey(const ValueKey('import-logseq')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('import-start')));
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('import-cancel')));
    await tester.pump();
    expect(fake.cancelled, isTrue);
    expect(find.text('Cancelling…'), findsOneWidget);
    fake.events.add(
      const ImportEvent(phase: '', done: 0, total: 0, cancelled: true),
    );
    fake.events.close();
    await tester.pumpAndSettle();
    expect(find.text('Nothing was changed.'), findsOneWidget);
  }, variant: desktop);

  testWidgets('a failing snapshot stops the import', (tester) async {
    await pump(tester);
    app.importer.beforeImport = () async => throw Exception('disk full');
    await tester.tap(find.byKey(const ValueKey('import-logseq')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('import-start')));
    await tester.pumpAndSettle();
    expect(find.text('Import failed'), findsOneWidget);
    expect(find.textContaining('disk full'), findsOneWidget);
    expect(fake.runs, isEmpty);
  }, variant: desktop);

  testWidgets('says when the folder is not a graph', (tester) async {
    await pump(tester, folder: '/empty');
    await tester.tap(find.byKey(const ValueKey('import-logseq')));
    await tester.pumpAndSettle();
    expect(find.textContaining('not a Logseq graph'), findsOneWidget);
    expect(find.byType(AlertDialog), findsNothing);
  }, variant: desktop);

  testWidgets('is explained as unavailable on Android', (tester) async {
    await pump(tester);
    expect(find.byKey(const ValueKey('import-unavailable')), findsOneWidget);
    expect(find.byKey(const ValueKey('import-logseq')), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));
}
