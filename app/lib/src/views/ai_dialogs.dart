import 'package:flutter/material.dart';

import '../backend/ai_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/pickers.dart' show errorText;

String tokensText(AiTokens t) => '${t.input} tokens in, ${t.output} out';

/// False, after explaining how to set one up, when there is no chat provider.
Future<bool> ensureAiProvider(BuildContext context) async {
  final app = AppScope.read(context);
  if (app.ai.configured) return true;
  await showDialog<void>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('No AI provider'),
      content: const Text(
        'Choose a provider and add your API key in Settings, under AI. A local Ollama '
        'server needs no key.',
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Close'),
        ),
        FilledButton(
          onPressed: () {
            Navigator.pop(context);
            app.go(const SettingsRoute());
          },
          child: const Text('Open settings'),
        ),
      ],
    ),
  );
  return false;
}

/// Runs a model call behind a dialog with a Cancel button. Null when cancelled or failed
/// (the error is shown).
Future<T?> runAi<T>(
  BuildContext context,
  String label,
  Future<T> Function(AiBackend ai, int op) call,
) async {
  final app = AppScope.read(context);
  final messenger = ScaffoldMessenger.of(context);
  final op = app.ai.newOp();
  final navigator = Navigator.of(context, rootNavigator: true);
  var open = true;
  showDialog<void>(
    context: context,
    barrierDismissible: false,
    builder: (context) => AlertDialog(
      content: Row(
        children: [
          const SizedBox(
            width: 18,
            height: 18,
            child: CircularProgressIndicator(strokeWidth: 2),
          ),
          const SizedBox(width: 16),
          Expanded(child: Text(label)),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () {
            app.ai.backend?.cancel(op);
            Navigator.pop(context);
          },
          child: const Text('Cancel'),
        ),
      ],
    ),
  ).then((_) => open = false);
  T? out;
  Object? error;
  try {
    await app.ai.flushEdits();
    if (open) out = await app.ai.call((ai) => call(ai, op));
  } catch (e) {
    error = e;
  }
  if (!open) return null; // cancelled
  navigator.pop();
  if (error != null) {
    messenger.showSnackBar(SnackBar(content: Text(errorText(error))));
  }
  return out;
}

/// Summarises `[from, to]` and offers to keep the recap in today's journal.
Future<void> summarizeJournals(
  BuildContext context,
  String from,
  String to,
) async {
  final app = AppScope.read(context);
  if (!await ensureAiProvider(context) || !context.mounted) return;
  final out = await runAi(
    context,
    'Summarizing…',
    (ai, op) => ai.summarize(op, from, to),
  );
  if (out == null || !context.mounted) return;
  if (out.text.isEmpty) {
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('There are no notes in those days.')),
    );
    return;
  }
  final save = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(from == to ? from : '$from to $to'),
      content: SizedBox(
        width: 520,
        child: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SelectableText(out.text),
              const SizedBox(height: 12),
              Text(
                tokensText(out.tokens),
                style: TextStyle(fontSize: 12, color: context.colors.faint),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: const Text('Close'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop(context, true),
          child: const Text("Add to today's journal"),
        ),
      ],
    ),
  );
  if (save == true) {
    await app.ai.saveToJournal('Summary of $from to $to', out.text);
  }
}

/// Proposes a note from last week's journals; nothing is written until accepted.
Future<void> consolidateLastWeek(BuildContext context) async {
  final app = AppScope.read(context);
  if (!await ensureAiProvider(context) || !context.mounted) return;
  final week = app.ai.lastWeek;
  final out = await runAi(
    context,
    'Reading the week of $week…',
    (ai, op) => ai.consolidate(op, week),
  );
  if (out == null || !context.mounted) return;
  final proposal = out.proposal;
  if (proposal == null) {
    app.ai.weekHandled();
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Last week has no journal notes.')),
    );
    return;
  }
  final pageId = await showDialog<String>(
    context: context,
    builder: (_) => _ProposalDialog(app: app, proposal: proposal),
  );
  if (pageId == null) return;
  app.ai.weekHandled();
  app.reload();
  app.openId(pageId);
}

class _ProposalDialog extends StatefulWidget {
  const _ProposalDialog({required this.app, required this.proposal});
  final AppState app;
  final AiProposal proposal;

  @override
  State<_ProposalDialog> createState() => _ProposalDialogState();
}

