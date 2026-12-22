import 'package:flutter/material.dart';

import '../backend/history_backend.dart';
import '../state/app_state.dart';
import '../state/history_controller.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';
import '../widgets/pickers.dart' show errorText;
import 'history_dialogs.dart';

/// History section of the settings view.
class HistorySettings extends StatefulWidget {
  const HistorySettings({super.key});

  @override
  State<HistorySettings> createState() => _HistorySettingsState();
}

class _HistorySettingsState extends State<HistorySettings> {
  static const _page = 10;

  late final HistoryController _history = AppScope.read(context).history;
  List<HistorySnapshot>? _snapshots;
  Object? _listError;
  int _limit = _page;
  int? _seen;
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    if (_history.backend == null) return;
    _history.addListener(_changed);
    _load();
  }

  @override
  void dispose() {
    _history.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (_seen != _history.revision) _load();
    setState(() {});
  }

  Future<void> _load() async {
    _seen = _history.revision;
    try {
      // One more than shown, to know whether there are older ones.
      final list = await _history.backend!.snapshots(limit: _limit + 1);
      if (!mounted) return;
      setState(() {
        _snapshots = list;
        _listError = null;
      });
    } catch (e) {
      if (mounted) setState(() => _listError = e);
    }
  }

  void _say(String message) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));

  Future<void> _snapshotNow() async {
    setState(() => _busy = true);
    final before = _history.revision;
    final ok = await _history.snapshotNow();
    if (!mounted) return;
    setState(() => _busy = false);
    if (ok) {
      _say(
        before == _history.revision
            ? 'Nothing changed since the last snapshot.'
            : 'Snapshot saved.',
      );
    } else {
      _say('Snapshot failed: ${_history.error}');
    }
  }

  Future<void> _restore(HistorySnapshot s) async {
    final ok = await confirmRestore(
      context,
      title: 'Restore all notes?',
      body:
          'Every page goes back to how it was on ${snapshotTime(s)}. Pages created '
          'since then are removed. The current notes are saved as a snapshot first, '
          'so you can come back to them.',
    );
    if (!ok || !mounted) return;
    setState(() => _busy = true);
    // Nothing may be edited while every page is being rewritten.
    final navigator = Navigator.of(context, rootNavigator: true);
    showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => const PopScope(
        canPop: false,
        child: AlertDialog(
          content: Row(
            children: [
              CircularProgressIndicator(),
              SizedBox(width: 20),
              Expanded(child: Text('Restoring your notes…')),
            ],
          ),
        ),
      ),
    ).ignore();
    String message;
    final messenger = ScaffoldMessenger.of(context);
    try {
      final r = await _history.restoreGraph(s.id);
      message = 'Restored: ${r.restored} changed, ${r.removed} removed.';
    } catch (e) {
      message = 'Restore failed: ${errorText(e)}';
    }
    navigator.pop();
    // The restore rebuilt the view, so this state may be gone.
    if (mounted) setState(() => _busy = false);
    messenger.showSnackBar(SnackBar(content: Text(message)));
  }

  @override
  Widget build(BuildContext context) {
    if (_history.backend == null) return const SizedBox.shrink();
    final colors = context.colors;
    final muted = TextStyle(color: colors.muted);
    final danger = TextStyle(color: Theme.of(context).colorScheme.error);
    final list = _snapshots;
    return Padding(
      padding: const EdgeInsets.only(bottom: 36),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('History', style: Theme.of(context).textTheme.headlineSmall),
          const SizedBox(height: 4),
          Text(
            'Snapshots of your notes are kept on this device so you can go back. They do '
            'not include attached files, and they are lost with the device unless you '
            'push them to a remote repository.',
            style: muted,
          ),
          const SizedBox(height: 8),
          SwitchListTile(
            key: const ValueKey('history-enabled'),
            contentPadding: EdgeInsets.zero,
            title: const Text('Automatic snapshots'),
            value: _history.enabled,
            onChanged: _history.setEnabled,
          ),
          if (_history.enabled) ...[
            _Interval(
              key: const ValueKey('history-min'),
              label: 'Time between snapshots, at least',
              value: _history.minMinutes,
              choices: const [1, 5, 15, 30, 60],
              onChanged: (v) => _history.setIntervals(minMinutes: v),
            ),
            _Interval(
              key: const ValueKey('history-max'),
              label: 'While you keep editing, at the latest every',
              value: _history.maxMinutes,
              choices: const [15, 30, 60, 180, 720, 1440],
              onChanged: (v) => _history.setIntervals(maxMinutes: v),
            ),
          ],
          const SizedBox(height: 8),
          if (_history.error != null)
            Text('Last snapshot failed: ${_history.error}', style: danger),
          if (list != null)
            Text(
              list.isEmpty
                  ? 'No snapshots yet.'
                  : 'Last snapshot: ${snapshotTime(list.first)}',
              key: const ValueKey('history-last'),
              style: muted,
            ),
          const SizedBox(height: 8),
          FilledButton.tonal(
            key: const ValueKey('history-snapshot-now'),
            onPressed: _busy ? null : _snapshotNow,
            child: const Text('Snapshot now'),
          ),
          const SizedBox(height: 8),
          if (_listError != null)
            Text(
              'Could not read the history: ${errorText(_listError!)}',
              style: danger,
            ),
          for (final s in (list ?? const <HistorySnapshot>[]).take(_limit))
            ListTile(
              key: ValueKey('history-snapshot-${s.id}'),
              contentPadding: EdgeInsets.zero,
              dense: true,
              title: Text(snapshotTime(s)),
              subtitle: Text(
                s.summary,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
              ),
              trailing: TextButton(
                onPressed: _busy ? null : () => _restore(s),
                child: const Text('Restore'),
              ),
            ),
          if ((list?.length ?? 0) > _limit)
            TextButton(
              onPressed: () {
                _limit += _page * 3;
                _load();
              },
              child: const Text('Show older'),
            ),
          const SizedBox(height: 8),
          const _Remote(),
        ],
      ),
    );
  }
}

