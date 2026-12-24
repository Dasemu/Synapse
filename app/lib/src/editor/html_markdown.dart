import 'dart:convert';
import 'dart:typed_data';

/// Decodes what a clipboard holds as `text/html`: UTF-8 or (Firefox on Linux) UTF-16, and on
/// Windows preceded by the CF_HTML header, of which only the fragment is kept.
String decodeClipboardHtml(Uint8List bytes) {
  String html;
  final le = bytes.length > 1 && bytes[0] == 0xff && bytes[1] == 0xfe;
  final be = bytes.length > 1 && bytes[0] == 0xfe && bytes[1] == 0xff;
  if (le || be) {
    final data = ByteData.sublistView(bytes);
    html = String.fromCharCodes([
      for (var i = 2; i + 1 < bytes.length; i += 2)
        data.getUint16(i, le ? Endian.little : Endian.big),
    ]);
  } else {
    html = utf8.decode(bytes, allowMalformed: true);
  }
  html = html.replaceAll('\u0000', '');
  const open = '<!--StartFragment-->';
  final start = html.indexOf(open);
  final end = html.indexOf('<!--EndFragment-->');
  if (start >= 0 && end > start) {
    return html.substring(start + open.length, end);
  }
  return html;
}

/// `html` as Markdown, or null when it carries no formatting worth keeping (code editors and
/// terminals wrap plain text in styled `div`s and `span`s): the plain text is better then.
String? htmlToMarkdown(String html) {
  final converter = _Converter();
  final out = converter.blocks(_parse(html)).trim();
  return converter.formatted && out.isNotEmpty ? out : null;
}

// ---------------------------------------------------------------- parsing

class _Node {
  _Node(this.tag, [this.attrs = const {}]);

  /// Empty for text.
  final String tag;
  final Map<String, String> attrs;
  String text = '';
  final children = <_Node>[];
}

const _void = {'br', 'hr', 'img', 'input', 'meta', 'link', 'source', 'col'};
const _hidden = {'head', 'style', 'script', 'title', 'template', 'noscript'};

final _token = RegExp(
  r'<!--.*?-->|<![^>]*>|<\?[^>]*>|'
  r'''<(/?)([a-zA-Z][\w:-]*)((?:"[^"]*"|'[^']*'|[^>"'])*)>''',
  dotAll: true,
);
final _attr = RegExp(
  r'''([\w:-]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?''',
);

/// A forgiving HTML parser: enough for clipboard fragments.
_Node _parse(String html) {
  final root = _Node('body');
  final stack = [root];
  var at = 0;
  void text(int end) {
    if (end > at) {
      stack.last.children.add(
        _Node('')..text = _unescape(html.substring(at, end)),
      );
    }
  }

  void closeUntil(Set<String> tags, Set<String> within) {
    for (var i = stack.length - 1; i > 0; i--) {
      if (within.contains(stack[i].tag)) return;
      if (tags.contains(stack[i].tag)) {
        stack.removeRange(i, stack.length);
        return;
      }
    }
  }

  for (final m in _token.allMatches(html)) {
    if (m.start < at) continue; // inside a skipped element
    text(m.start);
    at = m.end;
    final tag = m[2]?.toLowerCase();
    if (tag == null) continue;
    if (m[1] == '/') {
      closeUntil({tag}, const {});
      continue;
    }
    if (tag == 'style' || tag == 'script') {
      final end = RegExp(
        '</$tag\\s*>',
        caseSensitive: false,
      ).firstMatch(html.substring(at));
      at = end == null ? html.length : at + end.end;
      continue;
    }
    // Elements whose closing tag may be omitted.
    if (tag == 'li') closeUntil({'li'}, const {'ul', 'ol'});
    if (tag == 'p') closeUntil({'p'}, const {'li', 'td', 'div', 'blockquote'});
    if (tag == 'tr') closeUntil({'tr'}, const {'table'});
    if (tag == 'td' || tag == 'th') closeUntil({'td', 'th'}, const {'tr'});
    final node = _Node(tag, {
      for (final a in _attr.allMatches(m[3]!))
        a[1]!.toLowerCase(): _unescape(a[2] ?? a[3] ?? a[4] ?? ''),
    });
    stack.last.children.add(node);
    if (!_void.contains(tag) && !m[3]!.endsWith('/')) stack.add(node);
  }
  text(html.length);
  return root;
}

