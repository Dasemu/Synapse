# Releases

Every `vX.Y.Z` tag (each bump on `main`) runs `.github/workflows/release.yml`, on GitHub
Actions and Gitea Actions. It creates a draft release, each build job attaches its files, and
`publish` makes it public.

| File | Contents |
|---|---|
| `synapse-vX.Y.Z-linux-x86_64.tar.gz` | Linux app bundle (run `./synapse`) |
| `synapse-server-vX.Y.Z-linux-x86_64.tar.gz` | Sync server, static (musl) binary |
| `synapse-mcp-vX.Y.Z-linux-x86_64.tar.gz` | MCP stdio server, static (musl) binary |
| `synapse-vX.Y.Z-android-arm64.apk` | Android app, arm64-v8a, signed with your key |
| `synapse-vX.Y.Z-windows-x64.zip` | Windows app (unzip, run `synapse.exe`) |

The apps offer each new release to their users from these files, matched by name, and read their
own version from `--dart-define=SYNAPSE_VERSION` ([updates.md](updates.md)).

If the Linux app fails to build, the release stays a draft. A failed Android, server or Windows
job only leaves its file out; re-run the job to attach it (a re-run replaces files).

## CI builds

Besides `ci`, `.github/workflows/ci.yml` compiles the app for the other platforms on every push
and PR: `build-android` (arm64 APK, debug-signed, not published) and `build-windows`. The Windows
job follows the same rule as the release one (below).

## Windows

The Windows job does not block publication: the zip is attached when it finishes. It runs on
GitHub. On Gitea it is skipped unless the repository variable `WINDOWS_RUNNER` is `true`, which
needs a runner with the `windows-latest` label providing Git Bash, `curl`, Python, `7z`, the
Visual Studio C++ build tools and rustup. The app needs the Microsoft Visual C++
Redistributable on the target machine.

## Android signing

Without a keystore the workflow **does not build an APK** (it logs a warning); it never publishes
one signed with the debug key.

Create the key once and keep it (and its passwords) somewhere safe: Android only installs an
update signed with the same key. Never commit it.

```sh
keytool -genkeypair -v -keystore synapse-release.jks -storetype PKCS12 \
  -keyalg RSA -keysize 4096 -validity 10000 -alias synapse
```

`keytool` comes with the JDK; it asks for the keystore password, which in a PKCS12 store is also
the key password. Then add these Actions secrets to the repository:

| Secret | Value |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | output of `base64 -w0 synapse-release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | keystore password |
| `ANDROID_KEY_ALIAS` | `synapse` |
| `ANDROID_KEY_PASSWORD` | the same password |

The APK's `versionName` is `X.Y.Z` and its `versionCode` is `X*1000000 + Y*1000 + Z`, so Y and Z
must stay below 1000.

### Signing a local build

Create `app/android/key.properties` (git-ignored):

```properties
storeFile=/absolute/path/to/synapse-release.jks
storePassword=...
keyAlias=synapse
keyPassword=...
```

or set `SYNAPSE_ANDROID_KEYSTORE`, `SYNAPSE_ANDROID_KEYSTORE_PASSWORD`,
`SYNAPSE_ANDROID_KEY_ALIAS` and `SYNAPSE_ANDROID_KEY_PASSWORD`, which take precedence. With
neither, `flutter run --release` signs with the debug key.

Building needs the Android SDK (with command-line tools), JDK 21 or later and rustup; Gradle and
Cargokit install the NDK and the Rust target.
