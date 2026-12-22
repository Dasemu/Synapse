import 'dart:async';

import 'package:flutter/material.dart';

import '../backend/review_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import '../widgets/dates.dart';

/// Rendering of the built-in `{{query ...}}` and `{{cloze ...}}` macros; null for any other
/// name (or without the review service), so the caller can try the module macros.
Widget? reviewMacro(AppState app, String name, String args) {
  if (app.review.backend == null) return null;
  return switch (name) {
    'query' => QueryBlock(source: args),
    'cloze' when args.isNotEmpty => _Cloze(args),
    _ => null,
  };
}

class _Cloze extends StatelessWidget {
  const _Cloze(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => DecoratedBox(
    decoration: BoxDecoration(
      color: context.colors.accentSoft,
      borderRadius: BorderRadius.circular(4),
    ),
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4),
      child: Text(text, style: TextStyle(color: context.colors.ink)),
    ),
  );
}

/// Calls [onChange] shortly after the graph changes (a write finished, or views were asked
/// to reload), until [dispose].
class GraphChangeWatcher {
  GraphChangeWatcher(this.app, this.onChange) {
    _generation = app.generation;
    app.queue.revision.addListener(_schedule);
    app.addListener(_appChanged);
  }

  final AppState app;
  final VoidCallback onChange;
  late int _generation;
  Timer? _timer;

  void _appChanged() {
    if (app.generation == _generation) return;
    _generation = app.generation;
    _schedule();
  }

  void _schedule() {
    _timer?.cancel();
    _timer = Timer(const Duration(milliseconds: 400), onChange);
  }

  void dispose() {
    _timer?.cancel();
    app.queue.revision.removeListener(_schedule);
    app.removeListener(_appChanged);
  }
}

/// Live results of a query written in a block, grouped by page.
class QueryBlock extends StatefulWidget {
  const QueryBlock({super.key, required this.source});
  final String source;

  @override
  State<QueryBlock> createState() => _QueryBlockState();
}

class _QueryBlockState extends State<QueryBlock> {
  GraphChangeWatcher? _watcher;
  QueryResultDto? _result;
  Object? _error;
  int _seq = 0;

  @override
  void initState() {
    super.initState();
    _watcher = GraphChangeWatcher(AppScope.read(context), _run);
    _run();
  }

  @override
  void didUpdateWidget(QueryBlock old) {
    super.didUpdateWidget(old);
    if (old.source != widget.source) _run();
  }

  @override
  void dispose() {
    _watcher?.dispose();
    super.dispose();
  }

  Future<void> _run() async {
    final app = AppScope.read(context);
    final backend = app.review.backend;
    if (backend == null) return;
    final seq = ++_seq;
    try {
      final r = await app.queue.run(
        () => backend.runQuery(widget.source),
        report: false,
      );
      if (!mounted || seq != _seq) return;
      setState(() {
        _result = r;
        _error = null;
      });
    } catch (e) {
      if (mounted && seq == _seq) setState(() => _error = e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    final colors = context.colors;
    final r = _result;
    final error = _error?.toString() ?? r?.error;
    final small = TextStyle(fontSize: 12, height: 1.4, color: colors.faint);
    // Results are grouped by page, pages in the order of their first result.
    final pages = <String, List<QueryHitDto>>{};
    for (final h in r?.hits ?? const <QueryHitDto>[]) {
      pages.putIfAbsent(h.pageId, () => []).add(h);
    }
    return Container(
      width: double.infinity,
      margin: const EdgeInsets.symmetric(vertical: 4),
      padding: const EdgeInsets.fromLTRB(12, 8, 12, 8),
      decoration: BoxDecoration(
        border: Border.all(color: colors.line),
        borderRadius: BorderRadius.circular(8),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'Query  ${widget.source}',
            style: small,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
          if (error != null)
            Text(
              'Query error: $error',
              style: TextStyle(
                fontSize: 13,
                color: Theme.of(context).colorScheme.error,
              ),
            )
          else if (r == null)
            Text('Searching…', style: small)
          else if (r.hits.isEmpty)
            Text('No results', style: small),
          for (final hits in pages.values) ...[
            const SizedBox(height: 6),
            TextLink(
              hits.first.journalDate != null
                  ? longDate(hits.first.journalDate!)
                  : hits.first.pageTitle,
              style: TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w600,
                color: colors.muted,
              ),
              onTap: () => app.navigate(PageTarget(id: hits.first.pageId)),
            ),
            for (final h in hits)
              Row(
                key: ValueKey('query-hit-${h.blockId}'),
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Dot(),
                  Expanded(
                    child: StaticBlock(
                      content: h.content,
                      onTap: () => app.navigate(PageTarget(id: h.pageId)),
                    ),
                  ),
                ],
              ),
          ],
          if (r != null && r.truncated)
            Text('More results: raise (limit n)', style: small),
        ],
      ),
    );
  }
}
