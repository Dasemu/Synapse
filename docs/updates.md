# App updates

Release builds look for a newer release of the app at start and once a day, offer to install it
where they can, and otherwise say that it is there. The sync server is updated separately
(`docs/server.md`).

## What the user sees

- A banner under the top bar: **Update**, or **Download** (opens the release page) where the app
  cannot update itself. **Later** silences that version; the next one is announced again.
- Settings → Updates: the running version, **Check now**, and a switch to stop the automatic
  checks.

Nothing is downloaded or installed without pressing **Update**.

## How it installs

| Platform | What **Update** does |
|---|---|
| Linux | Replaces the files of the unpacked bundle and restarts. |
| Windows | Quits, a PowerShell script replaces the files of the unzipped folder, and the app starts again. |
| Android | Hands the APK to the system installer, which asks for confirmation. The first time, Android also asks to allow Synapse to install apps. |

On desktop only the files of the package are replaced: anything else in that folder stays, and
if a file cannot be replaced, all of them are put back. The notes are not in that folder.

It only offers **Download** when:

- the app is in a folder the user cannot write to (installed system-wide), or is not an
  unpacked release;
- the release has no package for the device (the Windows zip is attached a while after the
  release is published), or GitHub gives no SHA-256 for it.

Android refuses an APK signed with another key than the installed app, for instance over a
locally built one.

## Where it looks

`https://api.github.com/repos/Dasemu/Synapse/releases/latest` (`crates/synapse-update`), so
drafts and pre-releases are never offered. The request carries no information about the user or
the notes. The download is checked against the size and SHA-256 that GitHub publishes for the
file.

The running version comes from `--dart-define=SYNAPSE_VERSION=X.Y.Z`, which `release.yml`
passes. Builds without it (`flutter run`, CI) never check.
