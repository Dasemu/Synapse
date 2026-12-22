import 'package:synapse/src/backend/editing_backend.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/state/outline_ops.dart';

import 'memory_backend.dart';

class _Snapshot {
  _Snapshot(MemoryBackend b)
    : pages = Map.of(b.pages),
      outlines = {
        for (final e in b.outlines.entries)
          e.key: [for (final n in e.value) n.copy()],
      };
  final Map<String, PageDto> pages;
  final Map<String, List<OutlineNode>> outlines;

  static String _text(List<OutlineNode>? l) =>
      '${l?.map((n) => '${n.id}|$n').toList()}';

  /// Pages whose outline differs from `o`.
  List<String> changed(_Snapshot o) => [
    for (final id in {...outlines.keys, ...o.outlines.keys})
      if (_text(outlines[id]) != _text(o.outlines[id])) id,
  ];

  bool samePages(_Snapshot o) =>
      pages.length == o.pages.length &&
      pages.entries.every((e) => o.pages[e.key] == e.value);
}

/// [EditingBackend] over a [MemoryBackend]: one undo step per write-queue task, kept as whole
/// snapshots (the real rules are tested in Rust).
class FakeEditing implements EditingBackend {
  FakeEditing(this.b) {
    b.services.editing = this;
  }

  final MemoryBackend b;
  final _undo = <_Snapshot>[];
  final _redo = <_Snapshot>[];
  _Snapshot? _before;

  /// The next undo or redo answers "changed elsewhere".
  bool conflict = false;

  final templateList = <TemplateDto>[];

  /// Blocks each template inserts, by template id.
  final templateBlocks = <String, List<String>>{};
  final templatePages = <String>{};
  String? journalTemplate;
  final annotationList = <String, ImageAnnotation>{};

  int get steps => _undo.length;

  @override
  Future<void> beginStep() async => _before = _Snapshot(b);

  @override
  Future<UndoAvailable> endStep() async {
    final before = _before;
    _before = null;
    if (before != null) {
      final now = _Snapshot(b);
      if (now.changed(before).isNotEmpty || !now.samePages(before)) {
        _undo.add(before);
        _redo.clear();
      }
    }
    return _available;
  }

  UndoAvailable get _available =>
      UndoAvailable(undo: _undo.isNotEmpty, redo: _redo.isNotEmpty);

  UndoReport _step(List<_Snapshot> from, List<_Snapshot> to) {
    _before = null;
    if (from.isEmpty || conflict) {
      final status = from.isEmpty ? UndoStatus.nothing : UndoStatus.conflict;
      if (from.isNotEmpty) from.removeLast();
      conflict = false;
      return UndoReport(
        status: status,
        deleted: const [],
        blocksOnly: false,
        available: _available,
      );
    }
    final now = _Snapshot(b);
    final target = from.removeLast();
    to.add(now);
    b.pages
      ..clear()
      ..addAll(target.pages);
    b.outlines
      ..clear()
      ..addAll(target.outlines);
    final pages = target.changed(now).where(b.pages.containsKey);
    final page = pages.isEmpty ? null : pages.first;
    final old = {
      for (final n in now.outlines[page] ?? <OutlineNode>[]) n.id: '$n',
    };
    return UndoReport(
      status: UndoStatus.done,
      pageId: page,
      blockId: page == null
          ? null
          : b.outlines[page]!
                .where((n) => old[n.id] != '$n')
                .map((n) => n.id)
                .firstOrNull,
      deleted: [
        for (final id in now.pages.keys)
          if (!target.pages.containsKey(id)) id,
      ],
      blocksOnly: target.samePages(now),
      available: _available,
    );
  }

  @override
  Future<UndoReport> undo() async => _step(_undo, _redo);
  @override
  Future<UndoReport> redo() async => _step(_redo, _undo);

  @override
  Future<List<TemplateDto>> templates() async => [
    for (final t in templateList)
      TemplateDto(
        id: t.id,
        name: t.name,
        source: t.source,
        pageId: t.pageId,
        pageTitle: t.pageTitle,
        journal: t.id == journalTemplate,
      ),
  ];

  @override
  Future<String?> insertTemplate(String templateId, String blockId) async {
    final page = b.outlines.entries
        .firstWhere((e) => e.value.any((n) => n.id == blockId))
        .key;
    final empty = b.outlines[page]!
        .firstWhere((n) => n.id == blockId)
        .content
        .isEmpty;
    String? first;
    var after = blockId;
    for (final text in templateBlocks[templateId]!) {
      final n = await b.insertBlock(
        page,
        Place(kind: PlaceKind.after, anchor: after),
        text,
      );
      after = n.id;
      first ??= n.id;
    }
    if (empty) await b.deleteBlock(blockId);
    return first;
  }

  @override
  Future<bool> isTemplate(String pageId) async =>
      templatePages.contains(pageId);

  @override
  Future<void> setPageTemplate(String pageId, bool on) async =>
      on ? templatePages.add(pageId) : templatePages.remove(pageId);

  @override
  Future<void> setJournalTemplate(String? pageId) async =>
      journalTemplate = pageId;

  @override
  Future<List<ImageAnnotation>> pageAnnotations(String pageId) async => [
    for (final n in b.outlines[pageId]!)
      if (annotationList[n.id] case final a?)
        ImageAnnotation(
          blockId: a.blockId,
          imageBlockId: a.imageBlockId,
          image: a.image,
          region: a.region,
          note: n.content,
        ),
  ];

  @override
  Future<ImageAnnotation> addAnnotation(
    String blockId,
    String image,
    ImageRegion region,
    String note,
  ) async {
    final page = b.outlines.entries
        .firstWhere((e) => e.value.any((n) => n.id == blockId))
        .key;
    final n = await b.insertBlock(
      page,
      Place(kind: PlaceKind.lastChildOf, anchor: blockId),
      note,
    );
    return annotationList[n.id] = ImageAnnotation(
      blockId: n.id,
      imageBlockId: blockId,
      image: image,
      region: region,
      note: note,
    );
  }
}
