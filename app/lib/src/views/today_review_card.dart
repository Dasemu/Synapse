import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../state/review_controller.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import '../widgets/dates.dart';
import 'query_block.dart';

const _collapsedPref = 'review.cardCollapsed';

/// Collapsible summary on today's journal: cards due and suggestions. Takes no room when
/// there is nothing to show.
class TodayReviewCard extends StatefulWidget {
  const TodayReviewCard({super.key});

  @override
  State<TodayReviewCard> createState() => _TodayReviewCardState();
}

class _TodayReviewCardState extends State<TodayReviewCard> {
  GraphChangeWatcher? _watcher;

  @override
  void initState() {
    super.initState();
    final app = AppScope.read(context);
    if (app.review.backend == null) return;
    _watcher = GraphChangeWatcher(app, app.review.refresh);
    app.review.refresh();
  }

  @override
  void dispose() {
    _watcher?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    final review = app.review;
    if (review.backend == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: Listenable.merge([review, app]),
      builder: (context, _) {
        final colors = context.colors;
        final due = review.due?.length ?? 0;
        final s = review.suggestions;
        final ideas = s == null ? 0 : s.onThisDay.length + s.forgotten.length;
        if (due == 0 && ideas == 0) return const SizedBox.shrink();
        final collapsed = app.pref(_collapsedPref) == true;
        final title = [
          if (due > 0) due == 1 ? '1 card due' : '$due cards due',
          if (ideas > 0) ideas == 1 ? '1 suggestion' : '$ideas suggestions',
        ].join(' · ');
        return Container(
          margin: const EdgeInsets.only(bottom: 14),
          padding: const EdgeInsets.fromLTRB(12, 8, 12, 8),
          decoration: BoxDecoration(
            border: Border.all(color: colors.line),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: TextLink(
                        title,
                        icon: collapsed
                            ? Icons.chevron_right_rounded
                            : Icons.expand_more_rounded,
                        onTap: () => app.setPref(
                          _collapsedPref,
                          collapsed ? null : true,
                        ),
                      ),
                    ),
                  ),
                  if (due > 0)
                    TextLink(
                      'Review',
                      onTap: () => app.navigate(const ReviewRoute()),
                    ),
                ],
              ),
              if (!collapsed && ideas > 0) ...[
                const SizedBox(height: 8),
                Suggestions(review: review),
              ],
            ],
          ),
        );
      },
    );
  }
}

String _ago(int months) {
  String n(int v, String unit) => '$v $unit${v == 1 ? '' : 's'} ago';
  return months % 12 == 0 ? n(months ~/ 12, 'year') : n(months, 'month');
}

/// "On this day" journals and forgotten notes, each of which can be dismissed. Rebuilt by
/// its parent, which listens to [review].
class Suggestions extends StatelessWidget {
  const Suggestions({super.key, required this.review});
  final ReviewController review;

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    final s = review.suggestions;
    if (s == null) return const SizedBox.shrink();
    Widget row(String pageId, String title, String detail) => Row(
      key: ValueKey('suggestion-$pageId'),
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              TextLink(
                title,
                style: TextStyle(fontSize: 14, color: context.colors.ink),
                onTap: () => app.navigate(PageTarget(id: pageId)),
              ),
              Text(
                detail,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 12, color: context.colors.faint),
              ),
            ],
          ),
        ),
        IconButton(
          tooltip: 'Dismiss',
          iconSize: 16,
          color: context.colors.faint,
          onPressed: () => review.dismiss(pageId),
          icon: const Icon(Icons.close_rounded),
        ),
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (s.onThisDay.isNotEmpty) ...[
          const SectionLabel('On this day'),
          for (final d in s.onThisDay)
            row(
              d.pageId,
              '${longDate(d.date)} · ${_ago(d.monthsAgo)}',
              d.snippet.split('\n').first,
            ),
          const SizedBox(height: 8),
        ],
        if (s.forgotten.isNotEmpty) ...[
          const SectionLabel('Forgotten but connected'),
          for (final f in s.forgotten)
            row(
              f.pageId,
              f.title,
              '${f.days} days untouched · linked from ${f.links} '
              '${f.links == 1 ? 'page' : 'pages'}',
            ),
        ],
      ],
    );
  }
}
