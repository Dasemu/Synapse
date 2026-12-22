import 'package:flutter/foundation.dart';

import '../backend/importer_backend.dart';
import 'app_service.dart';

/// Logseq import: state and background work behind the UI.
class ImporterController extends AppService {
  ImporterController(super.app);

  ImporterBackend? get backend => app.backend.services.importer;

  /// Latest progress of the running import.
  final progress = ValueNotifier<ImportEvent?>(null);

  /// Hook run right before an import writes anything, meant for a history snapshot. If it
  /// throws, nothing is imported.
  Future<void> Function()? beforeImport;

  /// Runs the import as one task of the write queue, so writes made meanwhile wait for it
  /// and keep their order, then reloads the views. Returns the last event.
  Future<ImportEvent> run(
    String dir, {
    required bool skipExisting,
    required bool keepLegacy,
  }) async {
    progress.value = null;
    final result = await app.queue.run(() async {
      try {
        await beforeImport?.call();
        ImportEvent? last;
        await for (final e in backend!.run(
          dir,
          skipExisting: skipExisting,
          keepLegacy: keepLegacy,
        )) {
          progress.value = last = e;
        }
        return last ?? _failed('The import stopped without a result.');
      } catch (e) {
        return _failed('$e');
      }
    });
    app.reload();
    return result;
  }

  void cancel() => backend?.cancel();

  static ImportEvent _failed(String error) =>
      ImportEvent(phase: '', done: 0, total: 0, error: error, cancelled: false);

  @override
  void dispose() {
    progress.dispose();
    super.dispose();
  }
}
