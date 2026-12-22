import 'package:flutter/material.dart';

import '../backend/calendar_backend.dart';
import '../state/app_state.dart';
import '../state/calendar_controller.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';

/// Creates an event on `day` (`YYYY-MM-DD`), or edits `event`.
Future<void> showCalendarEventDialog(
  BuildContext context, {
  required String day,
  CalendarEventData? event,
}) async {
  final calendar = AppScope.read(context).calendar;
  final messenger = ScaffoldMessenger.of(context);
  final message = await showDialog<String>(
    context: context,
    builder: (_) => _EventDialog(calendar: calendar, day: day, event: event),
  );
  if (message != null) {
    messenger.showSnackBar(SnackBar(content: Text(message)));
  }
}

/// Wall-clock values are handled as UTC so that day arithmetic ignores DST.
DateTime _parse(String stamp) => DateTime.parse('${stamp}Z');

String _two(int n) => n.toString().padLeft(2, '0');
String _stamp(DateTime t) =>
    '${formatDay(t)}T${_two(t.hour)}:${_two(t.minute)}';

class _EventDialog extends StatefulWidget {
  const _EventDialog({required this.calendar, required this.day, this.event});
  final CalendarController calendar;
  final String day;
  final CalendarEventData? event;

  @override
  State<_EventDialog> createState() => _EventDialogState();
}

class _EventDialogState extends State<_EventDialog> {
  late final _title = TextEditingController(text: widget.event?.fields.summary);
  late final _location = TextEditingController(
    text: widget.event?.fields.location,
  );
  late final _notes = TextEditingController(
    text: widget.event?.fields.description,
  );
  late bool _allDay = widget.event?.fields.allDay ?? false;
  late DateTime _start;

  /// For all-day events the last day (inclusive), otherwise the end.
  late DateTime _end;
  CalendarSourceData? _source;
  bool _series = false;
  bool _busy = false;
  String? _error;

  List<CalendarSourceData> get _sources => [
    for (final s in widget.calendar.sources)
      if (s.events && s.enabled && widget.calendar.account(s.account) != null)
        s,
  ];

  @override
  void initState() {
    super.initState();
    final f = widget.event?.fields;
    if (f == null) {
      _start = _parse('${widget.day}T09:00');
      _end = _start.add(const Duration(hours: 1));
      _source = _sources.firstOrNull;
    } else {
      _start = _parse(f.start);
      _end = _parse(f.end);
      if (f.allDay) _end = _end.subtract(const Duration(days: 1));
    }
  }

  @override
  void dispose() {
    _title.dispose();
    _location.dispose();
    _notes.dispose();
    super.dispose();
  }

  CalendarEventFields _fields() {
    DateTime midnight(DateTime t) => DateTime.utc(t.year, t.month, t.day);
    return CalendarEventFields(
      summary: _title.text,
      start: _stamp(_allDay ? midnight(_start) : _start),
      end: _stamp(_allDay ? midnight(_end).add(const Duration(days: 1)) : _end),
      allDay: _allDay,
      location: _location.text,
      description: _notes.text,
    );
  }

  /// Moving the start keeps the length.
  void _setStart(DateTime t) => setState(() {
    _end = t.add(_end.difference(_start));
    _start = t;
  });

  Future<void> _pickDay(DateTime from, ValueChanged<DateTime> set) async {
    final d = await showDatePicker(
      context: context,
      initialDate: DateTime(from.year, from.month, from.day),
      firstDate: DateTime(1970),
      lastDate: DateTime(2100),
    );
    if (d != null) {
      set(DateTime.utc(d.year, d.month, d.day, from.hour, from.minute));
    }
  }