class _ProposalDialogState extends State<_ProposalDialog> {
  late final _title = TextEditingController(text: widget.proposal.title);
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _title.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    setState(() => _busy = true);
    final p = widget.proposal;
    try {
      final id = await widget.app.queue.run(
        () => widget.app.backend.services.ai!.applyProposal(
          AiProposal(
            title: _title.text,
            blocks: p.blocks,
            tags: p.tags,
            sources: p.sources,
          ),
        ),
        report: false,
      );
      if (mounted) Navigator.pop(context, id);
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = errorText(e);
          _busy = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final p = widget.proposal;
    return AlertDialog(
      title: const Text('Proposed note'),
      content: SizedBox(
        width: 520,
        child: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              TextField(
                key: const ValueKey('ai-proposal-title'),
                controller: _title,
                decoration: InputDecoration(
                  labelText: 'Title',
                  errorText: _error,
                  errorMaxLines: 3,
                ),
              ),
              const SizedBox(height: 12),
              for (final b in p.blocks)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: Text('• $b'),
                ),
              if (p.tags.isNotEmpty)
                Text(
                  'Tags: ${p.tags.join(', ')}',
                  style: TextStyle(color: colors.muted),
                ),
              Text(
                '${p.sources.length} source blocks will be referenced.',
                style: TextStyle(fontSize: 12, color: colors.faint),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Discard'),
        ),
        FilledButton(
          onPressed: _busy ? null : _create,
          child: const Text('Create note'),
        ),
      ],
    );
  }
}

/// Suggests links and tags for a page; each one is applied only when picked.
Future<void> suggestForPage(BuildContext context, String pageId) async {
  final app = AppScope.read(context);
  if (!await ensureAiProvider(context) || !context.mounted) return;
  final out = await runAi(
    context,
    'Looking for links and tags…',
    (ai, op) => ai.suggest(op, pageId),
  );
  if (out == null || !context.mounted) return;
  if (out.links.isEmpty && out.tags.isEmpty) {
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('No suggestions.')));
    return;
  }
  final changed = <String>{};
  await showDialog<void>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) {
        Widget row(
          String id,
          String label,
          String reason,
          Future<void> Function() apply,
        ) => ListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(label),
          subtitle: reason.isEmpty ? null : Text(reason),
          trailing: changed.contains(id)
              ? const Icon(Icons.check_rounded, size: 18)
              : TextButton(
                  key: ValueKey('ai-add-$id'),
                  onPressed: () async {
                    final messenger = ScaffoldMessenger.of(context);
                    try {
                      await app.queue.run(apply, report: false);
                      setState(() => changed.add(id));
                    } catch (e) {
                      messenger.showSnackBar(
                        SnackBar(content: Text(errorText(e))),
                      );
                    }
                  },
                  child: const Text('Add'),
                ),
        );
        return AlertDialog(
          title: const Text('Suggestions'),
          content: SizedBox(
            width: 480,
            child: SingleChildScrollView(
              child: Column(
                children: [
                  for (final l in out.links)
                    row(
                      'link-${l.target}',
                      '[[${l.target}]]${l.exists ? '' : ' (new page)'}',
                      l.reason,
                      () => app.ai.backend!.applyLink(
                        pageId,
                        l.blockId,
                        l.target,
                      ),
                    ),
                  for (final t in out.tags)
                    row(
                      'tag-${t.tag}',
                      '#${t.tag}',
                      t.reason,
                      () => app.backend.addPageTag(pageId, t.tag),
                    ),
                  Text(
                    tokensText(out.tokens),
                    style: TextStyle(fontSize: 12, color: context.colors.faint),
                  ),
                ],
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Done'),
            ),
          ],
        );
      },
    ),
  );
  if (changed.isNotEmpty) app.reload();
}

/// Offers to link pages close in meaning to a block, from the stored index.
Future<void> linkRelatedPages(
  BuildContext context,
  String pageId,
  String blockId,
) async {
  final app = AppScope.read(context);
  final messenger = ScaffoldMessenger.of(context);
  final List<AiLink> links;
  try {
    links = await app.ai.call((ai) => ai.relatedPages(blockId));
  } catch (e) {
    messenger.showSnackBar(SnackBar(content: Text(errorText(e))));
    return;
  }
  if (!context.mounted) return;
  if (links.isEmpty) {
    messenger.showSnackBar(
      const SnackBar(
        content: Text(
          'No related pages. Check that your notes are indexed in Settings, under AI.',
        ),
      ),
    );
    return;
  }
  final added = <String>{};
  await showDialog<void>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) => AlertDialog(
        title: const Text('Related pages'),
        content: SizedBox(
          width: 420,
          child: SingleChildScrollView(
            child: Column(
              children: [
                for (final l in links)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    title: Text(l.target),
                    subtitle: Text(l.reason),
                    trailing: added.contains(l.target)
                        ? const Icon(Icons.check_rounded, size: 18)
                        : TextButton(
                            key: ValueKey('ai-related-${l.target}'),
                            onPressed: () async {
                              // A failure is reported by the write queue.
                              await app.queue.run(
                                () => app.ai.backend!.applyLink(
                                  pageId,
                                  blockId,
                                  l.target,
                                ),
                              );
                              setState(() => added.add(l.target));
                            },
                            child: const Text('Link'),
                          ),
                  ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Done'),
          ),
        ],
      ),
    ),
  );
  if (added.isNotEmpty) app.reload();
}

