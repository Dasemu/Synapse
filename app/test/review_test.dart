import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/review_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/theme/theme.dart';
import 'package:synapse/src/views/journals_view.dart';
import 'package:synapse/src/views/query_block.dart';
import 'package:synapse/src/views/review_view.dart';
import 'package:synapse/src/widgets/common.dart';

import 'support/memory_backend.dart';
import 'support/review_fake.dart';

ReviewCardDto _card(String id, String front, {String answer = 'Paris'}) =>
    ReviewCardDto(
      blockId: id,
      pageId: 'p',
      pageTitle: 'Deck',
      front: front,
      back: [CardLineDto(depth: 0, text: answer)],
      isNew: true,
    );

const _ideas = SuggestionsDto(
  onThisDay: [
    MemoryDto(
      pageId: 'j',
      date: '2025-10-21',
      monthsAgo: 12,
      snippet: 'went hiking',
    ),
  ],
  forgotten: [ForgottenDto(pageId: 'f', title: 'Old idea', days: 40, links: 3)],
);

void main() {
  late MemoryBackend backend;
  late FakeReviewBackend review;
  late AppState app;

  setUp(() {
    backend = MemoryBackend();
    review = FakeReviewBackend();
    backend.services.review = review;
    app = AppState(backend);
  });

  Future<void> pump(WidgetTester tester, Widget child, {double width = 800}) {
    tester.view.physicalSize = Size(width, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    return tester.pumpWidget(
      AppScope(
        state: app,
        child: MaterialApp(
          theme: buildTheme(Brightness.light),
          home: Scaffold(body: child),
        ),
      ),
    );
  }

  testWidgets('reviews cards with the keyboard; again comes back', (
    tester,
  ) async {
    review.cards = [_card('a', 'First?'), _card('b', 'Second?')];
    await pump(tester, const ReviewView(), width: 380);
    await tester.pumpAndSettle();
    expect(find.text('2 cards left · new'), findsOneWidget);
    expect(find.textContaining('Paris', findRichText: true), findsNothing);

    // Grading keys do nothing before the answer shows.
    await tester.sendKeyEvent(LogicalKeyboardKey.digit3);
    expect(review.answers, isEmpty);
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.pump();
    expect(find.textContaining('Paris', findRichText: true), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.digit1);
    await tester.pumpAndSettle();
    expect(review.answers, [('a', CardGrade.again)]);
    expect(find.textContaining('Second?', findRichText: true), findsOneWidget);

    await tester.tap(find.text('Show answer'));
    await tester.pump();
    await tester.tap(find.text('Good'));
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(review.answers.last, ('b', CardGrade.good));
    expect(find.text('1 card left · new'), findsOneWidget);
    expect(find.textContaining('First?', findRichText: true), findsOneWidget);
  });

  testWidgets('dismisses suggestions', (tester) async {
    review.found = _ideas;
    await pump(tester, const ReviewView(), width: 380);
    await tester.pumpAndSettle();
    expect(find.textContaining('No cards due'), findsOneWidget);
    expect(find.text('Old idea'), findsOneWidget);
    expect(find.textContaining('1 year ago'), findsOneWidget);
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('suggestion-f')),
        matching: find.byIcon(Icons.close_rounded),
      ),
    );
    await tester.pumpAndSettle();
    expect(review.dismissed, ['f']);
    expect(find.text('Old idea'), findsNothing);
  });

  testWidgets("today's journal shows a collapsible card only when needed", (
    tester,
  ) async {
    await pump(tester, const JournalsView());
    await tester.pumpAndSettle();
    expect(find.text('Review'), findsNothing);
    expect(find.textContaining('due'), findsNothing);

    review.cards = [_card('a', 'First?')];
    review.found = _ideas;
    await app.review.refresh();
    await tester.pumpAndSettle();
    expect(find.text('1 card due · 2 suggestions'), findsOneWidget);
    expect(find.text('Old idea'), findsOneWidget);
    await tester.tap(find.text('1 card due · 2 suggestions'));
    await tester.pumpAndSettle();
    expect(find.text('Old idea'), findsNothing);
    await tester.tap(find.text('Review'));
    expect(app.route, isA<ReviewRoute>());
  });

  testWidgets('a query block renders grouped results and follows writes', (
    tester,
  ) async {
    const source = '(task TODO)';
    review.results[source] = const QueryResultDto(
      hits: [
        QueryHitDto(
          blockId: '1',
          pageId: 'p',
          pageTitle: 'Project',
          content: 'TODO one',
        ),
        QueryHitDto(
          blockId: '2',
          pageId: 'p',
          pageTitle: 'Project',
          content: 'TODO two',
        ),
      ],
      truncated: false,
    );
    await pump(
      tester,
      const StaticBlock(content: '{{query (task TODO)}}'),
      width: 380,
    );
    await tester.pumpAndSettle();
    expect(find.byType(QueryBlock), findsOneWidget);
    expect(find.text('Project'), findsOneWidget);
    expect(find.byKey(const ValueKey('query-hit-2')), findsOneWidget);

    review.results[source] = const QueryResultDto(
      hits: [],
      truncated: false,
      error: 'missing )',
    );
    await app.queue.run(() async {});
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(review.queries.length, 2);
    expect(find.text('Query error: missing )'), findsOneWidget);
  });

  testWidgets('without the service a query stays as text', (tester) async {
    backend.services.review = null;
    await pump(tester, const StaticBlock(content: '{{query #x}}'));
    await tester.pumpAndSettle();
    expect(find.byType(QueryBlock), findsNothing);
  });
}
