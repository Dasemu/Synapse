import 'package:flutter/material.dart';

import '../backend/history_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/pickers.dart' show errorText;
import 'history_settings.dart' show snapshotTime;

/// Asks before a restore.
Future<bool> confirmRestore(
  BuildContext context, {
  required String title,
  required String body,
}) async =>
    await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(title),
        content: SingleChildScrollView(child: Text(body)),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('history-restore-confirm'),
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Restore'),
          ),
        ],
      ),
    ) ??
    false;

/// The saved versions of a page, with what each changed and a way back to it.
Future<void> showPageHistory(BuildContext context, String title) => showDialog(
  context: context,
  builder: (_) => _PageHistory(title: title),
);

class _PageHistory extends StatefulWidget {
  const _PageHistory({required this.title});
  final String title;

  @override
  State<_PageHistory> createState() => _PageHistoryState();
}

class _PageHistoryState extends State<_PageHistory> {
  List<HistoryPageVersion>? _versions;
  String? _error;
  final _diffs = <String, Future<String>>{};
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final history = AppScope.read(context).history;
    try {
      // So that the newest version is what the page holds now.
      if (history.enabled) await history.snapshotNow();
      final list = await history.backend!.pageHistory(widget.title);
      if (mounted) setState(() => _versions = list);
    } catch (e) {
      if (mounted) setState(() => _error = errorText(e));
    }
  }

  Future<void> _restore(HistoryPageVersion v) async {
    final ok = await confirmRestore(
      context,
      title: 'Restore this page?',
      body:
          '"${widget.title}" goes back to how it was on '
          '${snapshotTime(v.snapshot)}. The current notes are saved as a snapshot first.',
    );
    if (!ok || !mounted) return;
    final history = AppScope.read(context).history;
    final messenger = ScaffoldMessenger.of(context);
    final navigator = Navigator.of(context);
    setState(() => _busy = true);
    try {
      await history.restorePage(widget.title, v.snapshot.id);
      if (mounted) navigator.pop();
      messenger.showSnackBar(
        SnackBar(content: Text('Restored "${widget.title}".')),
      );
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = 'Restore failed: ${errorText(e)}';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final versions = _versions;
    return PopScope(
      canPop: !_busy,
      child: AlertDialog(
        title: Text('History of "${widget.title}"'),
        insetPadding: const EdgeInsets.all(12),
        content: SizedBox(
          width: 640,
          height: 480,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (_error != null)
                Text(
                  _error!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              Expanded(
                child: versions == null
                    ? Center(
                        child: _error == null
                            ? const CircularProgressIndicator()
                            : null,
                      )
                    : versions.isEmpty
                    ? Text(
                        'No versions of this page yet.',
                        style: TextStyle(color: colors.muted),
                      )
                    : ListView.builder(
                        itemCount: versions.length,
                        itemBuilder: (_, i) => _version(versions[i]),
                      ),
              ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Widget _version(HistoryPageVersion v) {
    final id = v.snapshot.id;
    return ExpansionTile(
      key: ValueKey('history-version-$id'),
      tilePadding: EdgeInsets.zero,
      expandedCrossAxisAlignment: CrossAxisAlignment.stretch,
      title: Text(snapshotTime(v.snapshot)),
      subtitle: Text(
        v.exists ? v.snapshot.summary : 'Page removed',
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
      onExpansionChanged: (open) {
        if (open) {
          setState(() {
            _diffs[id] ??= AppScope.read(context).history.backend!
                .diffPage(widget.title, id);
          });
        }
      },
      children: [
        if (_diffs[id] != null)
          FutureBuilder<String>(
            future: _diffs[id],
            builder: (_, diff) => diff.hasError
                ? Text('Could not compare: ${errorText(diff.error!)}')
                : diff.hasData
                ? _Diff(diff.data!)
                : const LinearProgressIndicator(),
          ),
        if (v.exists)
          Align(
            alignment: Alignment.centerRight,
            child: TextButton(
              key: ValueKey('history-restore-$id'),
              onPressed: _busy ? null : () => _restore(v),
              child: const Text('Restore this version'),
            ),
          ),
      ],
    );
  }
}

/// A unified diff, added and removed lines tinted.
class _Diff extends StatelessWidget {
  const _Diff(this.text);
  final String text;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    // The file header (`---`, `+++`) only names the two sides.
    final lines = text.split('\n').skip(2).toList();
    while (lines.isNotEmpty && lines.last.isEmpty) {
      lines.removeLast();
    }
    if (lines.isEmpty) {
      return Text('No text changes.', style: TextStyle(color: colors.muted));
    }
    Color? tint(String l) => l.startsWith('+')
        ? Colors.green.withAlpha(0x30)
        : l.startsWith('-')
        ? Colors.red.withAlpha(0x30)
        : null;
    return SelectionArea(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final l in lines)
            ColoredBox(
              color: tint(l) ?? Colors.transparent,
              child: Text(
                l,
                style: TextStyle(
                  fontFamily: 'monospace',
                  fontSize: 12.5,
                  color: l.startsWith('@@') ? colors.faint : colors.ink,
                ),
              ),
            ),
        ],
      ),
    );
  }
}
