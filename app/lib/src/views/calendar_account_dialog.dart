import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../state/calendar_controller.dart';
import '../theme/theme.dart';

/// Picks a CA certificate file and returns its text; replaced in tests.
Future<String?> Function() pickCaFile = () async {
  final file = await openFile(
    acceptedTypeGroups: const [
      XTypeGroup(label: 'Certificate (PEM)', extensions: ['pem', 'crt', 'cer']),
    ],
  );
  return file?.readAsString();
};

/// Adds a CalDAV account, or edits `account`.
Future<void> showCalendarAccountDialog(
  BuildContext context, {
  CalendarAccount? account,
}) => showDialog<void>(
  context: context,
  builder: (_) => _AccountDialog(
    calendar: AppScope.read(context).calendar,
    account: account,
  ),
);

class _AccountDialog extends StatefulWidget {
  const _AccountDialog({required this.calendar, this.account});
  final CalendarController calendar;
  final CalendarAccount? account;

  @override
  State<_AccountDialog> createState() => _AccountDialogState();
}

class _AccountDialogState extends State<_AccountDialog> {
  late final _name = TextEditingController(text: widget.account?.name);
  late final _url = TextEditingController(text: widget.account?.url);
  late final _user = TextEditingController(text: widget.account?.username);
  final _password = TextEditingController();
  late String? _caPem = widget.account?.caPem;
  late final String _id =
      widget.account?.id ?? 'caldav-${DateTime.now().microsecondsSinceEpoch}';
  bool _busy = false;
  String? _error;
  String? _found;

  @override
  void dispose() {
    _name.dispose();
    _url.dispose();
    _user.dispose();
    _password.dispose();
    super.dispose();
  }

  /// The account as typed, or null after showing what is missing.
  CalendarAccount? _typed() {
    var url = _url.text.trim();
    if (url.isNotEmpty && !url.contains('://')) url = 'https://$url';
    final uri = Uri.tryParse(url);
    final user = _user.text.trim();
    final String? problem;
    if (uri == null ||
        uri.host.isEmpty ||
        (uri.scheme != 'https' && uri.scheme != 'http')) {
      problem = 'Enter the address of the server.';
    } else if (uri.userInfo.isNotEmpty) {
      problem = 'Leave user and password out of the address.';
    } else if (user.isEmpty) {
      problem = 'Enter the user name.';
    } else if (widget.account == null && _password.text.isEmpty) {
      problem = 'Enter the password.';
    } else {
      problem = null;
    }
    setState(() {
      _error = problem;
      _found = null;
    });
    if (problem != null) return null;
    final name = _name.text.trim();
    return CalendarAccount(
      id: _id,
      name: name.isEmpty ? uri!.host : name,
      url: url,
      username: user,
      caPem: _caPem,
    );
  }

  Future<void> _run(Future<void> Function() action) async {
    setState(() => _busy = true);
    try {
      await action();
    } catch (e) {
      if (mounted) setState(() => _error = calendarError(e));
    }
    if (mounted) setState(() => _busy = false);
  }

  void _test() {
    final a = _typed();
    if (a == null) return;
    _run(() async {
      final found = await widget.calendar.backend!.test(
        await widget.calendar.connection(a, password: _password.text),
      );
      if (!mounted) return;
      setState(
        () => _found = found.isEmpty
            ? 'Connected, but there are no calendars.'
            : 'Connected: ${found.map((c) => c.name).join(', ')}',
      );
    });
  }

  void _save() {
    final a = _typed();
    if (a == null) return;
    _run(() async {
      await widget.calendar.saveAccount(a, password: _password.text);
      if (mounted) Navigator.pop(context);
      // Errors of this first sync show in the settings section.
      widget.calendar.syncNow();
    });
  }

  Future<void> _pickCa() async {
    try {
      final pem = await pickCaFile();
      if (pem == null || !mounted) return;
      if (!pem.contains('BEGIN CERTIFICATE')) {
        setState(() => _error = 'That file is not a PEM certificate.');
        return;
      }
      setState(() {
        _caPem = pem;
        _error = null;
      });
    } catch (e) {
      if (mounted) setState(() => _error = 'Could not read the file: $e');
    }
  }

  Widget _field(
    String id,
    String label,
    TextEditingController controller, {
    String? hint,
    bool secret = false,
  }) => TextField(
    key: ValueKey('calendar-account-$id'),
    controller: controller,
    obscureText: secret,
    autocorrect: false,
    enableSuggestions: !secret,
    decoration: InputDecoration(labelText: label, hintText: hint),
  );

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final plain = _url.text.trim().startsWith('http://');
    return AlertDialog(
      title: Text(widget.account == null ? 'Add account' : 'Edit account'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _field('name', 'Name', _name, hint: 'Home'),
              TextField(
                key: const ValueKey('calendar-account-url'),
                controller: _url,
                autocorrect: false,
                keyboardType: TextInputType.url,
                onChanged: (_) => setState(() {}),
                decoration: const InputDecoration(
                  labelText: 'Server address',
                  hintText: 'https://cloud.example.com',
                ),
              ),
              if (plain)
                Text(
                  'With http the password travels unencrypted.',
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              _field('user', 'User', _user),
              _field(
                'password',
                'App password',
                _password,
                hint: widget.account == null ? null : 'Unchanged',
                secret: true,
              ),
              const SizedBox(height: 12),
              Wrap(
                spacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  TextButton.icon(
                    key: const ValueKey('calendar-account-ca'),
                    onPressed: _busy ? null : _pickCa,
                    icon: const Icon(Icons.verified_user_outlined, size: 18),
                    label: const Text('Choose CA certificate…'),
                  ),
                  if (_caPem != null)
                    TextButton(
                      key: const ValueKey('calendar-account-ca-remove'),
                      onPressed: _busy
                          ? null
                          : () => setState(() => _caPem = null),
                      child: const Text('Remove certificate'),
                    ),
                ],
              ),
              Text(
                _caPem == null
                    ? 'Only for servers with your own certificate authority.'
                    : 'A custom certificate authority is trusted for this '
                          'account.',
                style: TextStyle(color: colors.muted, fontSize: 12),
              ),
              if (_found != null) ...[
                const SizedBox(height: 12),
                Text(_found!, style: TextStyle(color: colors.accent)),
              ],
              if (_error != null) ...[
                const SizedBox(height: 12),
                Text(
                  _error!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          key: const ValueKey('calendar-account-test'),
          onPressed: _busy ? null : _test,
          child: const Text('Test'),
        ),
        TextButton(
          onPressed: _busy ? null : () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('calendar-account-save'),
          onPressed: _busy ? null : _save,
          child: const Text('Save'),
        ),
      ],
    );
  }
}
