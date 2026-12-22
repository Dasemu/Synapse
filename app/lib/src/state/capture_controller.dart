import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../platform/capture.dart';
import '../rust/api/dto.dart';
import '../views/capture_dialog.dart';
import 'app_service.dart';
import 'keymap.dart';

/// Quick capture: what is shared into the app, the global hotkey and the capture dialog all
/// end up as blocks at the end of today's journal.
class CaptureController extends AppService {
  CaptureController(super.app);

  CapturePlatform platform = ChannelCapturePlatform();

  /// Lets the dialog open from outside the widget tree.
  final navigatorKey = GlobalKey<NavigatorState>();

  static const enabledPref = 'capture.hotkeyEnabled';
  static const hotkeyPref = 'capture.hotkey';

  static final defaultHotkey = Combo(
    LogicalKeyboardKey.keyN,
    ctrl: true,
    alt: true,
  );

  /// Global hotkeys exist in the Windows and Linux runners.
  static bool get hotkeySupported =>
      !kIsWeb &&
      (defaultTargetPlatform == TargetPlatform.linux ||
          defaultTargetPlatform == TargetPlatform.windows);

  bool get hotkeyEnabled => app.pref(enabledPref) == true;

  Combo get hotkey {
    final saved = app.pref(hotkeyPref);
    return (saved is String ? Combo.decode(saved) : null) ?? defaultHotkey;
  }

  /// Why the hotkey does not work, if it does not.
  String? hotkeyError;

  bool _dialogOpen = false;
  bool _checking = false;
  bool _again = false;
  bool _disposed = false;

  @override
  void start() {
    platform.listen(check);
    _applyHotkey();
    check();
  }

  @override
  void onResume() => check();

  @override
  void dispose() {
    _disposed = true;
    platform.listen(null);
    super.dispose();
  }

  Future<void> setHotkeyEnabled(bool value) {
    app.setPref(enabledPref, value);
    return _applyHotkey();
  }

  Future<void> setHotkey(Combo combo) {
    app.setPref(hotkeyPref, combo.encode());
    return _applyHotkey();
  }

  /// The runner's name of the key, null when it cannot be a global hotkey.
  static String? keyName(Combo c) {
    final id = c.key.keyId;
    final function = RegExp(r'^F([1-9]|1[0-2])$').hasMatch(c.key.keyLabel);
    // A plain letter or Shift+letter would be taken away from every application.
    if (!function && !c.ctrl && !c.alt) return null;
    if (function) return c.key.keyLabel;
    if (id == LogicalKeyboardKey.space.keyId) return 'space';
    final letter = id >= 0x61 && id <= 0x7a;
    final digit = id >= 0x30 && id <= 0x39;
    return letter || digit ? String.fromCharCode(id) : null;
  }

  Future<void> _applyHotkey() async {
    if (!hotkeySupported) return;
    String? error;
    try {
      if (!hotkeyEnabled) {
        await platform.clearHotkey();
      } else {
        final c = hotkey;
        final key = keyName(c);
        if (key == null) {
          await platform.clearHotkey();
          error = 'Use Ctrl or Alt with a letter, digit or Space, or a key F1 to F12';
        } else {
          await platform.setHotkey(
            key,
            ctrl: c.ctrl,
            shift: c.shift,
            alt: c.alt,
          );
        }
      }
    } on PlatformException catch (e) {
      error = e.message ?? e.code;
    } on MissingPluginException {
      error = 'Global hotkeys are not available in this build';
    }
    if (_disposed) return;
    hotkeyError = error;
    notifyListeners();
  }

  /// Saves pending shares and opens the dialog if it was asked for.
  Future<void> check() async {
    if (_checking) {
      _again = true;
      return;
    }
    _checking = true;
    try {
      do {
        _again = false;
        final pending = await platform.takePending();
        for (final share in pending.shares) {
          if (_disposed) return;
          await _saveShare(share);
        }
        if (pending.capture && !_disposed) {
          // Not awaited: shares arriving while the dialog is open are still saved.
          openDialog();
        }
      } while (_again && !_disposed);
    } catch (e) {
      _message('Could not capture: $e');
    } finally {
      _checking = false;
    }
  }

  Future<void> openDialog() async {
    if (_dialogOpen) return;
    _dialogOpen = true;
    try {
      // At startup the request can come before the first frame.
      if (navigatorKey.currentContext == null) {
        await WidgetsBinding.instance.endOfFrame;
      }
      final context = navigatorKey.currentContext;
      if (context == null || !context.mounted) return;
      await showCaptureDialog(context, this);
    } finally {
      _dialogOpen = false;
    }
  }

  Future<void> _saveShare(SharedItem share) async {
    await save(title: share.title, text: share.text, files: share.files);
    // Only now that it is in the graph.
    await platform.discard(share.id);
    _message(
      share.failed == 0
          ? "Added to today's journal"
          : "Added to today's journal; ${share.failed} file(s) could not be read",
    );
  }

  /// Appends the text (a link when it is a URL with a title) and one block per file to
  /// today's journal. Files are stored as assets first, so a failure appends nothing.
  Future<void> save({
    String title = '',
    String text = '',
    List<SharedFile> files = const [],
  }) async {
    final blocks = <String>[];
    final body = captureText(title, text);
    if (body.isNotEmpty) blocks.add(body);
    for (final f in files) {
      final asset = await app.queue.run(
        () => app.backend.putAssetFile(f.path, mime: f.mime),
        report: false, // the caller shows the error
      );
      blocks.add(captureFile(f.name, asset.hash, mime: f.mime));
    }
    if (blocks.isEmpty) return;
    await app.queue.run(() async {
      final day = await app.backend.journal(app.backend.today());
      for (final content in blocks) {
        await app.backend.insertBlock(
          day.page.id,
          const Place(kind: PlaceKind.lastChildOf),
          content,
        );
      }
    });
    app.reload();
  }

  void _message(String text) {
    final context = navigatorKey.currentContext;
    if (context == null || !context.mounted) return;
    ScaffoldMessenger.maybeOf(context)
        ?.showSnackBar(SnackBar(content: Text(text)));
  }
}

String _label(String s) => s
    .replaceAll('[', '(')
    .replaceAll(']', ')')
    .replaceAll(RegExp(r'\s+'), ' ')
    .trim();

/// The block for a captured text and its optional title.
String captureText(String title, String text) {
  final body = text.trim();
  final name = _label(title);
  if (RegExp(r'^https?://\S+$').hasMatch(body)) {
    if (name.isEmpty) return body;
    // Parentheses would end the Markdown link early.
    final url = body.replaceAll('(', '%28').replaceAll(')', '%29');
    return '[$name]($url)';
  }
  if (name.isEmpty || body.contains(title.trim())) return body;
  return body.isEmpty ? name : '$name\n$body';
}

/// The block for a captured file.
String captureFile(String name, String hash, {String? mime}) {
  final image =
      mime?.startsWith('image/') ??
      RegExp(
        r'\.(png|jpe?g|gif|webp|bmp)$',
        caseSensitive: false,
      ).hasMatch(name);
  return '${image ? '!' : ''}[${_label(name)}](asset://$hash)';
}
