import 'package:flutter/services.dart';

/// Tokens, passwords and API keys, kept in the OS keystore and never in the settings file.
abstract class SecretStore {
  Future<String?> read(String name);
  Future<void> write(String name, String value);
  Future<void> delete(String name);
}

/// Keeps secrets for the life of the object (tests).
class MemorySecretStore implements SecretStore {
  final values = <String, String>{};

  @override
  Future<String?> read(String name) async => values[name];
  @override
  Future<void> write(String name, String value) async => values[name] = value;
  @override
  Future<void> delete(String name) async => values.remove(name);
}

/// Talks to the native runner: Android Keystore, libsecret on Linux, Credential Manager on
/// Windows. Throws a [PlatformException] when the keystore is unavailable.
class PlatformSecretStore implements SecretStore {
  static const _channel = MethodChannel('synapse/secrets');

  @override
  Future<String?> read(String name) =>
      _channel.invokeMethod<String>('read', {'name': name});
  @override
  Future<void> write(String name, String value) =>
      _channel.invokeMethod<void>('write', {'name': name, 'value': value});
  @override
  Future<void> delete(String name) =>
      _channel.invokeMethod<void>('delete', {'name': name});
}
