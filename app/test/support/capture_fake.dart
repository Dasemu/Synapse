import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/rust/api/dto.dart';

import 'memory_backend.dart';

/// Plays the native side of the `synapse/capture` channel.
class FakeCaptureRunner {
  FakeCaptureRunner(WidgetTester tester) {
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      channel,
      _handle,
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        channel,
        null,
      ),
    );
  }

  static const channel = MethodChannel('synapse/capture');

  bool capture = false;
  final shares = <Map<String, Object?>>[];
  final discarded = <String>[];
  Map<Object?, Object?>? hotkey;

  /// Makes `setHotkey` fail like a runner does.
  PlatformException? hotkeyError;

  Future<Object?> _handle(MethodCall call) async {
    switch (call.method) {
      case 'takePending':
        final out = {'capture': capture, 'shares': List.of(shares)};
        capture = false;
        return out;
      case 'discard':
        final id = (call.arguments as Map)['id'] as String;
        discarded.add(id);
        shares.removeWhere((s) => s['id'] == id);
      case 'setHotkey':
        if (hotkeyError != null) throw hotkeyError!;
        hotkey = call.arguments as Map;
      case 'clearHotkey':
        hotkey = null;
    }
    return null;
  }
}

/// A [MemoryBackend] that accepts assets; paths containing `missing` fail.
class AssetBackend extends MemoryBackend {
  final imported = <String>[];

  @override
  Future<AssetDto> putAssetFile(String path, {String? mime}) async {
    if (path.contains('missing')) throw Exception('no such file');
    imported.add(path);
    return AssetDto(
      hash: 'hash${imported.length}',
      size: BigInt.one,
      mime: mime,
      originalName: path.split('/').last,
    );
  }
}
