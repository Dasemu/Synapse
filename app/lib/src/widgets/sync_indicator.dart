import 'package:flutter/material.dart';

import '../backend/sync_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../views/sync_settings.dart';

/// Top-bar icon with the sync state, shown while sync is enabled.
class SyncIndicator extends StatelessWidget {
  const SyncIndicator({super.key});

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    final sync = app.sync;
    return ListenableBuilder(
      listenable: sync,
      builder: (context, _) {
        if (sync.backend == null || !sync.enabled) {
          return const SizedBox.shrink();
        }
        final s = sync.snapshot;
        final failed =
            s == null ||
            s.phase == SyncPhase.error ||
            s.message != null ||
            s.readOnly;
        final icon = switch (s?.phase) {
          SyncPhase.offline => Icons.cloud_off_outlined,
          SyncPhase.syncing => Icons.cloud_sync_outlined,
          _ when failed => Icons.sync_problem_rounded,
          _ when s.pendingOps > 0 => Icons.cloud_upload_outlined,
          _ => Icons.cloud_done_outlined,
        };
        return Tooltip(
          key: const ValueKey('sync-indicator'),
          message: 'Sync: ${s == null ? 'not connected' : syncStatusLabel(s)}',
          child: Padding(
            padding: const EdgeInsets.all(11),
            child: Icon(
              icon,
              size: 18,
              color: failed
                  ? Theme.of(context).colorScheme.error
                  : context.colors.muted,
            ),
          ),
        );
      },
    );
  }
}
