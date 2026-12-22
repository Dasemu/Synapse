import 'package:file_selector/file_selector.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import '../state/app_state.dart';
import '../theme/theme.dart';
import 'import_wizard.dart';

/// Picks the folder of a Logseq graph; replaced in tests.
Future<String?> Function() pickImportFolder = () =>
    getDirectoryPath(confirmButtonText: 'Choose');

/// Importer section of the settings view.
class ImporterSettings extends StatelessWidget {
  const ImporterSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final importer = AppScope.read(context).importer;
    if (importer.backend == null) return const SizedBox.shrink();
    final muted = TextStyle(color: context.colors.muted);
    // Android only gives apps a folder through its own document API, not as a path the
    // importer can read.
    final android = defaultTargetPlatform == TargetPlatform.android;
    return Padding(
      padding: const EdgeInsets.only(bottom: 36),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('Import', style: Theme.of(context).textTheme.headlineSmall),
          const SizedBox(height: 4),
          Text(
            'Bring a Logseq graph into this one: pages, journals, assets, org files, '
            'whiteboards and drawings. The Logseq folder is only read.',
            style: muted,
          ),
          const SizedBox(height: 12),
          if (android)
            Text(
              'Not available on Android, which does not let Synapse read a folder of '
              'notes. Import on a Linux or Windows computer.',
              key: const ValueKey('import-unavailable'),
              style: muted,
            )
          else
            FilledButton.tonalIcon(
              key: const ValueKey('import-logseq'),
              onPressed: () => _start(context),
              icon: const Icon(Icons.drive_folder_upload_outlined, size: 18),
              label: const Text('Import from Logseq'),
            ),
        ],
      ),
    );
  }

  static Future<void> _start(BuildContext context) async {
    final importer = AppScope.read(context).importer;
    final messenger = ScaffoldMessenger.of(context);
    void fail(String message, Object e) =>
        messenger.showSnackBar(SnackBar(content: Text('$message: $e')));
    final String? dir;
    try {
      dir = await pickImportFolder();
    } catch (e) {
      fail('Could not open the folder', e);
      return;
    }
    if (dir == null) return;
    try {
      final preview = await importer.backend!.preview(dir);
      if (!context.mounted) return;
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (_) =>
            ImportWizard(importer: importer, dir: dir!, preview: preview),
      );
    } catch (e) {
      fail('Could not read the folder', e);
    }
  }
}
