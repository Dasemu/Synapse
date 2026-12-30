import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../state/update_controller.dart';
import '../theme/theme.dart';

/// Offers a new release under the top bar, until it is installed or put off.
class UpdateBanner extends StatelessWidget {
  const UpdateBanner({super.key});

  @override
  Widget build(BuildContext context) {
    final updates = AppScope.read(context).updates;
    return ListenableBuilder(
      listenable: updates,
      builder: (context, _) {
        if (!updates.announce) return const SizedBox.shrink();
        return Container(
          key: const ValueKey('update-banner'),
          width: double.infinity,
          margin: const EdgeInsets.fromLTRB(12, 4, 12, 4),
          padding: const EdgeInsets.fromLTRB(14, 6, 6, 6),
          decoration: BoxDecoration(
            color: context.colors.surface,
            border: Border.all(color: context.colors.line),
            borderRadius: BorderRadius.circular(8),
          ),
          child: UpdateOffer(updates, dismissible: true),
        );
      },
    );
  }
}

/// The new version, what can be done about it and how that goes.
class UpdateOffer extends StatelessWidget {
  const UpdateOffer(this.updates, {super.key, this.dismissible = false});

  final UpdateController updates;
  final bool dismissible;

  @override
  Widget build(BuildContext context) {
    final update = updates.available!;
    final muted = TextStyle(fontSize: 13, color: context.colors.muted);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 8,
          runSpacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Text(
              'Synapse ${update.version} is available.',
              style: TextStyle(fontSize: 14, color: context.colors.ink),
            ),
            if (update.installable)
              FilledButton(
                key: const ValueKey('update-install'),
                onPressed: updates.installing ? null : updates.install,
                child: const Text('Update'),
              ),
            // Also the way out if installing it from here fails.
            if (!update.installable || updates.failed)
              OutlinedButton(
                key: const ValueKey('update-page'),
                onPressed: updates.openPage,
                child: const Text('Download'),
              ),
            if (dismissible && !updates.installing)
              TextButton(
                key: const ValueKey('update-later'),
                onPressed: updates.dismiss,
                child: const Text('Later'),
              ),
          ],
        ),
        if (!update.installable)
          Text(
            'This installation cannot update itself: download it from the '
            'release page.',
            style: muted,
          ),
        if (updates.installing) ...[
          const SizedBox(height: 6),
          LinearProgressIndicator(
            value: updates.progress < 1 ? updates.progress : null,
          ),
        ],
        if (updates.message case final message?)
          Text(
            message,
            style: updates.failed
                ? muted.copyWith(color: Theme.of(context).colorScheme.error)
                : muted,
          ),
      ],
    );
  }
}