/// "22 Dec 2026, 16:05", in local time.
String snapshotTime(HistorySnapshot s) {
  final t = DateTime.fromMillisecondsSinceEpoch(s.time * 1000);
  String two(int n) => n.toString().padLeft(2, '0');
  return '${shortDate(t)} ${t.year}, ${two(t.hour)}:${two(t.minute)}';
}

class _Interval extends StatelessWidget {
  const _Interval({
    super.key,
    required this.label,
    required this.value,
    required this.choices,
    required this.onChanged,
  });
  final String label;
  final int value;
  final List<int> choices;
  final ValueChanged<int> onChanged;

  static String _name(int minutes) => minutes < 60
      ? '$minutes min'
      : (minutes == 60 ? '1 hour' : '${minutes ~/ 60} hours');

  @override
  Widget build(BuildContext context) => Row(
    children: [
      Expanded(child: Text(label)),
      const SizedBox(width: 12),
      DropdownButton<int>(
        value: value,
        items: [
          for (final m in {...choices, value}.toList()..sort())
            DropdownMenuItem(value: m, child: Text(_name(m))),
        ],
        onChanged: (v) => v == null ? null : onChanged(v),
      ),
    ],
  );
}

/// Optional push of the snapshots to a Git repository.
class _Remote extends StatefulWidget {
  const _Remote();

  @override
  State<_Remote> createState() => _RemoteState();
}

class _RemoteState extends State<_Remote> {
  late final HistoryController _history = AppScope.read(context).history;
  late final _url = TextEditingController(text: _history.remoteUrl);
  late final _branch = TextEditingController(text: _history.remoteBranch);
  late final _user = TextEditingController(text: _history.remoteUser);
  final _token = TextEditingController();
  bool _saved = false;
  bool _busy = false;
  String? _message;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    _checkToken();
  }

  Future<void> _checkToken() async {
    try {
      final saved = await _history.hasToken();
      if (mounted) setState(() => _saved = saved);
    } catch (e) {
      _show('The system keystore is not available: ${errorText(e)}', true);
    }
  }

  @override
  void dispose() {
    _url.dispose();
    _branch.dispose();
    _user.dispose();
    _token.dispose();
    super.dispose();
  }

  void _show(String message, [bool failed = false]) {
    if (!mounted) return;
    setState(() {
      _message = message;
      _failed = failed;
    });
  }

  Future<void> _run(Future<String> Function() action) async {
    setState(() {
      _busy = true;
      _message = null;
    });
    try {
      await _history.saveRemote(
        url: _url.text,
        branch: _branch.text,
        user: _user.text,
        token: _token.text,
      );
      _token.clear();
      await _checkToken();
      _show(await action());
    } catch (e) {
      _show(errorText(e), true);
    }
    if (mounted) setState(() => _busy = false);
  }

  Widget _field(
    String key,
    TextEditingController controller,
    String label, {
    String? hint,
    bool obscure = false,
  }) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: TextField(
      key: ValueKey(key),
      controller: controller,
      obscureText: obscure,
      autocorrect: false,
      enableSuggestions: false,
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        isDense: true,
        border: const OutlineInputBorder(),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) => ExpansionTile(
    key: const ValueKey('history-remote'),
    tilePadding: EdgeInsets.zero,
    childrenPadding: const EdgeInsets.only(top: 6),
    expandedCrossAxisAlignment: CrossAxisAlignment.start,
    title: const Text('Remote repository (optional)'),
    children: [
      _field(
        'history-url',
        _url,
        'Repository URL',
        hint: 'https://git.example.com/me/notes.git',
      ),
      _field('history-branch', _branch, 'Branch'),
      _field('history-user', _user, 'User'),
      _field(
        'history-token',
        _token,
        _saved ? 'Access token (saved; type to replace)' : 'Access token',
        obscure: true,
      ),
      Wrap(
        spacing: 8,
        children: [
          FilledButton.tonal(
            key: const ValueKey('history-remote-save'),
            onPressed: _busy ? null : () => _run(() async => 'Saved.'),
            child: const Text('Save'),
          ),
          FilledButton.tonal(
            key: const ValueKey('history-push'),
            onPressed: _busy
                ? null
                : () => _run(() async {
                    final r = await _history.push();
                    return r.updated
                        ? 'Pushed.'
                        : 'The remote is already up to date.';
                  }),
            child: const Text('Push now'),
          ),
          if (_saved)
            TextButton(
              onPressed: _busy
                  ? null
                  : () async {
                      try {
                        await _history.forgetToken();
                        await _checkToken();
                      } catch (e) {
                        _show(errorText(e), true);
                      }
                    },
              child: const Text('Forget token'),
            ),
        ],
      ),
      if (_message != null)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text(
            _message!,
            style: TextStyle(
              color: _failed
                  ? Theme.of(context).colorScheme.error
                  : context.colors.muted,
            ),
          ),
        ),
    ],
  );
}
