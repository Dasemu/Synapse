import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../backend/editing_backend.dart';
import 'app_service.dart';
import 'app_state.dart';
import 'keymap.dart';
import 'outline_controller.dart';

/// Undo and redo of the user's own edits. The history lives in the core; this keeps the
/// screen in step with it: pending text is saved first, then the step runs through the write
/// queue and the outlines on screen (or the page it affected) are refreshed.
class UndoController extends AppService {
  UndoController(super.app) {
    final editing = backend;
    if (editing == null) return;
    app.queue.onBefore = editing.beginStep;
    app.queue.onAfter = () async => _setAvailable(await editing.endStep());
  }

  EditingBackend? get backend => app.backend.services.editing;

  bool _canUndo = false;
  bool _canRedo = false;
  bool _disposed = false;

  bool get canUndo => _canUndo;
  bool get canRedo => _canRedo;

  void _setAvailable(UndoAvailable a) {
    if (_disposed || (a.undo == _canUndo && a.redo == _canRedo)) return;
    _canUndo = a.undo;
    _canRedo = a.redo;
    notifyListeners();
  }

  /// Keyboard entry point. A text field other than a block (a title, a filter) keeps its own
  /// undo.
  KeyEventResult onKey(KeyEvent e) {
    if (backend == null || (e is! KeyDownEvent && e is! KeyRepeatEvent)) {
      return KeyEventResult.ignored;
    }
    final kb = HardwareKeyboard.instance;
    final combo = Combo(
      e.logicalKey,
      ctrl: kb.isControlPressed || kb.isMetaPressed,
      shift: kb.isShiftPressed,
      alt: kb.isAltPressed,
    );
    final step = stepFor(combo);
    if (step == null) return KeyEventResult.ignored;
    final field = FocusManager.instance.primaryFocus?.context
        ?.findAncestorWidgetOfExactType<EditableText>();
    if (field != null && _editor == null) return KeyEventResult.ignored;
    step().ignore();
    return KeyEventResult.handled;
  }

  /// [undo] or [redo] if `combo` asks for it.
  Future<void> Function()? stepFor(Combo combo) {
    if (backend == null) return null;
    final bound = app.keymap.actionFor(combo);
    if (bound == AppAction.undo) return undo;
    // Ctrl+Y redoes too, unless it was given to something else.
    const ctrlY = Combo(LogicalKeyboardKey.keyY, ctrl: true);
    return bound == AppAction.redo || (bound == null && combo == ctrlY)
        ? redo
        : null;
  }

  /// The outline being edited, if any.
  OutlineController? get _editor {
    for (final o in app.queue.outlines) {
      if (o.focusedId != null) return o;
    }
    return null;
  }

  Future<void> undo() => _run('undo', (b) => b.undo());
  Future<void> redo() => _run('redo', (b) => b.redo());

  Future<void> _run(
    String verb,
    Future<UndoReport> Function(EditingBackend) step,
  ) async {
    final editing = backend;
    if (editing == null) return;
    for (final o in app.queue.outlines.toList()) {
      o.flushAll();
    }
    final UndoReport r;
    try {
      r = await app.queue.run(() => step(editing));
    } catch (_) {
      return; // reported by the queue
    }
    if (_disposed) return;
    _setAvailable(r.available);
    switch (r.status) {
      case UndoStatus.nothing:
        return;
      case UndoStatus.conflict:
        app.showNotice("Can't $verb: it was changed elsewhere since");
        return;
      case UndoStatus.done:
        await _show(r);
    }
  }

  Future<void> _show(UndoReport r) async {
    final block = r.blockId;
    if (block != null) app.refs.invalidate(block);
    if (r.deleted.isNotEmpty) app.pagesDeleted(r.deleted);
    final page = r.pageId;
    final shown = page == null
        ? null
        : app.queue.outlines.where((o) => o.pageId == page).firstOrNull;
    if (page != null && shown == null && !_showsPage(page)) {
      app.openId(page);
      return;
    }
    // Titles, tags, hubs or types changed too: rebuild the whole view.
    if (!r.blocksOnly || r.deleted.isNotEmpty || shown == null) {
      app.reload();
      return;
    }
    final editing = _editor != null;
    await Future.wait([
      for (final o in app.queue.outlines.toList()) o.refresh(),
    ]);
    if (editing && block != null && shown.byId(block) != null) {
      shown.focus(
        block,
        caret: shown.focusedId == block
            ? null
            : shown.byId(block)!.content.length,
      );
    }
  }

  /// Whether the active tab shows `page` without an outline (a hub).
  bool _showsPage(String page) {
    final r = app.route;
    return r is PageTarget && r.id == page;
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}
