import 'package:synapse/src/backend/update_backend.dart';

class FakeUpdates implements UpdateBackend {
  @override
  String currentVersion = '1.4.0';

  String? latest = '1.5.0';
  bool installable = true;
  String? downloadError;
  InstallOutcome outcome = InstallOutcome.restart;
  final log = <String>[];

  @override
  Future<AvailableUpdate?> check() async => latest == null
      ? null
      : AvailableUpdate(
          version: latest!,
          pageUrl: 'https://example.test/$latest',
          installable: installable,
        );

  @override
  Future<String> download(void Function(double) onProgress) async {
    log.add('download');
    if (downloadError != null) throw Exception(downloadError);
    onProgress(0.5);
    return 'package';
  }

  @override
  Future<InstallOutcome> install(String package) async {
    log.add('install $package');
    return outcome;
  }

  @override
  set onInstallFailed(void Function(String message) listener) {}

  @override
  Future<void> restart() async => log.add('restart');

  @override
  Future<void> cleanUp() async {}

  @override
  void openPage(String url) => log.add('open $url');
}
