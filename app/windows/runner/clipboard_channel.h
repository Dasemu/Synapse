#ifndef RUNNER_CLIPBOARD_CHANNEL_H_
#define RUNNER_CLIPBOARD_CHANNEL_H_

#include <flutter/binary_messenger.h>
#include <windows.h>

// Registers the channel `synapse/clipboard`: `readHtml` returns the clipboard's "HTML
// Format" bytes (CF_HTML), or null when it has none.
void RegisterClipboardChannel(flutter::BinaryMessenger* messenger,
                              HWND window);

#endif  // RUNNER_CLIPBOARD_CHANNEL_H_
