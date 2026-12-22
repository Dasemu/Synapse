import 'dart:async';

import 'package:flutter/material.dart';

import '../backend/search_backend.dart';
import '../state/ai_controller.dart';
import '../state/app_state.dart';
import '../state/search_controller.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import '../widgets/dates.dart';
import '../widgets/pickers.dart' show errorText;
import '../widgets/snippet.dart';
import '../widgets/type_icon.dart';

/// Full-text search over pages and blocks, results as you type.
class SearchView extends StatefulWidget {
  const SearchView({super.key, this.query = ''});
  final String query;

  /// Pause in typing before searching.
  static const debounce = Duration(milliseconds: 200);

  @override
  State<SearchView> createState() => _SearchViewState();
}

class _SearchViewState extends State<SearchView> {
  late final _text = TextEditingController(text: widget.query);
  late final NoteSearchController _search;
  Timer? _timer;
  NoteSearchResults? _results;
  Object? _error;
  int _seq = 0;

  late final AiController _ai;
  bool _canSemantic = false;
  int? _op;

  /// Why the last results are full-text only although semantic search is on.
  String? _notice;

  bool get _semantic => _canSemantic && _ai.semanticSearch;

  @override
  void initState() {
    super.initState();
    _search = AppScope.read(context).search;
    _search.addListener(_indexChanged);
    _ai = AppScope.read(context).ai;
    _run();
    _checkSemantic();
  }

  Future<void> _checkSemantic() async {
    final can = await _ai.semanticAvailable();
    if (!mounted || !can) return;
    setState(() => _canSemantic = true);
    if (_ai.semanticSearch) _run();
  }

  void _cancelSemantic() {
    final op = _op;
    if (op != null) _ai.backend?.cancel(op);
    _op = null;
  }

  @override
  void dispose() {
    _search.removeListener(_indexChanged);
    _timer?.cancel();
    _cancelSemantic();
    _text.dispose();
    super.dispose();
  }

  /// Fills in the results once the index has caught up.
  void _indexChanged() {
    if ((_results?.indexing ?? false) && (_search.status?.ready ?? false)) {
      _run();
    }
  }

  void _typed(String _) {
    _timer?.cancel();
    // Whatever is still on its way answers an older query.
    _seq++;
    _cancelSemantic();
    // Longer with semantic results: each search is a request to the provider.
    _timer = Timer(SearchView.debounce * (_semantic ? 4 : 1), _run);
  }

  Future<void> _run() async {
    final seq = ++_seq;
    _cancelSemantic();
    final backend = _search.backend;
    final query = _text.text.trim();
    if (backend == null || query.isEmpty) {
      setState(() {
        _results = null;
        _error = null;
        _notice = null;
      });
      return;
    }
    final app = AppScope.read(context);
    try {
      await app.queue.idle;
      NoteSearchResults? found;
      String? notice;
      if (_semantic) {
        final op = _op = _ai.newOp();
        try {
          found = await _ai.call(
            (ai) => ai.semanticSearch(op, query, _search.options),
          );
        } catch (e) {
          notice = 'Semantic search failed: ${errorText(e)}';
        }
        if (!mounted || seq != _seq) return;
      }
      final r =
          found ?? await backend.search(query, _search.options, limit: 100);
      if (!mounted || seq != _seq) return;
      setState(() {
        _results = r;
        _error = null;
        _notice = notice;
      });
      // Nothing else may be driving the index (it failed earlier, or was just emptied).
      if (r.indexing) _search.pump().ignore();
    } catch (e) {
      if (!mounted || seq != _seq) return;
      setState(() {
        _results = null;
        _error = e;
      });
    }
  }

  void _filter({
    SearchScope? scope,
    SearchJournals? journals,
    (String?, String?)? dates,
  }) {
    final o = _search.options;
    setState(() {
      _search.options = NoteSearchOptions(
        scope: scope ?? o.scope,
        journals: journals ?? o.journals,
        from: dates == null ? o.from : dates.$1,
        to: dates == null ? o.to : dates.$2,
      );
    });
    _run();
  }

  Future<void> _pickDates() async {
    final now = DateTime.now();
    final r = await showDateRangePicker(
      context: context,
      firstDate: DateTime(1990),
      lastDate: DateTime(now.year + 1),
    );
    if (r == null || !mounted) return;
    _filter(dates: (formatDay(r.start), formatDay(r.end)));
  }

  void _open(NoteHit hit) {
    final app = AppScope.read(context);
    final query = _text.text.trim();
    // Going back returns to these results.
    if (query != widget.query && !newTabModifierHeld) {
      app.replaceRoute(SearchRoute(query: query));
    }
    app.navigate(PageTarget(id: hit.pageId));
  }

