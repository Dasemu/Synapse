import 'package:flutter/material.dart';

import '../backend/calendar_backend.dart';
import '../state/app_state.dart';
import '../state/calendar_controller.dart';
import '../theme/theme.dart';
import '../views/calendar_event_dialog.dart';
import 'common.dart';

/// The calendar events of a journal day. Empty until an account is configured.
class CalendarDayEvents extends StatelessWidget {
  const CalendarDayEvents({super.key, required this.day});

  /// `YYYY-MM-DD`
  final String day;

  @override
  Widget build(BuildContext context) {
    final calendar = AppScope.read(context).calendar;
    if (calendar.backend == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: calendar,
      builder: (context, _) {
        if (calendar.accounts.isEmpty) return const SizedBox.shrink();
        return Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final e in calendar.eventsOn(day))
                _EventRow(calendar: calendar, day: day, event: e),
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: TextLink(
                  'Add event',
                  key: ValueKey('calendar-add-$day'),
                  icon: Icons.add_rounded,
                  onTap: () => showCalendarEventDialog(context, day: day),
                  style: const TextStyle(fontSize: 12),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

/// "10:00–10:30", "All day", or the part of a longer event that falls on `day`.
String eventTime(CalendarEventFields f, String day) {
  if (f.allDay) return 'All day';
  String at(String stamp) => stamp.substring(11);
  final from = f.start.startsWith(day) ? at(f.start) : '…';
  final to = f.end.startsWith(day) ? at(f.end) : '…';
  if (from == '…' && to == '…') return 'All day';
  return f.start == f.end ? from : '$from–$to';
}

class _EventRow extends StatelessWidget {
  const _EventRow({
    required this.calendar,
    required this.day,
    required this.event,
  });
  final CalendarController calendar;
  final String day;
  final CalendarEventData event;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final f = event.fields;
    return InkWell(
      onTap: () => showCalendarEventDialog(context, day: day, event: event),
      borderRadius: BorderRadius.circular(6),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 3),
        child: Row(
          children: [
            SizedBox(
              width: 92,
              child: Text(
                eventTime(f, day),
                style: TextStyle(color: colors.muted, fontSize: 12),
              ),
            ),
            Expanded(
              child: Text(
                f.summary.isEmpty ? '(untitled)' : f.summary,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(fontSize: 13),
              ),
            ),
            const SizedBox(width: 8),
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 110),
              child: Text(
                event.calendarName,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(color: colors.faint, fontSize: 11),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
