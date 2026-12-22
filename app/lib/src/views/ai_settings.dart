import 'package:flutter/material.dart';

import '../state/ai_controller.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/pickers.dart' show errorText;

/// Ai section of the settings view.
class AiSettings extends StatefulWidget {
  const AiSettings({super.key});

  @override
  State<AiSettings> createState() => _AiSettingsState();
}

class _AiSettingsState extends State<AiSettings> {
  @override
  void initState() {
    super.initState();
    // Reading the index is local; it needs the providers set up first.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final ai = AppScope.read(context).ai;
      if (ai.backend != null) ai.refreshStatus();
    });
  }

  @override
  Widget build(BuildContext context) {
    final ai = AppScope.read(context).ai;
    if (ai.backend == null) return const SizedBox.shrink();
    final colors = context.colors;
    return ListenableBuilder(
      listenable: ai,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('AI', style: Theme.of(context).textTheme.headlineSmall),
          const SizedBox(height: 4),
          Text(
            'Bring your own provider. Note text is sent to it only when you use an AI '
            'action, or if you turn on background indexing below. API keys are kept in '
            "this device's keystore.",
            style: TextStyle(color: colors.muted),
          ),
          const SizedBox(height: 14),
          const _ProviderForm(role: AiRole.chat, title: 'Chat'),
          const SizedBox(height: 18),
          const _ProviderForm(
            role: AiRole.embeddings,
            title: 'Embeddings (semantic search)',
          ),
          if (ai.canIndex) ..._index(context, ai),
          SwitchListTile(
            key: const ValueKey('ai-weekly'),
            contentPadding: EdgeInsets.zero,
            title: const Text('Weekly review reminder'),
            subtitle: const Text(
              'Show a card in the journals offering to turn last week into a note.',
            ),
            value: ai.weeklyReminder,
            onChanged: ai.setWeeklyReminder,
          ),
          const SizedBox(height: 36),
        ],
      ),
    );
  }

  List<Widget> _index(BuildContext context, AiController ai) {
    final s = ai.status;
    return [
      const SizedBox(height: 14),
      Text(
        s == null
            ? 'Semantic index: not read yet'
            : 'Semantic index (${s.model}): ${s.pages} pages and ${s.blocks} blocks, '
                  '${s.pending} pending',
        style: TextStyle(color: context.colors.muted),
      ),
      if (ai.indexError != null)
        Text(
          ai.indexError!,
          style: TextStyle(color: Theme.of(context).colorScheme.error),
        ),
      const SizedBox(height: 6),
      if (ai.indexing) const LinearProgressIndicator(),
      Align(
        alignment: Alignment.centerLeft,
        child: TextButton(
          key: const ValueKey('ai-index'),
          onPressed: ai.indexing
              ? ai.stopIndexing
              : () async {
                  if (await _consent(context)) ai.indexNow();
                },
          child: Text(ai.indexing ? 'Stop indexing' : 'Index now'),
        ),
      ),
      SwitchListTile(
        key: const ValueKey('ai-auto-index'),
        contentPadding: EdgeInsets.zero,
        title: const Text('Index new notes automatically'),
        subtitle: const Text(
          'The text of your notes leaves this device: it is sent to the embeddings '
          'provider in the background.',
        ),
        value: ai.autoIndex,
        onChanged: (on) async {
          if (!on || await _consent(context)) ai.setAutoIndex(on);
        },
      ),
    ];
  }

  Future<bool> _consent(BuildContext context) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Send your notes?'),
          content: const Text(
            'Indexing sends the text of your notes to the embeddings provider. With a '
            'local server (such as Ollama) it stays on your machine.',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Send'),
            ),
          ],
        ),
      ) ??
      false;
}

class _ProviderForm extends StatefulWidget {
  const _ProviderForm({required this.role, required this.title});
  final AiRole role;
  final String title;

  @override
  State<_ProviderForm> createState() => _ProviderFormState();
}

class _ProviderFormState extends State<_ProviderForm> {
  String? _kind;
  final _model = TextEditingController();
  final _url = TextEditingController();
  final _key = TextEditingController();
  bool _hasKey = false;
  bool _busy = false;
  String? _message;
  bool _failed = false;
  int? _testOp;
  late final AiController _ai = AppScope.read(context).ai;