  @override
  Widget build(BuildContext context) {
    if (_search.backend == null) {
      return Center(
        child: Text(
          'Search is not available.',
          style: TextStyle(color: context.colors.muted),
        ),
      );
    }
    final colors = context.colors;
    final results = _results;
    return LayoutBuilder(
      builder: (context, box) {
        final pad = sidePadding(box.maxWidth);
        return CustomScrollView(
          slivers: [
            SliverPadding(
              padding: EdgeInsets.fromLTRB(pad, 36, pad, 12),
              sliver: SliverToBoxAdapter(child: _header(context)),
            ),
            if (_notice != null) _message('$_notice', pad),
            if (_error != null)
              _message('Search failed: $_error', pad)
            else if (results == null)
              _message('Type to search your notes.', pad)
            else if (results.hits.isEmpty)
              _message('Nothing found.', pad)
            else
              SliverPadding(
                padding: EdgeInsets.symmetric(horizontal: pad),
                sliver: SliverList.builder(
                  itemCount: results.hits.length,
                  itemBuilder: (context, i) => _Result(
                    hit: results.hits[i],
                    onTap: () => _open(results.hits[i]),
                  ),
                ),
              ),
            if (results?.indexing ?? false)
              SliverPadding(
                padding: EdgeInsets.symmetric(horizontal: pad, vertical: 8),
                sliver: SliverToBoxAdapter(
                  child: Text(
                    'Still indexing: results may be incomplete.',
                    style: TextStyle(fontSize: 12, color: colors.faint),
                  ),
                ),
              ),
            const SliverToBoxAdapter(child: SizedBox(height: 80)),
          ],
        );
      },
    );
  }

  Widget _message(String text, double pad) => SliverPadding(
    padding: EdgeInsets.symmetric(horizontal: pad, vertical: 16),
    sliver: SliverToBoxAdapter(
      child: Text(text, style: TextStyle(color: context.colors.muted)),
    ),
  );

  Widget _header(BuildContext context) {
    final colors = context.colors;
    final o = _search.options;
    Widget segments<T extends Object>(
      Map<T, String> items,
      T value,
      ValueChanged<T> onChanged,
    ) => SegmentedButton<T>(
      showSelectedIcon: false,
      style: const ButtonStyle(visualDensity: VisualDensity.compact),
      segments: [
        for (final e in items.entries)
          ButtonSegment(value: e.key, label: Text(e.value)),
      ],
      selected: {value},
      onSelectionChanged: (s) => onChanged(s.first),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        TextField(
          key: const ValueKey('search-field'),
          controller: _text,
          autofocus: true,
          style: TextStyle(fontSize: 18, color: colors.ink),
          decoration: const InputDecoration(
            hintText: 'Search notes',
            prefixIcon: Icon(Icons.search_rounded, size: 20),
          ),
          onChanged: _typed,
          onSubmitted: (_) {
            _timer?.cancel();
            _run();
          },
        ),
        const SizedBox(height: 12),
        Wrap(
          spacing: 10,
          runSpacing: 8,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            segments(
              const {
                SearchScope.all: 'All',
                SearchScope.pages: 'Pages',
                SearchScope.blocks: 'Blocks',
              },
              o.scope,
              (v) => _filter(scope: v),
            ),
            segments(
              const {
                SearchJournals.any: 'Everything',
                SearchJournals.only: 'Journals',
                SearchJournals.exclude: 'No journals',
              },
              o.journals,
              (v) => _filter(journals: v),
            ),
            if (_canSemantic)
              Tooltip(
                message: 'Sends your query to the embeddings provider',
                child: FilterChip(
                  key: const ValueKey('search-semantic'),
                  label: const Text('Semantic'),
                  selected: _ai.semanticSearch,
                  onSelected: (on) {
                    setState(() => _ai.semanticSearch = on);
                    _run();
                  },
                ),
              ),
            TextButton.icon(
              icon: const Icon(Icons.date_range_outlined, size: 16),
              label: Text(
                o.from == null
                    ? 'Any date'
                    : '${longDate(o.from!)} – ${longDate(o.to!)}',
              ),
              onPressed: _pickDates,
            ),
            if (o.from != null)
              IconButton(
                tooltip: 'Clear dates',
                iconSize: 15,
                visualDensity: VisualDensity.compact,
                icon: const Icon(Icons.close_rounded),
                onPressed: () => _filter(dates: (null, null)),
              ),
          ],
        ),
      ],
    );
  }
}

class _Result extends StatelessWidget {
  const _Result({required this.hit, required this.onTap});
  final NoteHit hit;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final title = TextStyle(
      fontSize: 13,
      fontWeight: FontWeight.w600,
      color: colors.ink,
    );
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 10),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Icon(
              hit.isPage ? Icons.description_outlined : Icons.notes_rounded,
              size: 16,
              color: colors.muted,
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      TypeIcon(hit.pageType),
                      Expanded(
                        child: hit.isPage
                            ? SnippetText(hit.snippet, style: title)
                            : Text(
                                hit.isJournal
                                    ? longDate(hit.pageTitle)
                                    : hit.pageTitle,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: title,
                              ),
                      ),
                    ],
                  ),
                  if (!hit.isPage) ...[
                    const SizedBox(height: 2),
                    SnippetText(hit.snippet, maxLines: 3),
                  ],
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
