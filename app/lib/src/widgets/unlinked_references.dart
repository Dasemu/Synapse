import 'package:flutter/material.dart';

import '../backend/search_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import 'common.dart';
import 'dates.dart';
import 'snippet.dart';

/// Mentions of a page that are not links yet: collapsed, and searched only when opened.
class UnlinkedReferences extends StatefulWidget {
  const UnlinkedReferences({
    super.key,
    required this.pageId,
    required this.onLinked,
  });

  final String pageId;

  /// A mention became a link: the linked references changed.
  final VoidCallback onLinked;

  @override
  State<UnlinkedReferences> createState() => _UnlinkedReferencesState();
}

class _UnlinkedReferencesState extends State<UnlinkedReferences> {
  bool _open = false;
  bool _busy = false;
  LinkHints? _found;
  Object? _error;
  int _seq = 0;

  Future<void> _load() async {
    final seq = ++_seq;
    final app = AppScope.read(context);
    final backend = app.search.backend!;
    try {
      await app.queue.idle;
      final found = await backend.unlinkedReferences(widget.pageId);
      if (!mounted || seq != _seq) return;
      setState(() {
        _found = found;
        _error = null;
      });
      if (found.indexing) app.search.pump().ignore();
    } catch (e) {
      if (mounted && seq == _seq) setState(() => _error = e);
    }
  }

  void _toggle() {
    setState(() => _open = !_open);
    // Searched again on every opening: notes may have changed meanwhile.
    if (_open) _load();
  }

  Future<void> _link(LinkHint hint) async {
    if (_busy) return;
    final app = AppScope.read(context);
    final backend = app.search.backend!;
    final messenger = ScaffoldMessenger.of(context);
    setState(() => _busy = true);
    try {
      final done = await app.queue.run(() => backend.applyLink(hint));
      if (done) {
        app.refs.invalidate(hint.blockId);
        if (mounted) widget.onLinked();
      } else {
        messenger.showSnackBar(
          const SnackBar(
            content: Text('That text changed, so nothing was linked.'),
          ),
        );
      }
    } catch (_) {
      // Already reported through the write queue.
    }
    // The other mentions of that block moved: search again.
    if (mounted) await _load();
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    if (app.search.backend == null) return const SizedBox.shrink();
    final colors = context.colors;
    final found = _found;
    final muted = TextStyle(fontSize: 13, color: colors.muted);
    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          InkWell(
            key: const ValueKey('unlinked-toggle'),
            onTap: _toggle,
            borderRadius: BorderRadius.circular(6),
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 6),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(
                    _open
                        ? Icons.expand_more_rounded
                        : Icons.chevron_right_rounded,
                    size: 16,
                    color: colors.muted,
                  ),
                  const SizedBox(width: 4),
                  SectionLabel(
                    'Unlinked references',
                    trailing: _open && found != null
                        ? Text(
                            '${found.hints.length}',
                            style: TextStyle(fontSize: 11, color: colors.faint),
                          )
                        : null,
                  ),
                ],
              ),
            ),
          ),
          if (_open) ...[
            const SizedBox(height: 8),
            if (_error != null)
              Text('Could not search: $_error', style: muted)
            else if (found == null)
              Text('Searching…', style: muted)
            else ...[
              if (found.indexing)
                Text(
                  'Still indexing: the list may be incomplete. Open it again later.',
                  style: muted,
                ),
              if (found.hints.isEmpty)
                Text('No unlinked mentions.', style: muted),
              for (final h in found.hints)
                Container(
                  key: ValueKey('unlinked-${h.blockId}-${h.start}'),
                  margin: const EdgeInsets.only(bottom: 8),
                  padding: const EdgeInsets.fromLTRB(14, 10, 14, 10),
                  decoration: BoxDecoration(
                    color: colors.surface,
                    borderRadius: BorderRadius.circular(10),
                  ),
                  child: Row(
                    children: [
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            TextLink(
                              h.isJournal ? longDate(h.pageTitle) : h.pageTitle,
                              onTap: () => app.openId(h.pageId),
                              style: TextStyle(
                                fontSize: 13,
                                fontWeight: FontWeight.w600,
                                color: colors.ink,
                              ),
                            ),
                            const SizedBox(height: 4),
                            SnippetText(h.snippet, maxLines: 3),
                          ],
                        ),
                      ),
                      const SizedBox(width: 8),
                      TextButton(
                        onPressed: _busy ? null : () => _link(h),
                        child: const Text('Link'),
                      ),
                    ],
                  ),
                ),
            ],
          ],
        ],
      ),
    );
  }
}
