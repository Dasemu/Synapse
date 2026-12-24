import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../platform/clipboard.dart';
import '../state/outline_controller.dart';
import '../state/outline_ops.dart';
import '../theme/theme.dart';
import 'block_row.dart';
import 'paste.dart';

/// The outline of one page as a lazily built sliver (only visible rows are built).
class OutlineSliver extends StatefulWidget {
  const OutlineSliver({super.key, required this.controller});

  final OutlineController controller;

  @override
  State<OutlineSliver> createState() => _OutlineSliverState();
}

class _OutlineSliverState extends State<OutlineSliver> {
  /// Has the keyboard while blocks are selected: no text field does then.
  final _focus = FocusNode(debugLabel: 'outline', skipTraversal: true);

  OutlineController get controller => widget.controller;

  @override
  void initState() {
    super.initState();
    controller.addListener(_takeFocus);
  }

  @override
  void didUpdateWidget(OutlineSliver old) {
    super.didUpdateWidget(old);
    if (old.controller != controller) {
      old.controller.removeListener(_takeFocus);
      controller.addListener(_takeFocus);
    }
  }

  @override
  void dispose() {
    controller.removeListener(_takeFocus);
    _focus.dispose();
    super.dispose();
  }

  void _takeFocus() {
    if (controller.hasSelection && !_focus.hasPrimaryFocus) {
      _focus.requestFocus();
    }
  }

  KeyEventResult _onKey(FocusNode _, KeyEvent e) {
    if (e is KeyUpEvent ||
        !_focus.hasPrimaryFocus ||
        !controller.hasSelection) {
      return KeyEventResult.ignored;
    }
    final kb = HardwareKeyboard.instance;
    final ctrl = kb.isControlPressed || kb.isMetaPressed;
    final shift = kb.isShiftPressed;
    final alt = kb.isAltPressed;
    final key = e.logicalKey;
    if (key == LogicalKeyboardKey.arrowUp ||
        key == LogicalKeyboardKey.arrowDown) {
      final up = key == LogicalKeyboardKey.arrowUp;
      if (ctrl) return KeyEventResult.ignored;
      if (alt && shift) {
        controller.moveSelection(up: up);
      } else if (shift) {
        controller.extendSelection(up: up);
      } else {
        controller.stepSelection(up: up);
      }
    } else if (ctrl && !alt && key == LogicalKeyboardKey.keyC) {
      _copy();
    } else if (ctrl && !alt && key == LogicalKeyboardKey.keyX) {
      _copy();
      controller.deleteSelection();
    } else if (ctrl && !alt && key == LogicalKeyboardKey.keyV) {
      _paste(plain: shift).ignore();
    } else if (ctrl) {
      return KeyEventResult.ignored; // app shortcuts, undo among them
    } else if (key == LogicalKeyboardKey.tab) {
      controller.shiftSelection(outdent: shift);
    } else if (key == LogicalKeyboardKey.backspace ||
        key == LogicalKeyboardKey.delete) {
      controller.deleteSelection();
    } else if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter) {
      final head = controller.selectionHead!;
      controller.focus(head.id, caret: head.content.length);
    } else if (key == LogicalKeyboardKey.escape) {
      controller.clearSelection();
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  void _copy() {
    Clipboard.setData(ClipboardData(text: controller.selectionMarkdown()))
        .ignore();
  }

  /// Pastes new blocks after the selected ones.
  Future<void> _paste({required bool plain}) async {
    final text = await readPaste(plain: plain);
    final roots = controller.selectionRoots;
    if (text == null || !mounted || roots.isEmpty) return;
    controller.pasteBlocks(
      roots.last,
      plain ? [PasteBlock(text)] : parseBlocks(text),
      siblings: true,
    );
  }

  @override
  Widget build(BuildContext context) => Focus(
    focusNode: _focus,
    // A semantics node is a box, and this wraps a sliver.
    includeSemantics: false,
    onKeyEvent: _onKey,
    onFocusChange: (focused) {
      if (!focused) controller.clearSelection();
    },
    child: _buildList(),
  );

  Widget _buildList() {
    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final nodes = controller.nodes;
        if (nodes.isEmpty) {
          return SliverToBoxAdapter(
            child: _EmptyOutline(onTap: controller.insertFirst),
          );
        }
        final vis = controller.visible;
        final selected = controller.selection;
        final head = controller.selectionHead;
        final keys = <Object, int>{
          for (var k = 0; k < vis.length; k++) nodes[vis[k]]: k,
        };
        return SliverList.builder(
          itemCount: vis.length,
          findChildIndexCallback: (key) =>
              key is ObjectKey ? keys[key.value] : null,
          itemBuilder: (context, k) {
            final i = vis[k];
            final n = nodes[i];
            return BlockRow(
              key: ObjectKey(n),
              controller: controller,
              node: n,
              editing: controller.focusedId == n.id,
              hasChildren: OutlineOps.hasChildren(nodes, i),
              selected: selected.contains(n),
              selectionHead: n == head,
            );
          },
        );
      },
    );
  }
}

class _EmptyOutline extends StatelessWidget {
  const _EmptyOutline({required this.onTap});
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    return MouseRegion(
      cursor: SystemMouseCursors.text,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Row(
            children: [
              const SizedBox(width: 18),
              SizedBox(
                width: 18,
                child: Center(
                  child: Container(
                    width: 6,
                    height: 6,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: colors.line,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 6),
              Text(
                'Click to start writing…',
                style: blockTextStyle(context).copyWith(color: colors.faint),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
