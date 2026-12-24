import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../backend/sync_backend.dart';
import '../state/app_state.dart';
import '../state/sync_controller.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';
import '../widgets/pickers.dart' show errorText;
import 'server_update.dart';

/// Sync section of the settings view.
class SyncSettings extends StatelessWidget {
  const SyncSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final sync = AppScope.read(context).sync;
    if (sync.backend == null) return const SizedBox.shrink();
    return _SyncForm(sync);
  }
}

class _SyncForm extends StatefulWidget {
  const _SyncForm(this.sync);
  final SyncController sync;

  @override
  State<_SyncForm> createState() => _SyncFormState();
}

class _SyncFormState extends State<_SyncForm> {
  SyncController get sync => widget.sync;

  late final _url = TextEditingController(text: sync.draftUrl ?? sync.url);
  late final _graph = TextEditingController(
    text: sync.draftGraph ?? sync.graphId,
  );
  late final _token = TextEditingController(text: sync.draftToken);
  final _passphrase = TextEditingController();
  final _repeat = TextEditingController();
  late bool _encrypt = sync.draftEncrypted ?? sync.encrypted;

  /// Join a graph that is already encrypted instead of creating one.
  bool _join = false;
  String? _tested;

  /// Why the form cannot be sent.
  String? _invalid;

  /// The form shows the saved encrypted graph and its key is on this device.
  bool get _keyReady =>
      sync.encrypted && sync.hasKey && _graph.text.trim() == sync.graphId;

  @override
  void initState() {
    super.initState();
    sync.loadSecrets();
  }

  @override
  void dispose() {
    _url.dispose();
    _graph.dispose();
    _token.dispose();
    _passphrase.dispose();
    _repeat.dispose();
    super.dispose();
  }

  void _edited() {
    sync
      ..draftUrl = _url.text
      ..draftGraph = _graph.text
      ..draftToken = _token.text
      ..draftEncrypted = _encrypt;
    setState(() => _tested = _invalid = null);
  }

  void _setEncrypt(bool on) {
    _encrypt = on;
    final saved = _graph.text.trim() == sync.graphId && sync.graphId.isNotEmpty;
    // The two kinds never share an id: the server keeps the old graph as it is.
    if (on && saved && !sync.encrypted) {
      _graph.text = SyncController.newGraphId();
    } else if (!on && saved && sync.encrypted) {
      _graph.text = '';
    } else if (on && sync.encrypted && !saved) {
      _graph.text = sync.graphId;
    }
    _edited();
  }

  Future<void> _enable() async {
    setState(() => _tested = _invalid = null);
    final bool ok;
    if (!_encrypt) {
      final leaving = sync.needsConsent;
      if (leaving && !await _confirmPlaintext()) return;
      ok = await sync.enable(
        _url.text,
        _graph.text,
        _token.text,
        allowUnencrypted: leaving,
      );
    } else if (_keyReady && _passphrase.text.isEmpty) {
      ok = await sync.enableEncrypted(_url.text, _graph.text, _token.text);
    } else {
      final problem = _join
          ? (_passphrase.text.isEmpty
                ? 'Enter the passphrase or the recovery key.'
                : null)
          : passphraseProblem(_passphrase.text, _repeat.text);
      if (problem != null) {
        setState(() => _invalid = problem);
        return;
      }
      ok = await sync.enableEncrypted(
        _url.text,
        _graph.text,
        _token.text,
        passphrase: _passphrase.text,
        create: !_join,
      );
    }
    if (ok && mounted) {
      _token.clear();
      _passphrase.clear();
      _repeat.clear();
      setState(() {});
    }
  }

