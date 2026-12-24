#ifndef RUNNER_CLIPBOARD_CHANNEL_H_
#define RUNNER_CLIPBOARD_CHANNEL_H_

#include <flutter_linux/flutter_linux.h>

// Registers the channel `synapse/clipboard`: `readHtml` returns the clipboard's text/html
// bytes, or null when it has none.
void clipboard_channel_register(FlBinaryMessenger* messenger);

#endif  // RUNNER_CLIPBOARD_CHANNEL_H_
