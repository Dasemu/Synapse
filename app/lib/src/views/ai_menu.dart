import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../state/outline_ops.dart';
import 'ai_dialogs.dart';

/// The AI actions of a block, opened from its bullet (right click or long press).
Future<void> showBlockAiMenu(
  BuildContext context,
  Offset position,
  String pageId,
  OutlineNode node,
) async {
  final app = AppScope.read(context);
  if (app.ai.backend == null) return;
  // The row may be rebuilt while the menu is open: keep a context that stays.
  final host = Navigator.of(context, rootNavigator: true).context;
  final size = MediaQuery.sizeOf(context);
  final choice = await showMenu<String>(
    context: context,
    position: RelativeRect.fromLTRB(
      position.dx,
      position.dy,
      size.width - position.dx,
      size.height - position.dy,
    ),
    items: [
      const PopupMenuItem(value: 'tasks', child: Text('Extract tasks…')),
      const PopupMenuItem(value: 'rewrite', child: Text('Rewrite with AI…')),
      if (app.ai.canIndex)
        const PopupMenuItem(
          value: 'related',
          child: Text('Link related pages…'),
        ),
    ],
  );
  if (choice == null || !host.mounted) return;
  // A block just typed gets its real id once its insert has run.
  await app.ai.flushEdits();
  if (!host.mounted) return;
  switch (choice) {
    case 'tasks':
      await extractTasksFrom(host, node.id);
    case 'rewrite':
      await rewriteBlockWithAi(host, node.id);
    case 'related':
      await linkRelatedPages(host, pageId, node.id);
  }
}
