import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/gestures.dart' show DragStartBehavior;
import 'package:flutter/material.dart';

import '../backend/editing_backend.dart';
import '../state/app_state.dart';
import '../state/outline_controller.dart';
import '../state/outline_ops.dart';
import '../theme/theme.dart';
import '../widgets/pickers.dart' show errorText;

/// The picture behind a Markdown image address; null when it is not available here.
ImageProvider? imageFor(AppState app, String src) {
  if (src.startsWith('asset://')) {
    final path = app.backend.assetPath(src.substring(8));
    return path == null ? null : FileImage(File(path));
  }
  if (src.startsWith('http://') || src.startsWith('https://')) {
    return NetworkImage(src);
  }
  return null;
}

/// Opens the image `src` of block `node` full screen, optionally on one of its annotations.
/// Does nothing when the image is missing.
Future<void> openImageViewer(
  BuildContext context, {
  required OutlineController controller,
  required OutlineNode node,
  required String src,
  String? annotationId,
}) async {
  final app = AppScope.read(context);
  final image = imageFor(app, src);
  if (image == null) return;
  controller.flushAll();
  final edit = await Navigator.of(context).push<bool>(
    MaterialPageRoute(
      fullscreenDialog: true,
      builder: (_) => ImageViewer(
        app: app,
        controller: controller,
        node: node,
        src: src,
        image: image,
        annotationId: annotationId,
      ),
    ),
  );
  if (edit == true) controller.focus(node.id);
}

/// An image with its annotations: rectangles with a note, each one a child block of the
/// image's block. Pops `true` to edit the block's text.
class ImageViewer extends StatefulWidget {
  const ImageViewer({
    super.key,
    required this.app,
    required this.controller,
    required this.node,
    required this.src,
    required this.image,
    this.annotationId,
  });

  final AppState app;
  final OutlineController controller;
  final OutlineNode node;
  final String src;
  final ImageProvider image;
  final String? annotationId;

  @override
  State<ImageViewer> createState() => _ImageViewerState();
}

class _ImageViewerState extends State<ImageViewer> {
  final _note = TextEditingController();
  late final ImageStream _stream;
  late final ImageStreamListener _listener;
  Size? _size;
  String? _error;

  bool _drawing = false;
  Offset? _from;

  /// Region just drawn (or being drawn), in fractions of the image.
  Rect? _draft;
  String? _selected;
  bool _busy = false;

  OutlineController get c => widget.controller;
  EditingBackend? get _editing => widget.app.backend.services.editing;

  List<ImageAnnotation> get _annotations => [
    for (final a in c.annotations.values)
      if (a.imageBlockId == widget.node.id && a.image == widget.src) a,
  ];

  @override
  void initState() {
    super.initState();
    _selected = widget.annotationId;
    _note.text = _noteOf(_selected);
    c.addListener(_changed);
    _listener = ImageStreamListener(
      (info, _) {
        final size = Size(
          info.image.width.toDouble(),
          info.image.height.toDouble(),
        );
        info.dispose();
        if (mounted) setState(() => _size = size);
      },
      onError: (e, _) {
        if (mounted) setState(() => _error = 'Could not open the image');
      },
    );
    _stream = widget.image.resolve(ImageConfiguration.empty)
      ..addListener(_listener);
  }

