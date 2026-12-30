import 'dart:convert';

/// A block of pasted or copied text, with the blocks nested under it.
class PasteBlock {
  PasteBlock(this.content, [List<PasteBlock>? children])
    : children = children ?? [];

  String content;
  final List<PasteBlock> children;
}

final _bullet = RegExp(r'^([-*+•]|\d{1,9}[.)])( +|\t|$)');
final _fence = RegExp(r'^\s*(```|~~~)');

/// Splits Markdown into the blocks it describes: every list item is a block, nested as
/// indented, and so is every paragraph. Text with indented lines and no list is left whole,
/// since it is probably code.
List<PasteBlock> parseBlocks(String text) {
  final lines = const LineSplitter().convert(text);
  var fenced = false;
  var bullets = false;
  var indented = false;
  for (final l in lines) {
    if (_fence.hasMatch(l)) fenced = !fenced;
    if (fenced) continue;
    if (_bullet.hasMatch(l.trimLeft())) bullets = true;
    if (l.startsWith(' ') || l.startsWith('\t')) indented = true;
  }
  if (!bullets && indented) {
    final whole = text.trimRight();
    return whole.isEmpty ? [] : [PasteBlock(whole)];
  }

  final roots = <PasteBlock>[];
  // Open list items with their indentation, outermost first.
  final open = <(int, PasteBlock)>[];
  PasteBlock? last;
  var item = false;
  var blank = 0;
  var strip = 0;
  fenced = false;
  for (final line in lines) {
    var indent = 0;
    var start = 0;
    while (start < line.length && (line[start] == ' ' || line[start] == '\t')) {
      indent += line[start] == '\t' ? 4 : 1;
      start++;
    }
    final rest = line.substring(start);
    if (fenced) {
      var cut = 0;
      for (var w = 0; cut < start && w < strip; cut++) {
        w += line[cut] == '\t' ? 4 : 1;
      }
      last!.content += '\n${line.substring(cut)}';
      if (_fence.hasMatch(line)) fenced = false;
      continue;
    }
    if (rest.isEmpty) {
      blank++;
      continue;
    }
    final m = _bullet.firstMatch(rest);
    if (m != null) {
      final marker = m[1]!;
      // A numbered item keeps its number.
      var content = RegExp(r'^\d').hasMatch(marker)
          ? rest
          : rest.substring(m.end);
      content = content.replaceFirst(RegExp(r'^\[ \] '), 'TODO ');
      content = content.replaceFirst(RegExp(r'^\[[xX]\] '), 'DONE ');
      while (open.isNotEmpty && open.last.$1 >= indent) {
        open.removeLast();
      }
      last = PasteBlock(content);
      (open.isEmpty ? roots : open.last.$2.children).add(last);
      open.add((indent, last));
      item = true;
      strip = indent + 2;
      if (_fence.hasMatch(content)) fenced = true;
    } else if (last != null &&
        (item ? indent > open.last.$1 : blank == 0 && !_fence.hasMatch(rest))) {
      var cut = 0;
      for (var w = 0; cut < start && w < strip; cut++) {
        w += line[cut] == '\t' ? 4 : 1;
      }
      last.content += '${'\n' * (blank + 1)}${line.substring(cut)}';
      if (_fence.hasMatch(rest)) fenced = true;
    } else {
      open.clear();
      last = PasteBlock(rest);
      roots.add(last);
      item = false;
      strip = indent;
      if (_fence.hasMatch(rest)) fenced = true;
    }
    blank = 0;
  }
  return roots;
}

/// `blocks` as a Markdown list, one tab per level, which [parseBlocks] reads back.
String blocksToMarkdown(List<PasteBlock> blocks) {
  final out = <String>[];
  void add(PasteBlock b, int depth) {
    final tabs = '\t' * depth;
    final lines = b.content.split('\n');
    out.add('$tabs- ${lines.first}');
    for (final l in lines.skip(1)) {
      out.add('$tabs  $l');
    }
    for (final child in b.children) {
      add(child, depth + 1);
    }
  }

  for (final b in blocks) {
    add(b, 0);
  }
  return out.join('\n');
}
