import 'package:flutter/services.dart';

import '../editor/html_markdown.dart';

const _channel = MethodChannel('synapse/clipboard');

/// The clipboard's formatted content, or null when it has none (or the platform cannot say).
Future<Uint8List?> _readHtml() async {
  try {
    return await _channel.invokeMethod<Uint8List>('readHtml');
  } on MissingPluginException {
    return null;
  } on PlatformException {
    return null;
  }
}

/// What a paste inserts: formatted content as Markdown, else the plain text (also when
/// `plain` asks for it). Null when the clipboard holds no text.
Future<String?> readPaste({bool plain = false}) async {
  final html = plain ? null : await _readHtml();
  if (html != null) {
    final markdown = htmlToMarkdown(decodeClipboardHtml(html));
    if (markdown != null) return markdown;
  }
  final data = await Clipboard.getData(Clipboard.kTextPlain);
  final text = data?.text?.replaceAll('\r\n', '\n');
  return text == null || text.isEmpty ? null : text;
}
