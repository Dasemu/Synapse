import 'dart:async';

import 'package:synapse/src/backend/importer_backend.dart';

/// Scripted [ImporterBackend]: the test drives the event stream.
class FakeImporter implements ImporterBackend {
  final events = StreamController<ImportEvent>();
  final runs = <(String, bool, bool)>[];
  bool cancelled = false;

  @override
  Future<ImportPreviewData> preview(String dir) async {
    if (dir == '/empty') throw Exception('not a Logseq graph');
    return const ImportPreviewData(
      pages: 3,
      journals: 1,
      whiteboards: 0,
      drawings: 0,
      assets: 2,
      assetBytes: 2048,
      markdownFiles: 3,
      orgFiles: 1,
      warnings: ['pages/x.txt: unsupported file type, skipped'],
    );
  }

  @override
  Stream<ImportEvent> run(
    String dir, {
    required bool skipExisting,
    required bool keepLegacy,
  }) {
    runs.add((dir, skipExisting, keepLegacy));
    return events.stream;
  }

  @override
  void cancel() => cancelled = true;
}