/// Finds tasks in a block; the picked ones are inserted as `TODO` children.
Future<void> extractTasksFrom(BuildContext context, String blockId) async {
  final app = AppScope.read(context);
  if (!await ensureAiProvider(context) || !context.mounted) return;
  final out = await runAi(
    context,
    'Looking for tasks…',
    (ai, op) => ai.extractTasks(op, blockId),
  );
  if (out == null || !context.mounted) return;
  if (out.tasks.isEmpty) {
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('No tasks found.')));
    return;
  }
  final picked = {...out.tasks};
  final insert = await showDialog<bool>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) => AlertDialog(
        title: const Text('Tasks found'),
        content: SizedBox(
          width: 480,
          child: SingleChildScrollView(
            child: Column(
              children: [
                for (final t in out.tasks)
                  CheckboxListTile(
                    contentPadding: EdgeInsets.zero,
                    controlAffinity: ListTileControlAffinity.leading,
                    value: picked.contains(t),
                    onChanged: (on) => setState(
                      () => on == true ? picked.add(t) : picked.remove(t),
                    ),
                    title: Text(t.text),
                    subtitle: t.due == null && t.priority == null
                        ? null
                        : Text(
                            [
                              if (t.priority != null) 'Priority ${t.priority}',
                              if (t.due != null) 'Due ${t.due}',
                            ].join(' · '),
                          ),
                  ),
                Text(
                  tokensText(out.tokens),
                  style: TextStyle(fontSize: 12, color: context.colors.faint),
                ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: picked.isEmpty
                ? null
                : () => Navigator.pop(context, true),
            child: const Text('Insert'),
          ),
        ],
      ),
    ),
  );
  if (insert != true) return;
  // A failure is reported by the write queue.
  await app.queue.run(
    () => app.ai.backend!.insertTasks(blockId, [
      for (final t in out.tasks)
        if (picked.contains(t)) t,
    ]),
  );
  app.reload();
}

/// Rewrites one block following an instruction, after showing the proposal.
Future<void> rewriteBlockWithAi(BuildContext context, String blockId) async {
  final app = AppScope.read(context);
  if (!await ensureAiProvider(context) || !context.mounted) return;
  final instruction = await showDialog<String>(
    context: context,
    builder: (_) => const _InstructionDialog(),
  );
  if (instruction == null || instruction.trim().isEmpty || !context.mounted) {
    return;
  }
  final out = await runAi(
    context,
    'Rewriting…',
    (ai, op) => ai.rewrite(op, blockId, instruction),
  );
  if (out == null || !context.mounted) return;
  final apply = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('Proposed rewrite'),
      content: SizedBox(
        width: 520,
        child: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(out.original, style: TextStyle(color: context.colors.muted)),
              const Divider(height: 24),
              Text(out.text),
              const SizedBox(height: 12),
              Text(
                tokensText(out.tokens),
                style: TextStyle(fontSize: 12, color: context.colors.faint),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: const Text('Discard'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop(context, true),
          child: const Text('Replace'),
        ),
      ],
    ),
  );
  if (apply != true) return;
  await app.queue.run(
    () => app.ai.backend!.applyRewrite(blockId, out.original, out.text),
  );
  app.reload();
}

class _InstructionDialog extends StatefulWidget {
  const _InstructionDialog();

  @override
  State<_InstructionDialog> createState() => _InstructionDialogState();
}

class _InstructionDialogState extends State<_InstructionDialog> {
  final _text = TextEditingController();

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('Rewrite block'),
    content: SizedBox(
      width: 420,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          TextField(
            key: const ValueKey('ai-instruction'),
            controller: _text,
            autofocus: true,
            decoration: const InputDecoration(labelText: 'Instruction'),
            onSubmitted: (v) => Navigator.pop(context, v),
          ),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final s in const [
                'Fix spelling and grammar',
                'Make it shorter',
                'Make it clearer',
              ])
                ActionChip(
                  label: Text(s),
                  onPressed: () => Navigator.pop(context, s),
                ),
            ],
          ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('Cancel'),
      ),
      FilledButton(
        onPressed: () => Navigator.pop(context, _text.text),
        child: const Text('Rewrite'),
      ),
    ],
  );
}
