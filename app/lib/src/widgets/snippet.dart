import 'package:flutter/material.dart';

import '../backend/search_backend.dart';
import '../theme/theme.dart';

/// Text from a search result, the matching words highlighted.
class SnippetText extends StatelessWidget {
  const SnippetText(this.parts, {super.key, this.maxLines = 1, this.style});

  final List<SnippetPart> parts;
  final int maxLines;
  final TextStyle? style;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    return Text.rich(
      TextSpan(
        style: style ?? TextStyle(fontSize: 12.5, color: colors.muted),
        children: [
          for (final p in parts)
            TextSpan(
              text: p.text,
              style: p.hit
                  ? TextStyle(
                      color: colors.ink,
                      fontWeight: FontWeight.w600,
                      backgroundColor: colors.highlight,
                    )
                  : null,
            ),
        ],
      ),
      maxLines: maxLines,
      overflow: TextOverflow.ellipsis,
    );
  }
}
