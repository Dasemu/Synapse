import 'package:flutter/material.dart';

import '../backend/editing_backend.dart';
import '../backend/graph_backend.dart';
import '../state/app_state.dart';

/// "Undo" and "Redo" entries of the page menu, while there is something to undo or redo.
List<PopupMenuEntry<String>> undoMenuItems(AppState app) => [
  if (app.undo.canUndo)
    const PopupMenuItem(
      key: ValueKey('page-undo'),
      value: 'undo',
      child: Text('Undo'),
    ),
  if (app.undo.canRedo)
    const PopupMenuItem(
      key: ValueKey('page-redo'),
      value: 'redo',
      child: Text('Redo'),
    ),
  if (app.undo.canUndo || app.undo.canRedo) const PopupMenuDivider(),
];

/// Page menu entry that marks the page as a template, or unmarks it. Reads the current state
/// when the menu opens.
class TemplateMenuItem extends PopupMenuEntry<String> {
  const TemplateMenuItem({super.key, required this.page});
  final PageDto page;

  @override
  double get height => kMinInteractiveDimension;

  @override
  bool represents(String? value) => false;

  @override
  State<TemplateMenuItem> createState() => _TemplateMenuItemState();
}

class _TemplateMenuItemState extends State<TemplateMenuItem> {
  bool? _on;
  late final AppState _app = AppScope.read(context);
  EditingBackend? get _editing => _app.backend.services.editing;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_on == null) _load();
  }

  Future<void> _load() async {
    final editing = _editing;
    if (editing == null) return;
    try {
      final on = await editing.isTemplate(widget.page.id);
      if (mounted) setState(() => _on = on);
    } catch (e) {
      debugPrint('template state failed: $e');
    }
  }

  void _toggle() {
    final (app, editing, on) = (_app, _editing!, !_on!);
    app.queue
        .run(() => editing.setPageTemplate(widget.page.id, on))
        .then(
          (_) => app.showNotice(
            on
                ? '"${widget.page.title}" is now a template: type /template to insert it'
                : '"${widget.page.title}" is no longer a template',
          ),
          onError: (Object _) {}, // reported by the queue
        );
  }

  @override
  Widget build(BuildContext context) => _editing == null
      ? const SizedBox.shrink()
      : PopupMenuItem(
          key: const ValueKey('page-template'),
          enabled: _on != null,
          onTap: _toggle,
          child: Text(
            _on == true ? 'Stop using as template' : 'Use as template',
          ),
        );
}
