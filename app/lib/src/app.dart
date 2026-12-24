import 'package:flutter/material.dart';

import 'backend/graph_backend.dart';
import 'platform/secret_store.dart';
import 'state/app_state.dart';
import 'state/settings.dart';
import 'theme/theme.dart';
import 'views/shell.dart';

class SynapseApp extends StatefulWidget {
  const SynapseApp({
    super.key,
    required this.backend,
    this.settings,
    this.secrets,
  });
  final GraphBackend backend;
  final SettingsStore? settings;
  final SecretStore? secrets;

  @override
  State<SynapseApp> createState() => _SynapseAppState();
}

class _SynapseAppState extends State<SynapseApp> {
  late final AppState _state =
      AppState(
          widget.backend,
          settings: widget.settings,
          secrets: widget.secrets,
        )
        ..loadRecent()
        ..loadTypeIcons()
        ..modules.load();

  /// Modules lock what they hold (the secrets vault) when the app is hidden (minimised,
  /// another app in front) or paused.
  late final _lifecycle = AppLifecycleListener(
    onHide: () {
      _state.modules.suspend();
      for (final s in _state.services) {
        s.onHide();
      }
    },
    onShow: () {
      for (final s in _state.services) {
        s.onResume();
      }
    },
    onPause: () => _state.modules.suspend(),
  );

  @override
  void initState() {
    super.initState();
    _lifecycle;
    for (final s in _state.services) {
      s.start();
    }
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    _state.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AppScope(
      state: _state,
      child: ListenableBuilder(
        listenable: _state,
        builder: (context, _) {
          final t = _state.resolveTheme(_state.themeId);
          final built = t == null
              ? null
              : buildTheme(t.brightness, colors: t.colors);
          return MaterialApp(
            title: 'Synapse',
            navigatorKey: _state.capture.navigatorKey,
            debugShowCheckedModeBanner: false,
            theme: built ?? buildTheme(Brightness.light),
            darkTheme: built ?? buildTheme(Brightness.dark),
            themeMode: t == null
                ? ThemeMode.system
                : (t.brightness == Brightness.dark
                      ? ThemeMode.dark
                      : ThemeMode.light),
            home: const Shell(),
          );
        },
      ),
    );
  }
}
