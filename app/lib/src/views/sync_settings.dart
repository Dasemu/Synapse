import 'package:flutter/material.dart';

import '../backend/sync_backend.dart';
import '../state/app_state.dart';
import '../state/sync_controller.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';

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
  String? _tested;

  @override
  void initState() {
    super.initState();
    sync.loadToken();
  }

  @override
  void dispose() {
    _url.dispose();
    _graph.dispose();
    _token.dispose();
    super.dispose();
  }

  void _edited() {
    sync
      ..draftUrl = _url.text
      ..draftGraph = _graph.text
      ..draftToken = _token.text;
    setState(() => _tested = null);
  }

  Future<void> _enable() async {
    setState(() => _tested = null);
    if (await sync.enable(_url.text, _graph.text, _token.text) && mounted) {
      _token.clear();
    }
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
          if (sync.error != null) ...[
            const SizedBox(height: 10),
            Text(sync.error!, style: warning),
          ],
          if (sync.snapshot case final s?) ...[
            const SizedBox(height: 14),
            ..._status(s, muted, warning),
          ],
          const SizedBox(height: 36),
        ],
      ),
    );
  }

  List<Widget> _status(SyncSnapshot s, TextStyle muted, TextStyle warning) => [
    Text('Status: ${syncStatusLabel(s)}'),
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

/// Short description of the client's state.
String syncStatusLabel(SyncSnapshot s) => switch (s.phase) {
  SyncPhase.off => 'off',
  SyncPhase.syncing => 'syncing…',
  SyncPhase.offline => 'offline, will retry',
  SyncPhase.error => 'failed, will retry',
  SyncPhase.idle when s.pendingOps > 0 => 'waiting to send changes',
  SyncPhase.idle => 'up to date',
};
