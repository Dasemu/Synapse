import 'package:flutter/services.dart';

/// A file shared into the app, copied by the native side to a temporary location.
class SharedFile {
  const SharedFile({required this.path, required this.name, this.mime});
  final String path;
  final String name;
  final String? mime;
}

/// Something shared into the app and not yet saved in the graph.
class SharedItem {
  const SharedItem({
    required this.id,
    this.title = '',
    this.text = '',
    this.files = const [],
    this.failed = 0,
  });
  final String id;
  final String title;
  final String text;
  final List<SharedFile> files;

  /// Shared files that could not be read.
  final int failed;
}

class PendingCapture {
  const PendingCapture({this.capture = false, this.shares = const []});

  /// The capture dialog was asked for (global hotkey or `synapse --capture`).
  final bool capture;
  final List<SharedItem> shares;
}

/// The native side of quick capture.
abstract class CapturePlatform {
  /// `listener` runs when there is something new to take (null to stop).
  void listen(void Function()? listener);

  Future<PendingCapture> takePending();

  /// Forgets a share and deletes its temporary files. Call once it is saved.
  Future<void> discard(String id);

  /// Registers the system-wide hotkey, replacing any earlier one. `key` is `a`-`z`, `0`-`9`,
  /// `F1`-`F12` or `space`. Throws a [PlatformException] with code `unsupported`, `in_use`
  /// or `invalid`.
  Future<void> setHotkey(
    String key, {
    required bool ctrl,
    required bool shift,
    required bool alt,
  });

  Future<void> clearHotkey();
}

/// The `synapse/capture` channel of the runners. Where there is none, nothing is pending.
class ChannelCapturePlatform implements CapturePlatform {
  static const _channel = MethodChannel('synapse/capture');

  @override
  void listen(void Function()? listener) => _channel.setMethodCallHandler(
    listener == null
        ? null
        : (call) async {
            if (call.method == 'pending') listener();
          },
  );

  @override
  Future<PendingCapture> takePending() async {
    final Map<String, dynamic>? m;
    try {
      m = await _channel.invokeMapMethod<String, dynamic>('takePending');
    } on MissingPluginException {
      return const PendingCapture();
    }
    return PendingCapture(
      capture: m?['capture'] == true,
      shares: [
        for (final s in (m?['shares'] as List? ?? const []).cast<Map>())
          SharedItem(
            id: s['id'] as String,
            title: s['title'] as String? ?? '',
            text: s['text'] as String? ?? '',
            failed: s['failed'] as int? ?? 0,
            files: [
              for (final f in (s['files'] as List? ?? const []).cast<Map>())
                SharedFile(
                  path: f['path'] as String,
                  name: f['name'] as String,
                  mime: (f['mime'] as String?)?.nonEmpty,
                ),
            ],
          ),
      ],
    );
  }

  @override
  Future<void> discard(String id) =>
      _channel.invokeMethod<void>('discard', {'id': id});

  @override
  Future<void> setHotkey(
    String key, {
    required bool ctrl,
    required bool shift,
    required bool alt,
  }) => _channel.invokeMethod<void>('setHotkey', {
    'key': key,
    'ctrl': ctrl,
    'shift': shift,
    'alt': alt,
  });

  @override
  Future<void> clearHotkey() async {
    try {
      await _channel.invokeMethod<void>('clearHotkey');
    } on MissingPluginException {
      // Nothing was registered.
    }
  }
}

extension on String {
  String? get nonEmpty => isEmpty ? null : this;
}
