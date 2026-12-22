import 'package:flutter/material.dart';

import '../backend/search_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';

/// Search section of the settings view: stemming, index status and rebuild.
class SearchSettings extends StatefulWidget {
  const SearchSettings({super.key});

  @override
  State<SearchSettings> createState() => _SearchSettingsState();
}

class _SearchSettingsState extends State<SearchSettings> {
  @override
  void initState() {
    super.initState();
    // Also brings the index up to date, so that the status shown is current.
    AppScope.read(context).search.pump().ignore();
  }

  Future<void> _run(Future<void> Function() action) async {
    final messenger = ScaffoldMessenger.of(context);
    try {
      await action();
    } catch (e) {
      messenger.showSnackBar(SnackBar(content: Text('Search index: $e')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final search = AppScope.read(context).search;
    if (search.backend == null) return const SizedBox.shrink();
    final colors = context.colors;
    return ListenableBuilder(
      listenable: search,
      builder: (context, _) {
        final status = search.status;
        final String state;
        if (search.error != null) {
          state = 'Indexing failed: ${search.error}';
        } else if (status == null) {
          state = 'Reading the index…';
        } else if (status.ready) {
          state = 'Up to date: ${status.documents} pages and blocks indexed.';
        } else {
          final total = status.totalOps.toInt();
          final percent = total == 0
              ? 0
              : status.indexedOps.toInt() * 100 ~/ total;
          state = 'Indexing… $percent %';
        }
        return Padding(
          padding: const EdgeInsets.only(bottom: 36),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text('Search', style: Theme.of(context).textTheme.headlineSmall),
              const SizedBox(height: 4),
              Text(
                'Stemming also matches other forms of a word, such as plurals. '
                'Changing it rebuilds the index.',
                style: TextStyle(color: colors.muted),
              ),
              const SizedBox(height: 12),
              SegmentedButton<SearchStemming>(
                showSelectedIcon: false,
                emptySelectionAllowed: true,
                segments: const [
                  ButtonSegment(
                    value: SearchStemming.none,
                    label: Text('None'),
                  ),
                  ButtonSegment(
                    value: SearchStemming.english,
                    label: Text('English'),
                  ),
                  ButtonSegment(
                    value: SearchStemming.spanish,
                    label: Text('Spanish'),
                  ),
                ],
                selected: {?status?.stemming},
                onSelectionChanged: (s) {
                  if (s.isNotEmpty) _run(() => search.setStemming(s.first));
                },
              ),
              const SizedBox(height: 12),
              Wrap(
                spacing: 12,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text(state, style: TextStyle(color: colors.muted)),
                  TextButton.icon(
                    key: const ValueKey('search-rebuild'),
                    onPressed: () => _run(search.rebuild),
                    icon: const Icon(Icons.restart_alt_rounded, size: 18),
                    label: const Text('Rebuild index'),
                  ),
                ],
              ),
            ],
          ),
        );
      },
    );
  }
}
