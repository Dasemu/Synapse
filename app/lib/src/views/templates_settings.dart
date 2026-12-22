import 'package:flutter/material.dart';

import '../backend/editing_backend.dart';
import '../state/app_state.dart';
import '../theme/theme.dart';
import '../widgets/common.dart';
import '../widgets/pickers.dart' show errorText;
import '../widgets/template_picker.dart' show templateIcon;

/// Settings section: the template new journals start from and the list of templates.
class TemplatesSettings extends StatefulWidget {
  const TemplatesSettings({super.key});

  @override
  State<TemplatesSettings> createState() => _TemplatesSettingsState();
}

class _TemplatesSettingsState extends State<TemplatesSettings> {
  List<TemplateDto> _all = const [];
  String? _error;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final app = AppScope.read(context);
    final editing = app.backend.services.editing;
    if (editing == null) return;
    try {
      final all = await app.queue.run(editing.templates, report: false);
      if (mounted) setState(() => _all = all);
    } catch (e) {
      if (mounted) setState(() => _error = errorText(e));
    }
  }

  Future<void> _choose(String? pageId) async {
    final app = AppScope.read(context);
    final editing = app.backend.services.editing!;
    try {
      await app.queue.run(
        () => editing.setJournalTemplate(pageId),
        report: false,
      );
      if (mounted) setState(() => _error = null);
    } catch (e) {
      if (mounted) setState(() => _error = errorText(e));
    }
    await _load();
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    if (app.backend.services.editing == null) return const SizedBox.shrink();
    final colors = context.colors;
    final pages = [
      for (final t in _all)
        if (t.source == TemplateSource.page) t,
    ];
    final journal = pages.where((t) => t.journal).firstOrNull?.id;
    return Padding(
      padding: const EdgeInsets.only(bottom: 36),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('Templates', style: Theme.of(context).textTheme.headlineSmall),
          const SizedBox(height: 4),
          Text(
            'Type "/template" in a block to insert one. {{date}}, {{time}}, {{title}}, '
            '{{yesterday}} and {{tomorrow}} are filled in when it is inserted.',
            style: TextStyle(color: colors.muted),
          ),
          const SizedBox(height: 14),
          Wrap(
            spacing: 12,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              const Text('New journals start from'),
              DropdownButton<String?>(
                key: const ValueKey('journal-template'),
                value: journal,
                onChanged: _choose,
                items: [
                  const DropdownMenuItem(child: Text('Nothing')),
                  for (final t in pages)
                    DropdownMenuItem(
                      value: t.id,
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 220),
                        child: Text(t.name, overflow: TextOverflow.ellipsis),
                      ),
                    ),
                ],
              ),
            ],
          ),
          if (pages.isEmpty)
            Text(
              'Any page can be a template: open it and choose "Use as template" in its '
              'menu.',
              style: TextStyle(fontSize: 13, color: colors.muted),
            ),
          const SizedBox(height: 6),
          for (final t in _all)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 4),
              child: TextLink(
                t.source == TemplateSource.block
                    ? '${t.name} (in ${t.pageTitle})'
                    : t.name,
                icon: templateIcon(t.source),
                onTap: () => app.openId(t.pageId),
              ),
            ),
          if (_error != null)
            Text(
              _error!,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
        ],
      ),
    );
  }
}
