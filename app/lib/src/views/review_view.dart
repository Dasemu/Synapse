import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../backend/review_backend.dart';
import '../state/app_state.dart';
import '../state/review_controller.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import 'query_block.dart';
import 'today_review_card.dart';

const _grades = [
  (CardGrade.again, 'Again', LogicalKeyboardKey.digit1),
  (CardGrade.hard, 'Hard', LogicalKeyboardKey.digit2),
  (CardGrade.good, 'Good', LogicalKeyboardKey.digit3),
  (CardGrade.easy, 'Easy', LogicalKeyboardKey.digit4),
];

/// Review: the session of cards due today, then notes worth another look.
///
/// Space or Enter shows the answer; 1 to 4 grade it.
class ReviewView extends StatefulWidget {
  const ReviewView({super.key});

  @override
  State<ReviewView> createState() => _ReviewViewState();
}

class _ReviewViewState extends State<ReviewView> {
  final _focus = FocusNode(debugLabel: 'review');
  GraphChangeWatcher? _watcher;

  /// The card whose answer is showing.
  String? _shown;

  @override
  void initState() {
    super.initState();
    final app = AppScope.read(context);
    _watcher = GraphChangeWatcher(app, app.review.refresh);
    app.review.refresh();
  }

  @override
  void dispose() {
    _watcher?.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _show(ReviewCardDto card) {
    setState(() => _shown = card.blockId);
    _focus.requestFocus();
  }

  void _answer(ReviewCardDto card, CardGrade grade) {
    setState(() => _shown = null);
    _focus.requestFocus();
    AppScope.read(context).review.answer(card, grade);
  }

  KeyEventResult _key(ReviewController review, KeyEvent e) {
    final card = review.due?.firstOrNull;
    if (e is! KeyDownEvent || card == null) return KeyEventResult.ignored;
    final key = e.logicalKey;
    if (_shown != card.blockId) {
      if (key == LogicalKeyboardKey.space || key == LogicalKeyboardKey.enter) {
        _show(card);
        return KeyEventResult.handled;
      }
      return KeyEventResult.ignored;
    }
    for (final (grade, _, digit) in _grades) {
      if (key == digit) {
        _answer(card, grade);
        return KeyEventResult.handled;
      }
    }
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    final review = AppScope.read(context).review;
    if (review.backend == null) return const SizedBox.shrink();
    return Focus(
      focusNode: _focus,
      autofocus: true,
      onKeyEvent: (_, e) => _key(review, e),
      child: ListenableBuilder(
        listenable: review,
        builder: (context, _) => LayoutBuilder(
          builder: (context, box) => ListView(
            padding: EdgeInsets.fromLTRB(
              sidePadding(box.maxWidth),
              28,
              sidePadding(box.maxWidth),
              80,
            ),
            children: [
              Text('Review', style: Theme.of(context).textTheme.headlineSmall),
              const SizedBox(height: 20),
              if (review.error != null)
                Padding(
                  padding: const EdgeInsets.only(bottom: 16),
                  child: Text(
                    'Review failed: ${review.error}',
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
              ..._session(context, review),
              const SizedBox(height: 32),
              Suggestions(review: review),
            ],
          ),
        ),
      ),
    );
  }

  List<Widget> _session(BuildContext context, ReviewController review) {
    final colors = context.colors;
    final muted = TextStyle(fontSize: 13, color: colors.muted);
    final due = review.due;
    if (due == null) {
      return [if (review.error == null) Text('Loading…', style: muted)];
    }
    if (due.isEmpty) {
      return [
        Text(
          'No cards due. Tag a block with #card (the answer goes in its '
          'children) or use {{cloze text}}.',
          style: muted,
        ),
      ];
    }
    final card = due.first;
    final shown = _shown == card.blockId;
    final app = AppScope.read(context);
    return [
      Row(
        children: [
          Expanded(
            child: Text(
              '${due.length == 1 ? '1 card' : '${due.length} cards'} left'
              '${card.isNew ? ' · new' : ''}',
              style: muted,
            ),
          ),
          Flexible(
            child: TextLink(
              card.pageTitle,
              onTap: () => app.navigate(PageTarget(id: card.pageId)),
            ),
          ),
        ],
      ),
      const SizedBox(height: 8),
      Container(
        key: ValueKey('card-${card.blockId}'),
        padding: const EdgeInsets.all(20),
        decoration: BoxDecoration(
          border: Border.all(color: colors.line),
          borderRadius: BorderRadius.circular(10),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            StaticBlock(
              content: shown ? card.revealed ?? card.front : card.front,
            ),
            if (shown && card.back.isNotEmpty) ...[
              Divider(height: 28, color: colors.line),
              for (final line in card.back)
                Padding(
                  padding: EdgeInsets.only(left: line.depth * 24.0),
                  child: StaticBlock(content: line.text),
                ),
            ],
          ],
        ),
      ),
      const SizedBox(height: 12),
      Wrap(
        alignment: WrapAlignment.center,
        spacing: 8,
        runSpacing: 8,
        children: [
          if (!shown)
            FilledButton(
              onPressed: () => _show(card),
              child: const Text('Show answer'),
            )
          else
            for (final (grade, label, _) in _grades)
              OutlinedButton(
                onPressed: () => _answer(card, grade),
                child: Text(label),
              ),
        ],
      ),
      const SizedBox(height: 8),
      Text(
        shown
            ? 'Keys: 1 again · 2 hard · 3 good · 4 easy'
            : 'Key: space shows the answer',
        textAlign: TextAlign.center,
        style: TextStyle(fontSize: 12, color: colors.faint),
      ),
    ];
  }
}
