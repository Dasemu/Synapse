import 'package:flutter/material.dart';

import '../backend/calendar_backend.dart';
import '../state/app_state.dart';
import '../state/calendar_controller.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';
import 'calendar_account_dialog.dart';

/// Calendar section of the settings view.
class CalendarSettings extends StatefulWidget {
  const CalendarSettings({super.key});

  @override
  State<CalendarSettings> createState() => _CalendarSettingsState();
}

class _CalendarSettingsState extends State<CalendarSettings> {
  @override
  void initState() {
    super.initState();
    final calendar = AppScope.read(context).calendar;
    if (calendar.backend != null) calendar.loadSources();
  }

  @override
  Widget build(BuildContext context) {
    final calendar = AppScope.read(context).calendar;
    if (calendar.backend == null) return const SizedBox.shrink();
    final colors = context.colors;
    return ListenableBuilder(
      listenable: calendar,
      builder: (context, _) {
        final accounts = calendar.accounts;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    'Calendars',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                ),
                TextButton.icon(
                  key: const ValueKey('calendar-add-account'),
                  onPressed: () => showCalendarAccountDialog(context),
                  icon: const Icon(Icons.add_rounded, size: 18),
                  label: const Text('Add account'),
                ),
              ],
            ),
            const SizedBox(height: 4),
            Text(
              'Sync events and tasks with CalDAV servers such as Nextcloud or '
              'Radicale. Events appear on your journal days; tasks become blocks.',
              style: TextStyle(color: colors.muted),
            ),
            for (final a in accounts) _Account(calendar: calendar, account: a),
            if (accounts.isNotEmpty) ...[
              const SizedBox(height: 14),
              _TaskListPicker(calendar: calendar),
              Row(
                children: [
                  const Text('Sync'),
                  const SizedBox(width: 12),
                  DropdownButton<int>(
                    key: const ValueKey('calendar-interval'),
                    value: calendar.intervalMinutes,
                    items: [
                      for (final m in CalendarController.intervals)
                        DropdownMenuItem(
                          value: m,
                          child: Text(
                            m == 0 ? 'only by hand' : 'every $m minutes',
                          ),
                        ),
                    ],
                    onChanged: (m) => calendar.intervalMinutes = m!,
                  ),
                ],
              ),
              const SizedBox(height: 8),
              Wrap(
                spacing: 12,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  OutlinedButton(
                    key: const ValueKey('calendar-sync-now'),
                    onPressed: calendar.syncing ? null : calendar.syncNow,
                    child: Text(calendar.syncing ? 'Syncing…' : 'Sync now'),
                  ),
                  if (calendar.lastSync case final at?)
                    Text(
                      'Last sync ${_when(at)}',
                      style: TextStyle(color: colors.muted, fontSize: 12),
                    ),
                ],
              ),
            ],
            if (calendar.error case final error?) ...[
              const SizedBox(height: 8),
              Text(
                error,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ],
            const SizedBox(height: 36),
          ],
        );
      },
    );
  }

  static String _when(DateTime at) {
    String two(int n) => n.toString().padLeft(2, '0');
    return '${shortDate(at)}, ${two(at.hour)}:${two(at.minute)}';
  }
}

class _Account extends StatelessWidget {
  const _Account({required this.calendar, required this.account});
  final CalendarController calendar;
  final CalendarAccount account;

  Future<void> _remove(BuildContext context) async {
    final messenger = ScaffoldMessenger.of(context);
    final sure = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text('Remove ${account.name}?'),
        content: const Text(
          'Its events disappear from the journals. Task blocks stay in your '
          'notes and nothing is deleted on the server.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('calendar-remove-confirm'),
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Remove'),
          ),
        ],
      ),
    );
    if (sure != true) return;
    try {
      await calendar.removeAccount(account);
    } catch (e) {
      messenger.showSnackBar(
        SnackBar(content: Text('Could not remove it: ${calendarError(e)}')),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final sources = [
      for (final s in calendar.sources)
        if (s.account == account.id) s,
    ];
    return Padding(
      padding: const EdgeInsets.only(top: 14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      account.name,
                      style: const TextStyle(fontWeight: FontWeight.w600),
                    ),
                    Text(
                      '${account.username} · ${account.url}',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: colors.muted, fontSize: 12),
                    ),
                  ],
                ),
              ),
              IconButton(
                key: ValueKey('calendar-edit-${account.id}'),
                tooltip: 'Edit account',
                iconSize: 18,
                onPressed: () =>
                    showCalendarAccountDialog(context, account: account),
                icon: const Icon(Icons.edit_outlined),
              ),
              IconButton(
                key: ValueKey('calendar-remove-${account.id}'),
                tooltip: 'Remove account',
                iconSize: 18,
                onPressed: () => _remove(context),
                icon: const Icon(Icons.delete_outline),
              ),
            ],
          ),
          for (final s in sources)
            CheckboxListTile(
              key: ValueKey('calendar-source-${s.account}-${s.href}'),
              dense: true,
              contentPadding: EdgeInsets.zero,
              controlAffinity: ListTileControlAffinity.leading,
              title: Text(s.name),
              subtitle: Text(_kinds(s)),
              value: s.enabled,
              onChanged: calendar.syncing
                  ? null
                  : (v) => calendar.setSourceEnabled(s, v!),
            ),
        ],
      ),
    );
  }

  static String _kinds(CalendarSourceData s) =>
      [if (s.events) 'events', if (s.tasks) 'tasks'].join(' and ');
}

class _TaskListPicker extends StatelessWidget {
  const _TaskListPicker({required this.calendar});
  final CalendarController calendar;

  @override
  Widget build(BuildContext context) {
    final lists = <TaskList, String>{
      for (final s in calendar.sources)
        if (s.tasks && s.enabled)
          if (calendar.account(s.account) case final a?)
            (account: s.account, href: s.href): '${s.name} (${a.name})',
    };
    if (lists.isEmpty) return const SizedBox.shrink();
    final chosen = calendar.taskList;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          'New tasks written in journals go to',
          style: TextStyle(color: context.colors.muted),
        ),
        DropdownButton<TaskList?>(
          key: const ValueKey('calendar-task-list'),
          isExpanded: true,
          value: lists.containsKey(chosen) ? chosen : null,
          items: [
            const DropdownMenuItem(
              value: null,
              child: Text('the first task list'),
            ),
            for (final e in lists.entries)
              DropdownMenuItem(value: e.key, child: Text(e.value)),
          ],
          onChanged: (v) => calendar.taskList = v,
        ),
      ],
    );
  }
}
