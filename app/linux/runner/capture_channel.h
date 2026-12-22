#ifndef RUNNER_CAPTURE_CHANNEL_H_
#define RUNNER_CAPTURE_CHANNEL_H_

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

// The `synapse/capture` channel: an X11 global hotkey and `synapse --capture`.

// Handles `--capture` before the application starts. True when a running instance
// took the request, so this process must exit.
gboolean capture_channel_forward(char** arguments);

// Sets up the channel for `view`, inside `window`.
void capture_channel_register(FlView* view, GtkWindow* window);

#endif  // RUNNER_CAPTURE_CHANNEL_H_
