/// A release newer than the running app.
class AvailableUpdate {
  const AvailableUpdate({
    required this.version,
    required this.pageUrl,
    this.installable = false,
  });

  final String version;

  /// Web page of the release.
  final String pageUrl;

  /// The app can download and install it; otherwise it can only tell the user.
  final bool installable;
}

enum InstallOutcome {
  /// Installed, or about to be: the app must quit ([UpdateBackend.restart]).
  restart,

  /// The system installer has taken over.
  handedOver,

  /// The user must first allow this app to install apps, then ask again.
  needsPermission,
}

/// Releases of the app. Null in [GraphServices] when unavailable.
abstract class UpdateBackend {
  /// The version that is running; empty in builds that are not a release, which are never
  /// updated.
  String get currentVersion;

  Future<AvailableUpdate?> check();

  /// Downloads and verifies the package of the release found by the last [check] and returns
  /// its path. [onProgress] gets the fraction downloaded, from 0 to 1.
  Future<String> download(void Function(double) onProgress);

  Future<InstallOutcome> install(String package);

  /// Called if the system installer gives up after [InstallOutcome.handedOver].
  set onInstallFailed(void Function(String message) listener);

  /// Quits, after [InstallOutcome.restart]; the new version starts by itself.
  Future<void> restart();

  /// Removes what an earlier update left behind.
  Future<void> cleanUp();

  void openPage(String url);
}
