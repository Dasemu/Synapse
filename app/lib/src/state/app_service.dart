import 'package:flutter/foundation.dart';

import 'app_state.dart';

/// Base of the per-feature controllers owned by [AppState].
abstract class AppService extends ChangeNotifier {
  AppService(this.app);

  final AppState app;

  /// Called once the app is running (timers, background work). Widget tests that build an
  /// [AppState] directly never call it.
  void start() {}

  /// The app was hidden (minimised) or paused.
  void onHide() {}

  /// The app is visible again.
  void onResume() {}
}
