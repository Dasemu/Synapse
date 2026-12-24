import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../platform/capture.dart';
import '../state/capture_controller.dart';
import '../theme/theme.dart';

Future<void> showCaptureDialog(
  BuildContext context,
  CaptureController capture,
) => showDialog<void>(
  context: context,
  builder: (_) => CaptureDialog(capture: capture),
);

/// A note, a link or an image for today's journal. Ctrl+Enter saves.
class CaptureDialog extends StatefulWidget {
  const CaptureDialog({super.key, required this.capture});
  final CaptureController capture;

  @override
  State<CaptureDialog> createState() => _CaptureDialogState();
}

class _CaptureDialogState extends State<CaptureDialog> {
  final _text = TextEditingController();
  final _title = TextEditingController();
  final _images = <SharedFile>[];
  bool _saving = false;
  String? _error;

  @override
  void dispose() {
    _text.dispose();
    _title.dispose();
    super.dispose();
  }

  Future<void> _attach() async {
    try {
      final file = await openFile(
        acceptedTypeGroups: const [
          XTypeGroup(
            label: 'Images',
            extensions: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp'],
            mimeTypes: ['image/*'],
          ),
        ],
      );
      if (file == null || !mounted) return;
      setState(
        () => _images.add(
          SharedFile(path: file.path, name: file.name, mime: file.mimeType),
        ),
      );
    } catch (e) {
      if (mounted) setState(() => _error = 'Could not open the image: $e');
    }
  }

  Future<void> _save() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      await widget.capture.save(
        title: _title.text,
        text: _text.text,
        files: _images,
      );
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      // The dialog stays open, so nothing typed is lost.
      if (mounted) {
        setState(() {
          _saving = false;
          _error = 'Could not save: $e';
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.enter, control: true): _save,
        const SingleActivator(LogicalKeyboardKey.enter, meta: true): _save,
      },
      child: AlertDialog(
        title: const Text('Quick capture'),
        content: SizedBox(
          width: 440,
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                TextField(
                  key: const ValueKey('capture-text'),
                  controller: _text,
                  autofocus: true,
                  minLines: 3,
                  maxLines: 8,
                  decoration: const InputDecoration(hintText: 'Note or link'),
                ),
                TextField(
                  key: const ValueKey('capture-title'),
                  controller: _title,
                  decoration: const InputDecoration(
                    hintText: 'Title (optional)',
                  ),
                ),
                const SizedBox(height: 8),
                for (final image in _images)
                  Text(
                    image.name,
                    style: TextStyle(fontSize: 12.5, color: colors.muted),
                  ),
                TextButton.icon(
                  onPressed: _saving ? null : _attach,
                  icon: const Icon(Icons.image_outlined, size: 18),
                  label: const Text('Add image'),
                ),
                if (_error != null)
                  Text(_error!, style: TextStyle(color: colors.ref)),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: _saving ? null : _save,
            child: const Text('Add to today'),
          ),
        ],
      ),
    );
  }
}