  @override
  void initState() {
    super.initState();
    _kind = _ai.providerKind(widget.role);
    _model.text = _ai.providerModel(widget.role);
    _url.text = _ai.providerUrl(widget.role);
    _readKey();
  }

  Future<void> _readKey() async {
    var has = false;
    try {
      has = await _ai.hasKey(widget.role);
    } catch (e) {
      _report('Keystore unavailable: ${errorText(e)}', failed: true);
    }
    if (mounted) setState(() => _hasKey = has);
  }

  @override
  void dispose() {
    final op = _testOp;
    if (op != null) _ai.backend?.cancel(op);
    _model.dispose();
    _url.dispose();
    _key.dispose();
    super.dispose();
  }

  void _report(String message, {bool failed = false}) {
    if (mounted) {
      setState(() {
        _message = message;
        _failed = failed;
      });
    }
  }

  Future<bool> _save() async {
    try {
      await _ai.save(
        widget.role,
        kind: _kind,
        baseUrl: _url.text,
        model: _model.text,
        key: _key.text,
      );
    } catch (e) {
      _report(errorText(e), failed: true);
      return false;
    }
    _key.clear();
    await _readKey();
    final error = _ai.configError;
    _report(error ?? 'Saved', failed: error != null);
    if (widget.role == AiRole.embeddings) await _ai.refreshStatus();
    return error == null;
  }

  Future<void> _test() async {
    setState(() => _busy = true);
    if (await _save() && _kind != null) {
      _report('Testing…');
      final op = _testOp = _ai.newOp();
      try {
        final result = widget.role == AiRole.chat
            ? 'It works: ${await _ai.call((ai) => ai.testChat(op))}'
            : 'It works: ${await _ai.call((ai) => ai.testEmbeddings(op))} dimensions';
        _report(result);
      } catch (e) {
        _report(errorText(e), failed: true);
      }
      _testOp = null;
    }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    final role = widget.role;
    final compatible = _kind == 'openai_compatible';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(widget.title, style: Theme.of(context).textTheme.titleMedium),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 460),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              DropdownButton<String>(
                key: ValueKey('ai-${role.id}-kind'),
                isExpanded: true,
                value: _kind ?? '',
                items: [
                  const DropdownMenuItem(value: '', child: Text('None')),
                  for (final e in aiProviders.entries)
                    // Anthropic has no embeddings API.
                    if (role == AiRole.chat || e.key != 'anthropic')
                      DropdownMenuItem(value: e.key, child: Text(e.value)),
                ],
                onChanged: (v) => setState(() {
                  _kind = v == '' ? null : v;
                  _message = null;
                }),
              ),
              if (_kind != null) ...[
                TextField(
                  key: ValueKey('ai-${role.id}-model'),
                  controller: _model,
                  decoration: const InputDecoration(
                    labelText: 'Model (empty for the default)',
                  ),
                ),
                TextField(
                  key: ValueKey('ai-${role.id}-url'),
                  controller: _url,
                  decoration: InputDecoration(
                    labelText: 'Base URL (optional)',
                    hintText: compatible ? 'http://localhost:11434/v1' : null,
                  ),
                ),
                TextField(
                  key: ValueKey('ai-${role.id}-key'),
                  controller: _key,
                  obscureText: true,
                  autocorrect: false,
                  enableSuggestions: false,
                  decoration: InputDecoration(
                    labelText: compatible ? 'API key (if needed)' : 'API key',
                    hintText: _hasKey ? 'Stored; type to replace' : null,
                  ),
                ),
              ],
            ],
          ),
        ),
        Wrap(
          spacing: 8,
          children: [
            TextButton(
              key: ValueKey('ai-${role.id}-save'),
              onPressed: _busy ? null : _save,
              child: const Text('Save'),
            ),
            if (_kind != null)
              TextButton(
                key: ValueKey('ai-${role.id}-test'),
                onPressed: _busy ? null : _test,
                child: const Text('Save and test'),
              ),
          ],
        ),
        if (_message != null)
          Text(
            _message!,
            style: TextStyle(
              color: _failed
                  ? Theme.of(context).colorScheme.error
                  : context.colors.muted,
            ),
          ),
      ],
    );
  }
}
