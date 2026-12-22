import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../theme/theme.dart';
import 'ai_dialogs.dart';

/// Opt-in weekly reminder to turn last week's journals into a note. Nothing is sent until
/// the user asks for the proposal.
class WeeklyReviewCard extends StatelessWidget {
  const WeeklyReviewCard({super.key});

  @override
  Widget build(BuildContext context) {
    final ai = AppScope.read(context).ai;
    return ListenableBuilder(
      listenable: ai,
      builder: (context, _) {
        if (!ai.weekDue) return const SizedBox.shrink();
        final colors = context.colors;
        return Container(
          margin: const EdgeInsets.only(bottom: 24),
          padding: const EdgeInsets.all(14),
          decoration: BoxDecoration(
            border: Border.all(color: colors.line),
            borderRadius: BorderRadius.circular(10),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Consolidate the week of ${ai.lastWeek} into a note?',
                style: TextStyle(color: colors.muted),
              ),
              const SizedBox(height: 8),
              Wrap(
                spacing: 8,
                children: [
                  FilledButton(
                    onPressed: () => consolidateLastWeek(context),
                    child: const Text('Propose a note'),
                  ),
                  TextButton(
                    onPressed: ai.weekHandled,
                    child: const Text('Dismiss'),
                  ),
                ],
              ),
            ],
          ),
        );
      },
    );
  }
}