  Future<bool> _confirmPlaintext() async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Sync without encryption?'),
        content: const Text(
          'All the notes and files of this graph will be stored on the server where anyone '
          'with access to it can read them, also what you wrote while it was encrypted.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Sync unencrypted'),
          ),
        ],
      ),
    );
    return ok == true && mounted;
  }

  Future<void> _forgetKey() async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Forget the encryption key?'),
        content: const Text(
          'You will need the passphrase or the recovery key to sync this graph again.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Forget key'),
          ),
        ],
      ),
    );
    if (ok == true) await sync.forgetKey();
  }

  Future<void> _test() async {
    setState(() => _tested = null);
    final message = await sync.test(_url.text, _graph.text, _token.text);
    if (mounted) setState(() => _tested = message);
  }

  Widget _field(
    String key,
    TextEditingController controller,
    String label, {
    String? hint,
    bool secret = false,
    Widget? suffix,
  }) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: TextField(
      key: ValueKey(key),
      controller: controller,
      obscureText: secret,
      autocorrect: false,
      enableSuggestions: false,
      onChanged: (_) => _edited(),
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        isDense: true,
        border: const OutlineInputBorder(),
        suffixIcon: suffix,
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final muted = TextStyle(color: colors.muted);
    final warning = TextStyle(color: Theme.of(context).colorScheme.error);
    return ListenableBuilder(
      listenable: sync,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('Sync', style: Theme.of(context).textTheme.headlineSmall),
          const SizedBox(height: 4),
          Text(
            'Keep this graph in step with your other devices through your own Synapse '
            'server. Use the same graph ID on all of them.',
            style: muted,
          ),
          const SizedBox(height: 14),
          _field(
            'sync-url',
            _url,
            'Server URL',
            hint: 'https://notes.example.com',
          ),
          if (isInsecureUrl(_url.text))
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Text(
                'This address is not encrypted: your token and notes can be read on the '
                'way. Use https:// outside your own network.',
                style: warning,
              ),
            ),
          _field(
            'sync-graph',
            _graph,
            'Graph ID',
            hint: 'Letters, digits, - and _',
            suffix: TextButton(
              onPressed: () {
                _graph.text = SyncController.newGraphId();
                _edited();
              },
              child: const Text('Generate'),
            ),
          ),
          _field(
            'sync-token',
            _token,
            'Token',
            hint: sync.hasToken ? 'Saved. Leave empty to keep it.' : null,
            secret: true,
          ),
          ..._encryption(muted, warning),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              FilledButton(
                key: const ValueKey('sync-enable'),
                onPressed: sync.busy ? null : _enable,
                child: Text(
                  sync.enabled ? 'Save and reconnect' : 'Enable sync',
                ),
              ),
              OutlinedButton(
                onPressed: sync.busy ? null : _test,
                child: const Text('Test connection'),
              ),
              if (sync.connected)
                OutlinedButton(
                  onPressed: sync.busy ? null : sync.syncNow,
                  child: const Text('Sync now'),
                ),
              if (sync.enabled)
                TextButton(
                  onPressed: sync.busy ? null : sync.disable,
                  child: const Text('Turn off'),
                )
              else if (sync.hasToken)
                TextButton(
                  onPressed: sync.busy ? null : sync.forgetToken,
                  child: const Text('Forget token'),
                ),
              if (!sync.enabled && sync.encrypted && sync.hasKey)
                TextButton(
                  onPressed: sync.busy ? null : _forgetKey,
                  child: const Text('Forget key'),
                ),
            ],
          ),
          if (sync.busy)
            const Padding(
              padding: EdgeInsets.only(top: 10),
              child: LinearProgressIndicator(),
            ),
          if (_tested != null) ...[
            const SizedBox(height: 10),
            Text(_tested!, style: muted),
          ],
          if (_invalid != null) ...[
            const SizedBox(height: 10),
            Text(_invalid!, style: warning),
          ],
          if (sync.error != null) ...[
            const SizedBox(height: 10),
            Text(sync.error!, style: warning),
          ],
          if (sync.snapshot case final s?) ...[
            const SizedBox(height: 14),
            ..._status(s, muted, warning),
          ],
          if (sync.url.isNotEmpty) ...[
            const SizedBox(height: 20),
            ServerUpdateSection(
              AppScope.read(context).serverUpdate,
              url: sync.url,
            ),
          ],
          const SizedBox(height: 36),
        ],
      ),
    );
  }

  /// The switch, what it means and the passphrase fields.
  List<Widget> _encryption(TextStyle muted, TextStyle warning) => [
    SwitchListTile(
      key: const ValueKey('sync-encrypt'),
      contentPadding: EdgeInsets.zero,
      title: const Text('End-to-end encryption'),
      subtitle: Text(
        'The server only stores data it cannot read. Assistants (MCP) and other uses of the '
        'server that need to read the notes do not work with an encrypted graph.',
        style: muted,
      ),
      value: _encrypt,
      onChanged: sync.busy ? null : _setEncrypt,
    ),
    if (!_encrypt && sync.encrypted)
      Padding(
        padding: const EdgeInsets.only(bottom: 10),
        child: Text(
          'Without encryption the notes are readable on the server. This needs another graph '
          'ID.',
          style: warning,
        ),
      ),
    if (_encrypt) ...[
      Text(
        'If you lose the passphrase and the recovery key, nobody can recover the data on the '
        'server.',
        style: warning,
      ),
      const SizedBox(height: 4),
      Text(
        'This does not encrypt the notes on this device: anyone who can open its files can '
        'still read them.',
        style: warning,
      ),
      const SizedBox(height: 10),
      if (_keyReady) ...[
        Text('This graph is encrypted. Its key is saved on this device.'),
        const SizedBox(height: 8),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton(
              onPressed: sync.busy ? null : () => _changePassphrase(),
              child: const Text('Change passphrase…'),
            ),
            OutlinedButton(
              onPressed: sync.busy ? null : () => _showRecoveryKey(),
              child: const Text('Recovery key…'),
            ),
          ],
        ),
        const SizedBox(height: 14),
      ] else ...[
        SegmentedButton<bool>(
          segments: const [
            ButtonSegment(value: false, label: Text('New graph')),
            ButtonSegment(value: true, label: Text('Already encrypted')),
          ],
          selected: {_join},
          onSelectionChanged: (v) => setState(() {
            _join = v.first;
            _invalid = null;
          }),
        ),
        const SizedBox(height: 8),
        Text(
          _join
              ? 'Type the graph ID of your other device and its passphrase, or the recovery '
                    'key.'
              : 'Choose a passphrase of at least $minPassphraseLength characters: several '
                    'random words are a good one. Whoever controls the server can try to '
                    'guess it.',
          style: muted,
        ),
        const SizedBox(height: 10),
        _field(
          'sync-passphrase',
          _passphrase,
          _join ? 'Passphrase or recovery key' : 'Passphrase',
          secret: true,
        ),
        if (!_join)
          _field(
            'sync-passphrase-repeat',
            _repeat,
            'Repeat the passphrase',
            secret: true,
          ),
      ],
    ],
    if (sync.oldPlainGraph case final old?)
      Padding(
        padding: const EdgeInsets.only(bottom: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'The unencrypted graph "$old" is still on the server, and in its backups. Once '
              'all your devices use the encrypted one, delete it on the server '
              '(docs/server.md, "Deleting a graph").',
              style: warning,
            ),
            TextButton(
              onPressed: sync.dismissOldPlainGraph,
              child: const Text('I have deleted it'),
            ),
          ],
        ),
      ),
  ];

  Future<void> _changePassphrase() async {
    final done = await showDialog<bool>(
      context: context,
      builder: (_) => _PassphraseDialog(sync),
    );
    if (done == true && mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text(
            'Passphrase changed. Devices that already sync need nothing.',
          ),
        ),
      );
    }
  }

  Future<void> _showRecoveryKey() async {
    final String key;
    try {
      key = await sync.recoveryKey();
    } catch (e) {
      if (mounted) setState(() => _invalid = errorText(e));
      return;
    }
    if (!mounted) return;
    await showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Recovery key'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'It opens this graph without the passphrase, and changing the passphrase does '
              'not cancel it. Keep it on paper or in a password manager, not in your notes.',
            ),
            const SizedBox(height: 12),
            SelectableText(
              key,
              style: const TextStyle(fontFamily: 'monospace'),
            ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Clipboard.setData(ClipboardData(text: key)),
            child: const Text('Copy'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  /// The switch is on but the running connection is still the unencrypted one.
  bool get _notEncryptedYet => _encrypt && sync.connected && !sync.encrypted;

  List<Widget> _status(SyncSnapshot s, TextStyle muted, TextStyle warning) => [
    if (_notEncryptedYet) ...[
      Text(
        'NOT encrypted: this graph still syncs as "${sync.graphId}", which the server can '
        'read. Encryption starts when you save these settings without errors.',
        key: const ValueKey('sync-not-encrypted'),
        style: warning.copyWith(fontWeight: FontWeight.bold),
      ),
      const SizedBox(height: 8),
    ],
    Text(
      'Status: ${syncStatusLabel(s)}${_notEncryptedYet ? ', NOT encrypted' : ''}',
    ),
    Text('Changes waiting to be sent: ${s.pendingOps}', style: muted),
    Text('Last sync: ${_when(s.lastSyncMs)}', style: muted),
    if (s.readOnly)
      Text(
        'This token is read-only: changes made here stay on this device.',
        style: warning,
      ),
    if (s.message != null) Text(s.message!, style: warning),
    if (s.refusedAssets > 0)
      Text('Files refused by the server: ${s.refusedAssets}', style: warning),
    if (s.quarantinedOps > 0)
      Text(
        'Changes that could not be applied: ${s.quarantinedOps}',
        style: warning,
      ),
    if (s.skippedAssets > 0)
      Text(
        'Files missing on this device, not sent: ${s.skippedAssets}',
        style: warning,
      ),
    if (s.failedBlobs > 0)
      Text(
        'Files that could not be downloaded (will retry): ${s.failedBlobs}',
        style: warning,
      ),
  ];

  static String _when(int? ms) {
    if (ms == null) return 'never';
    final d = DateTime.fromMillisecondsSinceEpoch(ms);
    String two(int n) => n.toString().padLeft(2, '0');
    return '${shortDate(d)} ${two(d.hour)}:${two(d.minute)}';
  }
}

/// Why these two fields are not a good new passphrase; null if they are.
String? passphraseProblem(String passphrase, String repeated) {
  if (passphrase.trim().runes.length < minPassphraseLength) {
    return 'The passphrase needs at least $minPassphraseLength characters.';
  }
  return passphrase == repeated ? null : 'The two passphrases are different.';
}

class _PassphraseDialog extends StatefulWidget {
  const _PassphraseDialog(this.sync);
  final SyncController sync;

  @override
  State<_PassphraseDialog> createState() => _PassphraseDialogState();
}

class _PassphraseDialogState extends State<_PassphraseDialog> {
  final _new = TextEditingController();
  final _repeat = TextEditingController();
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _new.dispose();
    _repeat.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final problem = passphraseProblem(_new.text, _repeat.text);
    setState(() {
      _error = problem;
      _busy = problem == null;
    });
    if (problem != null) return;
    final ok = await widget.sync.changePassphrase(_new.text);
    if (!mounted) return;
    if (ok) {
      Navigator.pop(context, true);
    } else {
      setState(() {
        _error = widget.sync.error ?? 'Sync is busy. Try again.';
        _busy = false;
      });
    }
  }

  Widget _field(String key, TextEditingController controller, String label) =>
      Padding(
        padding: const EdgeInsets.only(top: 12),
        child: TextField(
          key: ValueKey(key),
          controller: controller,
          obscureText: true,
          autocorrect: false,
          enableSuggestions: false,
          decoration: InputDecoration(
            labelText: label,
            isDense: true,
            border: const OutlineInputBorder(),
          ),
        ),
      );

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('Change passphrase'),
    content: SingleChildScrollView(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Text(
            'New devices will need the new one. It does not lock out someone who had the old '
            'passphrase and a copy of the server data: for that, move to a new encrypted '
            'graph.',
          ),
          _field('passphrase-new', _new, 'New passphrase'),
          _field('passphrase-repeat', _repeat, 'Repeat it'),
          if (_error != null)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Text(
                _error!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: _busy ? null : () => Navigator.pop(context),
        child: const Text('Cancel'),
      ),
      FilledButton(
        onPressed: _busy ? null : _save,
        child: const Text('Change'),
      ),
    ],
  );
}

/// Short description of the client's state.
String syncStatusLabel(SyncSnapshot s) => switch (s.phase) {
  SyncPhase.off => 'off',
  SyncPhase.syncing => 'syncing…',
  SyncPhase.offline => 'offline, will retry',
  SyncPhase.error => 'failed, will retry',
  SyncPhase.idle when s.pendingOps > 0 => 'waiting to send changes',
  SyncPhase.idle => 'up to date',
};