const _entities = {
  'amp': '&',
  'lt': '<',
  'gt': '>',
  'quot': '"',
  'apos': "'",
  'nbsp': ' ',
  'ndash': '–',
  'mdash': '—',
  'hellip': '…',
  'lsquo': '‘',
  'rsquo': '’',
  'ldquo': '“',
  'rdquo': '”',
  'laquo': '«',
  'raquo': '»',
  'middot': '·',
  'bull': '•',
  'euro': '€',
  'copy': '©',
  'reg': '®',
  'trade': '™',
  'deg': '°',
  'times': '×',
  'aacute': 'á',
  'eacute': 'é',
  'iacute': 'í',
  'oacute': 'ó',
  'uacute': 'ú',
  'ntilde': 'ñ',
  'uuml': 'ü',
  'iquest': '¿',
  'iexcl': '¡',
};

String _unescape(String s) => s.replaceAllMapped(
  RegExp(r'&(#[xX]?[0-9a-fA-F]+|[a-zA-Z]+);'),
  (m) {
    final e = m[1]!;
    if (!e.startsWith('#')) return _entities[e] ?? m[0]!;
    final hex = e.length > 1 && (e[1] == 'x' || e[1] == 'X');
    final code = int.tryParse(e.substring(hex ? 2 : 1), radix: hex ? 16 : 10);
    return code == null || code > 0x10ffff ? m[0]! : String.fromCharCode(code);
  },
);

// ------------------------------------------------------------- converting

const _blockTags = {
  'address',
  'article',
  'aside',
  'blockquote',
  'body',
  'dd',
  'details',
  'div', //
  'dl', 'dt', 'figcaption', 'figure', 'footer', 'h1', 'h2', 'h3', 'h4', 'h5',
  'h6', 'header', 'hr', 'html', 'li', 'main', 'nav', 'ol', 'p', 'pre',
  'section', 'summary', 'table', 'tbody', 'tfoot', 'thead', 'tr', 'ul',
};

class _Converter {
  /// Something Markdown can express was found.
  bool formatted = false;

  bool _isBlock(_Node n) =>
      _blockTags.contains(n.tag) || n.children.any(_isBlock);

  /// The content of `n` as paragraphs and lists, separated by blank lines.
  String blocks(_Node n) {
    final out = <String>[];
    final run = StringBuffer();
    void endRun() {
      final s = _tidy(run.toString());
      if (s.isNotEmpty) out.add(s);
      run.clear();
    }

    for (final c in n.children) {
      if (_hidden.contains(c.tag)) continue;
      if (!_isBlock(c)) {
        run.write(inline(c));
        continue;
      }
      endRun();
      final s = _block(c);
      if (s.isNotEmpty) out.add(s);
    }
    endRun();
    return out.join('\n\n');
  }

  String _block(_Node n) {
    switch (n.tag) {
      case 'h1' || 'h2' || 'h3' || 'h4' || 'h5' || 'h6':
        final s = _tidy(_inner(n)).replaceAll('\n', ' ');
        if (s.isEmpty) return '';
        formatted = true;
        return '${'#' * int.parse(n.tag[1])} $s';
      case 'ul' || 'ol':
        return _list(n);
      case 'li':
        return _item(n, '- ');
      case 'pre':
        final code = _raw(n).replaceAll(RegExp(r'^\n+|\s+$'), '');
        if (code.isEmpty) return '';
        formatted = true;
        return '```\n$code\n```';
      case 'blockquote':
        final s = blocks(n);
        if (s.isEmpty) return '';
        formatted = true;
        return s.split('\n').map((l) => l.isEmpty ? '>' : '> $l').join('\n');
      case 'hr':
        formatted = true;
        return '---';
      case 'table':
        return _table(n);
      default:
        // A container, or an inline element (a link, a Google Docs `b`) wrapping blocks.
        return blocks(n);
    }
  }

  String _list(_Node n) {
    var number = int.tryParse(n.attrs['start'] ?? '') ?? 1;
    final out = <String>[];
    for (final c in n.children) {
      if (c.tag == 'li') {
        out.add(_item(c, n.tag == 'ol' ? '${number++}. ' : '- '));
      } else if (c.tag == 'ul' || c.tag == 'ol') {
        // Nested without its own item (Google Docs, Word).
        out.add(_indent(_list(c)));
      }
    }
    out.removeWhere((s) => s.isEmpty);
    if (out.isNotEmpty) formatted = true;
    return out.join('\n');
  }

  String _item(_Node li, String marker) {
    final nested = _Node('div');
    final own = _Node('div');
    for (final c in li.children) {
      (c.tag == 'ul' || c.tag == 'ol' ? nested : own).children.add(c);
    }
    var text = blocks(own).replaceAll(RegExp(r'\n{2,}'), '\n');
    final box = _checkbox(own);
    if (box != null) text = '${box ? '[x]' : '[ ]'} $text';
    final lines = text.split('\n');
    final head = [
      '$marker${lines.first}',
      for (final l in lines.skip(1)) '  $l',
    ].join('\n');
    final under = [for (final c in nested.children) _indent(_list(c))]
        .where((s) => s.isNotEmpty);
    return [if (text.isNotEmpty) head, ...under].join('\n');
  }