  @override
  void dispose() {
    _stream.removeListener(_listener);
    c.removeListener(_changed);
    _note.dispose();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// The note as the outline has it (the block may have been edited since).
  String _noteOf(String? id) =>
      id == null ? '' : c.byId(id)?.content ?? c.annotations[id]?.note ?? '';

  void _select(String? id) => setState(() {
    _selected = id;
    _draft = null;
    _note.text = _noteOf(id);
  });

  Offset _fraction(Offset local, Size box) => Offset(
    (local.dx / box.width).clamp(0.0, 1.0),
    (local.dy / box.height).clamp(0.0, 1.0),
  );

  static Rect _rect(ImageRegion r) =>
      Rect.fromLTWH(r.x, r.y, r.width, r.height);

  void _tap(Offset at) {
    // The smallest region under the finger: nested ones stay reachable.
    final hit = _annotations.where((a) => _rect(a.region).contains(at)).toList()
      ..sort(
        (a, b) => (a.region.width * a.region.height).compareTo(
          b.region.width * b.region.height,
        ),
      );
    _select(hit.firstOrNull?.blockId);
  }

  void _drawn(Size box) {
    _from = null;
    final d = _draft;
    if (d == null) return;
    // A stray tap is not a region.
    if (d.width * box.width < 8 || d.height * box.height < 8) {
      setState(() => _draft = null);
      return;
    }
    setState(() => _drawing = false);
  }

  Future<void> _write(Future<void> Function() op) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await op();
      if (mounted) setState(() => _error = null);
    } catch (e) {
      if (mounted) setState(() => _error = errorText(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _save() => _write(() async {
    final text = _note.text.trim();
    final draft = _draft;
    if (draft != null) {
      final a = await widget.app.queue.run(
        () => _editing!.addAnnotation(
          widget.node.id,
          widget.src,
          ImageRegion(
            x: draft.left,
            y: draft.top,
            width: draft.width,
            height: draft.height,
          ),
          text,
        ),
        report: false,
      );
      await c.refresh();
      if (mounted) _select(a.blockId);
      return;
    }
    final n = _selected == null ? null : c.byId(_selected!);
    if (n == null) throw Exception('This note no longer exists');
    c.replaceText(n, text);
    await widget.app.queue.idle;
  });

  Future<void> _delete() => _write(() async {
    final n = _selected == null ? null : c.byId(_selected!);
    if (n == null) return;
    c.delete(n);
    await widget.app.queue.idle;
    await c.refresh();
    if (mounted) _select(null);
  });

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final size = _size;
    final open = _draft != null && _from == null || _selected != null;
    return Scaffold(
      backgroundColor: colors.paper,
      appBar: AppBar(
        backgroundColor: colors.surface,
        title: Text(
          _drawing ? 'Drag over the image' : 'Image',
          style: const TextStyle(fontSize: 16),
        ),
        actions: [
          IconButton(
            key: const ValueKey('annotation-draw'),
            tooltip: _drawing ? 'Stop drawing' : 'Add a note on a region',
            isSelected: _drawing,
            color: _drawing ? colors.accent : colors.muted,
            icon: const Icon(Icons.highlight_alt_rounded),
            onPressed: size == null || _editing == null
                ? null
                : () => setState(() {
                    _drawing = !_drawing;
                    _selected = null;
                    _draft = null;
                    _note.clear();
                  }),
          ),
          IconButton(
            key: const ValueKey('image-edit-block'),
            tooltip: 'Edit the block text',
            color: colors.muted,
            icon: const Icon(Icons.edit_outlined),
            onPressed: () => Navigator.pop(context, true),
          ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            Expanded(
              child: size == null
                  ? Center(
                      child: _error == null
                          ? const CircularProgressIndicator(strokeWidth: 2)
                          : Text(_error!),
                    )
                  : InteractiveViewer(
                      panEnabled: !_drawing,
                      scaleEnabled: !_drawing,
                      maxScale: 8,
                      child: Center(
                        child: AspectRatio(
                          aspectRatio: size.width / math.max(1, size.height),
                          child: _picture(colors),
                        ),
                      ),
                    ),
            ),
            if (open) _panel(colors),
          ],
        ),
      ),
    );
  }

  Widget _picture(SynapseColors colors) => LayoutBuilder(
    builder: (context, box) {
      final size = box.biggest;
      return GestureDetector(
        key: const ValueKey('annotated-image'),
        behavior: HitTestBehavior.opaque,
        // The rectangle starts where the finger went down, not where the drag was noticed.
        dragStartBehavior: DragStartBehavior.down,
        onTapUp: _drawing
            ? null
            : (d) => _tap(_fraction(d.localPosition, size)),
        onPanStart: _drawing
            ? (d) => _from = _fraction(d.localPosition, size)
            : null,
        onPanUpdate: _drawing
            ? (d) => setState(
                () => _draft = Rect.fromPoints(
                  _from!,
                  _fraction(d.localPosition, size),
                ),
              )
            : null,
        onPanEnd: _drawing ? (_) => _drawn(size) : null,
        child: Stack(
          fit: StackFit.expand,
          children: [
            Image(image: widget.image, fit: BoxFit.fill),
            CustomPaint(
              painter: _RegionsPainter(
                regions: {
                  for (final a in _annotations) a.blockId: _rect(a.region),
                },
                selected: _selected,
                draft: _draft,
                color: colors.accent,
              ),
            ),
          ],
        ),
      );
    },
  );

  Widget _panel(SynapseColors colors) => Container(
    padding: const EdgeInsets.fromLTRB(16, 12, 8, 12),
    decoration: BoxDecoration(
      color: colors.surface,
      border: Border(top: BorderSide(color: colors.line)),
    ),
    child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TextField(
          key: const ValueKey('annotation-note'),
          controller: _note,
          minLines: 1,
          maxLines: 4,
          decoration: const InputDecoration(
            hintText: 'Note about this region',
            isDense: true,
          ),
        ),
        if (_error != null)
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Text(
              _error!,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ),
        const SizedBox(height: 6),
        OverflowBar(
          alignment: MainAxisAlignment.end,
          children: [
            if (_draft == null)
              TextButton(
                key: const ValueKey('annotation-delete'),
                onPressed: _busy ? null : _delete,
                child: const Text('Delete'),
              ),
            TextButton(
              onPressed: _busy ? null : () => _select(null),
              child: Text(_draft == null ? 'Close' : 'Cancel'),
            ),
            FilledButton(
              key: const ValueKey('annotation-save'),
              onPressed: _busy ? null : _save,
              child: const Text('Save'),
            ),
          ],
        ),
      ],
    ),
  );
}

class _RegionsPainter extends CustomPainter {
  _RegionsPainter({
    required this.regions,
    required this.selected,
    required this.draft,
    required this.color,
  });

  final Map<String, Rect> regions;
  final String? selected;
  final Rect? draft;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    void draw(Rect r, {required bool strong}) {
      final rect = Rect.fromLTRB(
        r.left * size.width,
        r.top * size.height,
        r.right * size.width,
        r.bottom * size.height,
      );
      canvas.drawRect(rect, Paint()..color = color.withAlpha(strong ? 60 : 24));
      canvas.drawRect(
        rect,
        Paint()
          ..color = color
          ..style = PaintingStyle.stroke
          ..strokeWidth = strong ? 3 : 1.5,
      );
    }

    for (final e in regions.entries) {
      if (e.key != selected) draw(e.value, strong: false);
    }
    final current = draft ?? regions[selected];
    if (current != null) draw(current, strong: true);
  }

  @override
  bool shouldRepaint(_RegionsPainter old) => true;
}