  Future<void> _pickTime(DateTime from, ValueChanged<DateTime> set) async {
    final t = await showTimePicker(
      context: context,
      initialTime: TimeOfDay(hour: from.hour, minute: from.minute),
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(alwaysUse24HourFormat: true),
        child: child!,
      ),
    );
    if (t != null) {
      set(DateTime.utc(from.year, from.month, from.day, t.hour, t.minute));
    }
  }

  Future<void> _run(Future<String?> Function() action) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final message = await action();
      if (mounted) Navigator.pop(context, message);
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = calendarError(e);
        });
      }
    }
  }

  void _save() {
    final fields = _fields();
    if (_parse(fields.end).isBefore(_parse(fields.start))) {
      setState(() => _error = 'The event ends before it starts.');
      return;
    }
    final event = widget.event;
    _run(() async {
      if (event == null) {
        await widget.calendar.createEvent(
          _source!.account,
          _source!.href,
          fields,
        );
        return null;
      }
      final result = await widget.calendar.updateEvent(
        event,
        fields,
        series: _series,
      );
      return result == CalendarSaveResult.conflict
          ? 'Saved. The event had also changed on the server: that version is '
                'noted in the journal.'
          : null;
    });
  }

  Future<void> _delete() async {
    final event = widget.event!;
    final sure = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(
          _series && event.instance != null
              ? 'Delete every occurrence?'
              : 'Delete this event?',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('calendar-event-delete-confirm'),
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (sure != true || !mounted) return;
    _run(() async {
      final result = await widget.calendar.deleteEvent(event, series: _series);
      return result == CalendarSaveResult.kept
          ? 'Not deleted: the event had changed on the server.'
          : null;
    });
  }

  Widget _when(
    String label,
    String id,
    DateTime value,
    ValueChanged<DateTime> set,
  ) => Wrap(
    crossAxisAlignment: WrapCrossAlignment.center,
    children: [
      SizedBox(width: 48, child: Text(label)),
      TextButton(
        key: ValueKey('calendar-event-$id-day'),
        onPressed: () => _pickDay(value, set),
        child: Text(longDate(formatDay(value))),
      ),
      if (!_allDay)
        TextButton(
          key: ValueKey('calendar-event-$id-time'),
          onPressed: () => _pickTime(value, set),
          child: Text('${_two(value.hour)}:${_two(value.minute)}'),
        ),
    ],
  );

  @override
  Widget build(BuildContext context) {
    final event = widget.event;
    final sources = _sources;
    final accounts = widget.calendar.accounts;
    String label(CalendarSourceData s) => accounts.length > 1
        ? '${s.name} (${widget.calendar.account(s.account)!.name})'
        : s.name;
    return AlertDialog(
      title: Text(event == null ? 'New event' : 'Edit event'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              TextField(
                key: const ValueKey('calendar-event-title'),
                controller: _title,
                autofocus: event == null,
                decoration: const InputDecoration(labelText: 'Title'),
              ),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                controlAffinity: ListTileControlAffinity.leading,
                title: const Text('All day'),
                value: _allDay,
                onChanged: (v) => setState(() => _allDay = v!),
              ),
              _when('From', 'start', _start, _setStart),
              _when('To', 'end', _end, (t) => setState(() => _end = t)),
              TextField(
                key: const ValueKey('calendar-event-location'),
                controller: _location,
                decoration: const InputDecoration(labelText: 'Location'),
              ),
              TextField(
                key: const ValueKey('calendar-event-notes'),
                controller: _notes,
                minLines: 1,
                maxLines: 5,
                decoration: const InputDecoration(labelText: 'Description'),
              ),
              const SizedBox(height: 12),
              if (event == null && sources.isEmpty)
                const Text(
                  'No calendar available yet. Sync an account with a calendar '
                  'first.',
                )
              else if (event == null)
                DropdownButton<CalendarSourceData>(
                  isExpanded: true,
                  value: _source,
                  items: [
                    for (final s in sources)
                      DropdownMenuItem(value: s, child: Text(label(s))),
                  ],
                  onChanged: (s) => setState(() => _source = s),
                )
              else ...[
                Text(
                  event.calendarName,
                  style: TextStyle(color: context.colors.muted),
                ),
                if (event.instance != null) ...[
                  const SizedBox(height: 8),
                  SegmentedButton<bool>(
                    segments: const [
                      ButtonSegment(value: false, label: Text('This event')),
                      ButtonSegment(value: true, label: Text('All events')),
                    ],
                    selected: {_series},
                    onSelectionChanged: (s) =>
                        setState(() => _series = s.first),
                  ),
                ],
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
        if (event != null)
          TextButton(
            key: const ValueKey('calendar-event-delete'),
            onPressed: _busy ? null : _delete,
            child: const Text('Delete'),
          ),
        TextButton(
          onPressed: _busy ? null : () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('calendar-event-save'),
          onPressed: _busy || (event == null && _source == null) ? null : _save,
          child: _busy
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Text('Save'),
        ),
      ],
    );
  }
}
