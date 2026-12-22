import 'package:flutter/material.dart';

import '../backend/importer_backend.dart';
import '../state/importer_controller.dart';
import '../theme/theme.dart';

/// Preview and options, then progress, then the report of one Logseq import. The dialog
/// blocks the app while the import runs, so nothing is edited meanwhile.
class ImportWizard extends StatefulWidget {
  const ImportWizard({
    super.key,
    required this.importer,
    required this.dir,
    required this.preview,
  });

  final ImporterController importer;
  final String dir;
  final ImportPreviewData preview;

  @override
  State<ImportWizard> createState() => _ImportWizardState();
}

class _ImportWizardState extends State<ImportWizard> {
  bool _skipExisting = false;
  bool _keepLegacy = false;
  bool _running = false;
  bool _cancelling = false;
  ImportEvent? _result;

  Future<void> _import() async {
    setState(() => _running = true);
    final result = await widget.importer.run(
      widget.dir,
      skipExisting: _skipExisting,
      keepLegacy: _keepLegacy,
    );
    if (!mounted) return;
    setState(() {
      _running = false;
      _result = result;
    });
  }

  void _cancel() {
    setState(() => _cancelling = true);
    widget.importer.cancel();
  }

  @override
  Widget build(BuildContext context) {
    final result = _result;
    final (title, body, actions) = result != null
        ? _report(result)
        : _running
        ? _progress()
        : _options();
    return PopScope(
      canPop: !_running,
      child: AlertDialog(
        title: Text(title),
        content: SizedBox(
          width: 460,
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: body,
            ),
          ),
        ),
        actions: actions,
      ),
    );
  }

  (String, List<Widget>, List<Widget>) _options() {
    final p = widget.preview;
    final muted = TextStyle(color: context.colors.muted);
    final format = p.orgFiles == 0
        ? 'Markdown'
        : p.markdownFiles == 0
        ? 'Org'
        : 'Markdown and org';
    return (
      'Import from Logseq',
      [
        Text(widget.dir, style: muted),
        const SizedBox(height: 12),
        Text('Format: $format'),
        Text(
          [
            _plural(p.pages, 'page'),
            _plural(p.journals, 'journal'),
            if (p.whiteboards > 0) _plural(p.whiteboards, 'whiteboard'),
            if (p.drawings > 0) _plural(p.drawings, 'drawing'),
            '${_plural(p.assets, 'asset')} (${_size(p.assetBytes)})',
          ].join(', '),
        ),
        ..._list('Warnings', p.warnings),
        const SizedBox(height: 8),
        CheckboxListTile(
          key: const ValueKey('import-skip-existing'),
          contentPadding: EdgeInsets.zero,
          value: _skipExisting,
          onChanged: (v) => setState(() => _skipExisting = v ?? false),
          title: const Text('Skip pages that already have content'),
          subtitle: const Text(
            'Otherwise they are updated; your own edits are never overwritten.',
          ),
        ),
        CheckboxListTile(
          key: const ValueKey('import-keep-legacy'),
          contentPadding: EdgeInsets.zero,
          value: _keepLegacy,
          onChanged: (v) => setState(() => _keepLegacy = v ?? false),
          title: const Text("Keep Logseq's own pages"),
          subtitle: const Text('contents, card, favorites and PDF highlights'),
        ),
        const SizedBox(height: 8),
        Text(
          'Editing is blocked until the import ends; large graphs take a few minutes.',
          style: muted,
        ),
      ],
      [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('import-start'),
          onPressed: _import,
          child: const Text('Import'),
        ),
      ],
    );
  }

  (String, List<Widget>, List<Widget>) _progress() {
    return (
      'Importing…',
      [
        ValueListenableBuilder(
          valueListenable: widget.importer.progress,
          builder: (context, ImportEvent? e, _) {
            final label = switch (e?.phase) {
              'assets' => 'Copying assets',
              'parsing' => 'Reading files',
              'pages' => 'Creating pages',
              'blocks' => 'Writing blocks',
              _ => 'Scanning',
            };
            final total = e?.total ?? 0;
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(total > 0 ? '$label: ${e!.done} of $total' : label),
                const SizedBox(height: 8),
                LinearProgressIndicator(
                  value: total > 0 ? e!.done / total : null,
                ),
              ],
            );
          },
        ),
        const SizedBox(height: 12),
        Text(
          'Editing is blocked until this ends. Cancelling undoes the whole import.',
          style: TextStyle(color: context.colors.muted),
        ),
      ],
      [
        TextButton(
          key: const ValueKey('import-cancel'),
          onPressed: _cancelling ? null : _cancel,
          child: Text(_cancelling ? 'Cancelling…' : 'Cancel import'),
        ),
      ],
    );
  }

  (String, List<Widget>, List<Widget>) _report(ImportEvent e) {
    final r = e.report;
    final (title, body) = r != null
        ? (
            'Import finished',
            <Widget>[
              Text(
                [
                  _plural(r.pages, 'page'),
                  _plural(r.journals, 'journal'),
                  _plural(r.blocks, 'block'),
                  '${_plural(r.assets, 'asset')} (${_size(r.assetBytes)})',
                ].join(', '),
              ),
              Text('${r.updated} updated, ${r.unchanged} unchanged.'),
              if (r.orgFiles > 0) Text('${_plural(r.orgFiles, 'org file')}.'),
              if (r.boards > 0)
                Text(
                  '${_plural(r.boards, 'whiteboard or drawing page')}: the canvas '
                  'layout is not reproduced, the original file is attached.',
                ),
              ..._list('Queries not converted', r.unconvertedQueries),
              ..._list("Logseq's own pages left out", r.skippedLegacy),
              ..._list('Warnings', r.warnings),
            ],
          )
        : e.cancelled
        ? ('Import cancelled', <Widget>[const Text('Nothing was changed.')])
        : ('Import failed', <Widget>[Text(e.error ?? 'Unknown error')]);
    return (
      title,
      body,
      [
        FilledButton(
          key: const ValueKey('import-close'),
          onPressed: () => Navigator.pop(context),
          child: const Text('Close'),
        ),
      ],
    );
  }

  /// A titled list, cut short: a large graph can produce thousands of warnings.
  List<Widget> _list(String title, List<String> items) {
    const shown = 50;
    if (items.isEmpty) return const [];
    return [
      const SizedBox(height: 12),
      Text(
        '$title (${items.length})',
        style: const TextStyle(fontWeight: FontWeight.w600),
      ),
      SelectableText(
        [
          ...items.take(shown),
          if (items.length > shown) '… and ${items.length - shown} more',
        ].join('\n'),
        style: TextStyle(fontSize: 12, color: context.colors.muted),
      ),
    ];
  }
}

String _plural(int n, String word) => '$n $word${n == 1 ? '' : 's'}';

String _size(int bytes) => bytes < 1024 * 1024
    ? '${(bytes / 1024).ceil()} KB'
    : '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
