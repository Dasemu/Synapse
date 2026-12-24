import '../rust/api/graph.dart';
import '../rust/api/importer.dart';

export '../rust/api/importer.dart'
    show ImportEvent, ImportPreviewData, ImportReportData;

/// Logseq import (`synapse-import`). Null in [GraphServices] when unavailable.
abstract class ImporterBackend {
  /// Counts what is in the Logseq graph at [dir]; writes nothing.
  Future<ImportPreviewData> preview(String dir);

  /// Imports [dir]. The last event carries the report, the error or the cancellation.
  Stream<ImportEvent> run(
    String dir, {
    required bool skipExisting,
    required bool keepLegacy,
  });

  /// Stops the running import and rolls it back.
  void cancel();
}

ImporterBackend? openImporterBackend(SynapseGraph graph) =>
    _FfiImporter(ImportService.open(graph: graph));

class _FfiImporter implements ImporterBackend {
  _FfiImporter(this._service);

  final ImportService _service;

  @override
  Future<ImportPreviewData> preview(String dir) => _service.preview(dir: dir);

  @override
  Stream<ImportEvent> run(
    String dir, {
    required bool skipExisting,
    required bool keepLegacy,
  }) => _service.run(
    dir: dir,
    skipExisting: skipExisting,
    keepLegacy: keepLegacy,
  );

  @override
  void cancel() => _service.cancel();
}
