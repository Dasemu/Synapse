import 'package:flutter/material.dart';

import '../state/server_update_controller.dart';
import '../theme/theme.dart';

/// The server's version and the button that updates it, inside the sync settings.
class ServerUpdateSection extends StatefulWidget {
  const ServerUpdateSection(this.controller, {super.key, required this.url});

  final ServerUpdateController controller;

  /// The saved server.
  final String url;

  @override
  State<ServerUpdateSection> createState() => _ServerUpdateSectionState();
}

class _ServerUpdateSectionState extends State<ServerUpdateSection> {
  final _token = TextEditingController();

  ServerUpdateController get server => widget.controller;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(ServerUpdateSection old) {
    super.didUpdateWidget(old);
    if (old.url != widget.url) _load();
  }

  /// After the frame: loading may notify at once.
  void _load() => WidgetsBinding.instance.addPostFrameCallback((_) {
    if (mounted) server.load(widget.url);
  });

  @override
  void dispose() {
    _token.dispose();
    super.dispose();
  }

  Future<void> _update() async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Update the server?'),
        content: const Text(
          'It downloads and builds the latest release, then restarts. Sync pauses while it '
          'restarts and goes on by itself.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('server-update-confirm'),
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Update'),
          ),
        ],
      ),
    );
    if (ok != true || !mounted) return;
    final typed = _token.text;
    await server.update(widget.url, typed);
    if (mounted && server.running) _token.clear();
  }

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(color: context.colors.muted);
    final warning = TextStyle(color: Theme.of(context).colorScheme.error);
    return ListenableBuilder(
      listenable: server,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('Server', style: Theme.of(context).textTheme.titleMedium),
          const SizedBox(height: 4),
          Text('Version: ${server.version ?? 'unknown'}', style: muted),
          const SizedBox(height: 10),
          TextField(
            key: const ValueKey('server-update-token'),
            controller: _token,
            obscureText: true,
            autocorrect: false,
            enableSuggestions: false,
            decoration: InputDecoration(
              labelText: 'Update token',
              hintText: server.hasToken
                  ? 'Saved. Leave empty to keep it.'
                  : 'SYNAPSE_UPDATE_TOKEN of the server',
              isDense: true,
              border: const OutlineInputBorder(),
            ),
          ),
          const SizedBox(height: 10),
          OutlinedButton(
            key: const ValueKey('server-update'),
            onPressed: server.busy || server.running ? null : _update,
            child: const Text('Update server'),
          ),
          if (server.busy || server.running)
            const Padding(
              padding: EdgeInsets.only(top: 10),
              child: LinearProgressIndicator(),
            ),
          if (server.message case final message?) ...[
            const SizedBox(height: 10),
            Text(message, style: server.failed ? warning : muted),
          ],
          if ((server.running || server.failed) && server.log.isNotEmpty) ...[
            const SizedBox(height: 8),
            Container(
              width: double.infinity,
              constraints: const BoxConstraints(maxHeight: 180),
              child: SingleChildScrollView(
                // Stays at the end, where the news is.
                reverse: true,
                child: SelectableText(
                  server.log.trimRight(),
                  style: muted.copyWith(fontFamily: 'monospace', fontSize: 12),
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }
}
