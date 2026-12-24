import '../rust/api/annotations.dart';
import '../rust/api/graph.dart';
import '../rust/api/templates.dart';
import '../rust/api/undo.dart';

export '../rust/api/annotations.dart' show ImageAnnotation, ImageRegion;
export '../rust/api/templates.dart' show TemplateDto, TemplateSource;
export '../rust/api/undo.dart';

/// Editing extras of the outline: undo history, templates and image annotations. Null in
/// [GraphServices] hides them.
abstract class EditingBackend {
  /// Reverts (or re-applies) the last step of this device's own edits by writing new ops.
  Future<UndoReport> undo();
  Future<UndoReport> redo();

  /// Everything written between the two calls is one undo step.
  Future<void> beginStep();
  Future<UndoAvailable> endStep();

  Future<List<TemplateDto>> templates();

  /// Copies a template after a block (in its place when empty); returns the first new block.
  Future<String?> insertTemplate(String templateId, String blockId);
  Future<bool> isTemplate(String pageId);
  Future<void> setPageTemplate(String pageId, bool on);

  /// The page new journals start from; null for none.
  Future<void> setJournalTemplate(String? pageId);

  Future<List<ImageAnnotation>> pageAnnotations(String pageId);
  Future<ImageAnnotation> addAnnotation(
    String blockId,
    String image,
    ImageRegion region,
    String note,
  );
}

class FfiEditingBackend implements EditingBackend {
  FfiEditingBackend(this._g);
  final SynapseGraph _g;

  @override
  Future<UndoReport> undo() => _g.undo();
  @override
  Future<UndoReport> redo() => _g.redo();
  @override
  Future<void> beginStep() => _g.undoGroupBegin();
  @override
  Future<UndoAvailable> endStep() => _g.undoGroupEnd();
  @override
  Future<List<TemplateDto>> templates() => _g.templates();
  @override
  Future<String?> insertTemplate(String templateId, String blockId) =>
      _g.insertTemplate(templateId: templateId, blockId: blockId);
  @override
  Future<bool> isTemplate(String pageId) => _g.isTemplate(pageId: pageId);
  @override
  Future<void> setPageTemplate(String pageId, bool on) =>
      _g.setPageTemplate(pageId: pageId, on_: on);
  @override
  Future<void> setJournalTemplate(String? pageId) =>
      _g.setJournalTemplate(pageId: pageId);
  @override
  Future<List<ImageAnnotation>> pageAnnotations(String pageId) =>
      _g.pageAnnotations(pageId: pageId);
  @override
  Future<ImageAnnotation> addAnnotation(
    String blockId,
    String image,
    ImageRegion region,
    String note,
  ) => _g.addAnnotation(
    blockId: blockId,
    image: image,
    region: region,
    note: note,
  );
}

EditingBackend? openEditingBackend(SynapseGraph graph) =>
    FfiEditingBackend(graph);
