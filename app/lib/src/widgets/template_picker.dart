import 'package:flutter/material.dart';

import '../backend/editing_backend.dart';
import '../theme/theme.dart';
import 'pickers.dart' show errorText;

/// Asks for a template to insert; null when cancelled.
Future<TemplateDto?> showTemplatePicker(
  BuildContext context,
  EditingBackend editing,
) => showDialog<TemplateDto>(
  context: context,
  builder: (_) => _TemplatePicker(editing: editing),
);

IconData templateIcon(TemplateSource s) => switch (s) {
  TemplateSource.page => Icons.description_outlined,
  TemplateSource.block => Icons.notes_rounded,
  TemplateSource.hub => Icons.folder_outlined,
};

class _TemplatePicker extends StatefulWidget {
  const _TemplatePicker({required this.editing});
  final EditingBackend editing;

  @override
  State<_TemplatePicker> createState() => _TemplatePickerState();
}

class _TemplatePickerState extends State<_TemplatePicker> {
  final _text = TextEditingController();
  late final Future<List<TemplateDto>> _all = widget.editing.templates();

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  List<TemplateDto> _matches(List<TemplateDto> all) {
    final q = _text.text.trim().toLowerCase();
    return [
      for (final t in all)
        if (t.name.toLowerCase().contains(q)) t,
    ];
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    return FutureBuilder(
      future: _all,
      builder: (context, snap) {
        final all = snap.data ?? const <TemplateDto>[];
        final shown = _matches(all);
        return AlertDialog(
          title: const Text('Insert a template'),
          content: SizedBox(
            width: 420,
            height: 380,
            child: Column(
              children: [
                TextField(
                  controller: _text,
                  autofocus: true,
                  decoration: const InputDecoration(
                    hintText: 'Search templates',
                  ),
                  onChanged: (_) => setState(() {}),
                  onSubmitted: (_) {
                    if (shown.isNotEmpty) Navigator.pop(context, shown.first);
                  },
                ),
                const SizedBox(height: 8),
                Expanded(
                  child: snap.hasError
                      ? Text(
                          'Could not load templates: ${errorText(snap.error!)}',
                        )
                      : !snap.hasData
                      ? const SizedBox.shrink()
                      : all.isEmpty
                      ? Text(
                          'No templates yet. Open a page and choose "Use as template" '
                          'in its menu, or write "template:: Name" in a block: the '
                          'blocks under it become the template.',
                          style: TextStyle(color: colors.muted),
                        )
                      : ListView(
                          children: [
                            for (final t in shown)
                              ListTile(
                                key: ValueKey('template-${t.id}'),
                                dense: true,
                                leading: Icon(
                                  templateIcon(t.source),
                                  size: 18,
                                  color: colors.accent,
                                ),
                                title: Text(
                                  t.name,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                ),
                                subtitle: switch (t.source) {
                                  TemplateSource.page => null,
                                  TemplateSource.block => Text(
                                    'In ${t.pageTitle}',
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                  TemplateSource.hub => const Text(
                                    'Hub template',
                                  ),
                                },
                                onTap: () => Navigator.pop(context, t),
                              ),
                          ],
                        ),
                ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
          ],
        );
      },
    );
  }
}
