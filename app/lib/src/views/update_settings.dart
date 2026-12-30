import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/update_banner.dart';

/// Updates section of the settings view.
class UpdateSettings extends StatelessWidget {
  const UpdateSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final updates = AppScope.read(context).updates;
    if (AppScope.read(context).backend.services.updates == null) {
      return const SizedBox.shrink();
    }
    final muted = TextStyle(fontSize: 13, color: context.colors.muted);
    return ListenableBuilder(
      listenable: updates,
      builder: (context, _) => Padding(
        padding: const EdgeInsets.only(top: 36),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('Updates', style: Theme.of(context).textTheme.headlineSmall),
            const SizedBox(height: 12),
            if (!updates.supported)
              Text('Development build: it is not updated.', style: muted)
            else ...[
              Text('Version ${updates.currentVersion}', style: muted),
              SwitchListTile(
                key: const ValueKey('update-auto'),
                contentPadding: EdgeInsets.zero,
                title: const Text('Check for updates automatically'),
                subtitle: Text(
                  'Asks GitHub for the latest release, at start and once a day.',
                  style: muted,
                ),
                value: updates.automatic,
                onChanged: updates.setAutomatic,
              ),
              OutlinedButton(
                key: const ValueKey('update-check'),
                onPressed: updates.checking || updates.installing
                    ? null
                    : updates.check,
                child: Text(updates.checking ? 'Checking…' : 'Check now'),
              ),
              const SizedBox(height: 10),
              if (updates.available != null)
                UpdateOffer(updates)
              else if (updates.message case final message?)
                Text(
                  message,
                  style: updates.failed
                      ? muted.copyWith(
                          color: Theme.of(context).colorScheme.error,
                        )
                      : muted,
                ),
            ],
          ],
        ),
      ),
    );
  }
}
