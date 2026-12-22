# Quick capture

Everything captured is appended to today's journal: text as written, a URL with a title as
`[title](url)`, an image as `![name](asset://<hash>)` (other files as a link), one block each.
Images and files are stored in the blob store first; if that fails, nothing is appended.

## In the app

`Ctrl+Shift+N` (rebindable in Settings) or Settings → Quick capture → "Capture now" opens a
dialog with a note or link, an optional title and images. `Ctrl+Enter` saves.

## Android: share to Synapse

Share text, a link or one or more images from any app and pick Synapse. The app opens and saves
it without asking. `ShareActivity` copies the content to the app's private inbox while it may
still read it; the copy is deleted only once it is in the graph. A share that could not be saved
stays there and is tried again when the app is opened or resumed.

## Desktop: global hotkey

Off by default. Settings → Quick capture → Global hotkey (`Ctrl+Alt+N` unless changed): it
raises the window and opens the dialog while Synapse is running. It needs Ctrl or Alt with a
letter, digit or Space, or one of F1 to F12.

| Platform | How |
|---|---|
| Windows | `RegisterHotKey` |
| Linux, X11 | `XGrabKey` |
| Linux, Wayland | No such API: use a desktop shortcut running `synapse --capture` |

`synapse --capture` (Linux) asks the running instance, over D-Bus (GApplication
`dev.dasemu.synapse.capture`), to open the dialog; with none running, it starts Synapse with the
dialog open. With several instances, the first one started gets it.

## Code

`app/lib/src/state/capture_controller.dart`, the `synapse/capture` channel
(`platform/capture.dart`), and in the runners `capture_channel.*` / `CaptureChannel.kt` and
`ShareActivity.kt`.

## Known limits

- No capture without the app running (no tray icon or background service).
- macOS and iOS have neither share target nor hotkey.
- The Android and Windows parts are compiled by CI but have not been tried on a device.