  bool? _checkbox(_Node n) {
    if (n.tag == 'input' && n.attrs['type'] == 'checkbox') {
      return n.attrs.containsKey('checked');
    }
    for (final c in n.children) {
      final found = _checkbox(c);
      if (found != null) return found;
    }
    return null;
  }

  String _indent(String s) =>
      s.isEmpty ? '' : s.split('\n').map((l) => '\t$l').join('\n');

  String _table(_Node table) {
    final rows = <List<String>>[];
    void visit(_Node n) {
      if (n.tag == 'tr') {
        rows.add([
          for (final c in n.children)
            if (c.tag == 'td' || c.tag == 'th')
              blocks(c)
                  .replaceAll(RegExp(r'\s*\n\s*'), ' ')
                  .replaceAll('|', r'\|'),
        ]);
      } else {
        n.children.forEach(visit);
      }
    }

    visit(table);
    rows.removeWhere((r) => r.isEmpty);
    // Single cells and rows are layout, not data.
    if (rows.length < 2 || rows.every((r) => r.length < 2)) {
      return rows.map((r) => r.join(' ')).join('\n\n').trim();
    }
    formatted = true;
    String line(List<String> r) => '| ${r.join(' | ')} |';
    return [
      line(rows.first),
      line(List.filled(rows.first.length, '---')),
      ...rows.skip(1).map(line),
    ].join('\n');
  }

  String _inner(_Node n) => n.children.map(inline).join();

  /// Text as written, for code.
  String _raw(_Node n) {
    if (n.tag.isEmpty) return n.text;
    if (n.tag == 'br') return '\n';
    final s = n.children.map(_raw).join();
    return n.tag == 'div' || n.tag == 'p' ? '$s\n' : s;
  }

  String inline(_Node n) {
    if (n.tag.isEmpty) return n.text.replaceAll(RegExp(r'[ \t\r\n]+'), ' ');
    if (_hidden.contains(n.tag)) return '';
    switch (n.tag) {
      case 'br':
        return '\n';
      case 'img':
        final src = n.attrs['src'] ?? '';
        final alt = n.attrs['alt'] ?? '';
        // Only images that stay reachable: not data or temporary files.
        if (!src.startsWith('http')) return alt;
        formatted = true;
        return '![$alt]($src)';
      case 'code' || 'kbd' || 'samp' || 'tt':
        final s = _raw(n).replaceAll('\n', ' ');
        if (s.trim().isEmpty) return s;
        formatted = true;
        return '`$s`';
    }
    var s = _inner(n);
    if (n.tag == 'a') {
      final href = n.attrs['href'] ?? '';
      if (RegExp(r'^(https?:|mailto:)').hasMatch(href) && s.trim().isNotEmpty) {
        formatted = true;
        final label = s.trim();
        final link = label == href ? href : '[$label]($href)';
        s = s.replaceFirst(label, link);
      }
      return s;
    }
    final style = (n.attrs['style'] ?? '').toLowerCase().replaceAll(' ', '');
    final normal = style.contains(RegExp(r'font-weight:(normal|[1-4]00)'));
    final bold =
        ((n.tag == 'b' || n.tag == 'strong') && !normal) ||
        style.contains(RegExp(r'font-weight:(bold|[6-9]00)'));
    final italic =
        n.tag == 'i' || n.tag == 'em' || style.contains('font-style:italic');
    final strike =
        n.tag == 'del' ||
        n.tag == 's' ||
        n.tag == 'strike' ||
        style.contains('line-through');
    if (n.tag == 'mark') s = _wrap(s, '==');
    if (strike) s = _wrap(s, '~~');
    if (italic) s = _wrap(s, '*');
    if (bold) s = _wrap(s, '**');
    return s;
  }

  /// Wraps the words of `s`, leaving the surrounding space outside the marks.
  String _wrap(String s, String mark) {
    return s
        .split('\n')
        .map((line) {
          final words = line.trim();
          if (words.isEmpty) return line;
          if (words.startsWith(mark) && words.endsWith(mark)) return line;
          formatted = true;
          return line.replaceFirst(words, '$mark$words$mark');
        })
        .join('\n');
  }

  String _tidy(String s) => s
      .split('\n')
      .map((l) => l.replaceAll(RegExp(' {2,}'), ' ').trim())
      .join('\n')
      .trim();
}
