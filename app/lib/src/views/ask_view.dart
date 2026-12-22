import 'package:flutter/material.dart';

import '../editor/block_row.dart' show blockTextStyle;
import '../state/ai_controller.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import 'ai_dialogs.dart';

final _blockRef = RegExp(r'\(\(([0-9a-fA-F-]{36})\)\)');

/// Ask your notes.
class AskView extends StatefulWidget {
  const AskView({super.key});

  @override
  State<AskView> createState() => _AskViewState();
}

class _AskViewState extends State<AskView> {
  final _question = TextEditingController();

  @override
  void dispose() {
    _question.dispose();
    super.dispose();
  }

  void _ask() {
    final q = _question.text.trim();
    if (q.isNotEmpty) AppScope.read(context).ai.ask(q);
  }

  Future<void> _summarize() async {
    final today = DateTime.parse(AppScope.read(context).backend.today());
    final range = await showDateRangePicker(
      context: context,
      firstDate: DateTime(2000),
      lastDate: today,
      initialDateRange: DateTimeRange(
        start: DateTime(today.year, today.month, today.day - 6),
        end: today,
      ),
    );
    if (range == null || !mounted) return;
    String day(DateTime d) => d.toIso8601String().substring(0, 10);
    await summarizeJournals(context, day(range.start), day(range.end));
  }

  @override
  Widget build(BuildContext context) {
    final ai = AppScope.read(context).ai;
    final colors = context.colors;
    return ListenableBuilder(
      listenable: ai,
      builder: (context, _) => LayoutBuilder(
        builder: (context, box) {
          final a = ai.answer;
          return ListView(
            padding: EdgeInsets.symmetric(
              horizontal: sidePadding(box.maxWidth),
              vertical: 28,
            ),
            children: [
              Text('Ask', style: Theme.of(context).textTheme.headlineSmall),
              const SizedBox(height: 4),
              Text(
                'Answers come from your notes. Asking sends your question and the notes '
                'that match it to the provider you configured.',
                style: TextStyle(color: colors.muted),
              ),
              const SizedBox(height: 16),
              if (!ai.configured) ..._setup(context) else ..._chat(ai, a),
            ],
          );
        },
      ),
    );
  }

  List<Widget> _setup(BuildContext context) => [
    const Text(
      'No AI provider is set up. Choose one and add your API key in Settings, under AI. '
      'A local Ollama server needs no key.',
    ),
    const SizedBox(height: 12),
    Align(
      alignment: Alignment.centerLeft,
      child: FilledButton(
        onPressed: () => AppScope.read(context).go(const SettingsRoute()),
        child: const Text('Open settings'),
      ),
    ),
  ];

  List<Widget> _chat(AiController ai, AiAnswer? a) {
    final colors = context.colors;
    final running = a?.running ?? false;
    final result = a?.result;
    return [
      TextField(
        key: const ValueKey('ai-question'),
        controller: _question,
        minLines: 1,
        maxLines: 5,
        textInputAction: TextInputAction.send,
        onSubmitted: (_) => _ask(),
        decoration: const InputDecoration(
          hintText: 'What did I decide about…?',
          border: OutlineInputBorder(),
        ),
      ),
      const SizedBox(height: 10),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          running
              ? FilledButton.icon(
                  onPressed: ai.stopAnswer,
                  icon: const Icon(Icons.stop_rounded, size: 18),
                  label: const Text('Stop'),
                )
              : FilledButton(onPressed: _ask, child: const Text('Ask')),
          TextButton(
            onPressed: _summarize,
            child: const Text('Summarize journals…'),
          ),
          TextButton(
            onPressed: () => consolidateLastWeek(context),
            child: const Text('Consolidate last week'),
          ),
        ],
      ),
      if (a != null) ...[
        const SizedBox(height: 24),
        Text(a.question, style: Theme.of(context).textTheme.titleMedium),
        const SizedBox(height: 10),
        if (running && a.text.isEmpty)
          const Align(
            alignment: Alignment.centerLeft,
            child: SizedBox(
              width: 18,
              height: 18,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
          ),
        SelectionArea(child: Text.rich(_answerSpan(a))),
        if (a.error != null)
          Padding(
            padding: const EdgeInsets.only(top: 10),
            child: Text(
              a.error!,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ),
        if (result?.warning != null)
          Padding(
            padding: const EdgeInsets.only(top: 10),
            child: Text(
              '${result!.warning}. Only full-text search was used.',
              style: TextStyle(color: colors.muted),
            ),
          ),
        if (result != null && a.error == null) ...[
          const SizedBox(height: 16),
          for (final (i, c) in result.citations.indexed)
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: InkWell(
                key: ValueKey('ai-source-${c.blockId}'),
                onTap: () => _open(c.pageId),
                child: Text(
                  '[${i + 1}] ${c.pageTitle}: ${c.excerpt}',
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: colors.muted, fontSize: 13),
                ),
              ),
            ),
          Text(
            '${result.contextNotes} notes read · ${tokensText(result.tokens)}',
            style: TextStyle(color: colors.faint, fontSize: 12),
          ),
        ],
        if (!running && a.text.isNotEmpty) ...[
          const SizedBox(height: 12),
          Align(
            alignment: Alignment.centerLeft,
            child: TextButton.icon(
              onPressed: () async {
                final messenger = ScaffoldMessenger.of(context);
                await ai.saveToJournal(a.question, a.text.toString().trim());
                messenger.showSnackBar(
                  const SnackBar(content: Text("Added to today's journal")),
                );
              },
              icon: const Icon(Icons.post_add_rounded, size: 18),
              label: const Text("Save to today's journal"),
            ),
          ),
        ],
      ],
    ];
  }

  void _open(String pageId) =>
      AppScope.read(context).navigate(PageTarget(id: pageId));

  /// The answer with `((block))` citations replaced by numbered links to their page.
  InlineSpan _answerSpan(AiAnswer a) {
    final text = a.text.toString();
    final citations = a.result?.citations ?? const [];
    final spans = <InlineSpan>[];
    var from = 0;
    for (final m in _blockRef.allMatches(text)) {
      spans.add(TextSpan(text: text.substring(from, m.start)));
      from = m.end;
      final i = citations.indexWhere((c) => c.blockId == m[1]!.toLowerCase());
      if (i < 0) continue;
      spans.add(
        WidgetSpan(
          alignment: PlaceholderAlignment.middle,
          child: InkWell(
            key: ValueKey('ai-cite-${i + 1}'),
            onTap: () => _open(citations[i].pageId),
            child: Text(
              '[${i + 1}]',
              style: TextStyle(color: context.colors.accent, fontSize: 13),
            ),
          ),
        ),
      );
    }
    spans.add(TextSpan(text: text.substring(from)));
    return TextSpan(style: blockTextStyle(context), children: spans);
  }
}
