#include "capture_channel.h"

#ifdef GDK_WINDOWING_X11
#include <X11/XKBlib.h>
#include <X11/Xlib.h>
#include <gdk/gdkx.h>
#endif

#include <cstring>

namespace {

// A second GApplication, unique unlike the main one, only so that `synapse --capture`
// can reach the running instance over D-Bus.
constexpr char kRemoteId[] = APPLICATION_ID ".capture";

FlMethodChannel* channel = nullptr;
GtkWindow* main_window = nullptr;
GApplication* remote = nullptr;
// A capture requested and not yet taken by Dart.
gboolean capture_pending = FALSE;

void request_capture(guint32 time) {
  capture_pending = TRUE;
  if (main_window != nullptr) {
    gtk_window_present_with_time(main_window, time);
  }
  if (channel != nullptr) {
    fl_method_channel_invoke_method(channel, "pending", nullptr, nullptr, nullptr,
                                    nullptr);
  }
}

#ifdef GDK_WINDOWING_X11
// Lock keys must not stop the hotkey: grab every combination of Caps and Num Lock.
constexpr unsigned kLocks[] = {0, LockMask, Mod2Mask, LockMask | Mod2Mask};

int grabbed_keycode = 0;
unsigned grabbed_modifiers = 0;

GdkFilterReturn key_filter(GdkXEvent* xevent, GdkEvent*, gpointer) {
  XEvent* event = static_cast<XEvent*>(xevent);
  if (grabbed_keycode == 0 || event->type != KeyPress) {
    return GDK_FILTER_CONTINUE;
  }
  unsigned state =
      event->xkey.state & (ShiftMask | ControlMask | Mod1Mask | Mod4Mask);
  if (static_cast<int>(event->xkey.keycode) != grabbed_keycode ||
      state != grabbed_modifiers) {
    return GDK_FILTER_CONTINUE;
  }
  request_capture(event->xkey.time);
  return GDK_FILTER_REMOVE;
}

// The X display, or null where a global grab cannot work (Wayland, XWayland).
Display* x_display() {
  GdkDisplay* display = gdk_display_get_default();
  if (!GDK_IS_X11_DISPLAY(display) || g_getenv("WAYLAND_DISPLAY") != nullptr) {
    return nullptr;
  }
  return gdk_x11_display_get_xdisplay(display);
}

void ungrab() {
  Display* display = x_display();
  if (display == nullptr || grabbed_keycode == 0) return;
  for (unsigned lock : kLocks) {
    XUngrabKey(display, grabbed_keycode, grabbed_modifiers | lock,
               DefaultRootWindow(display));
  }
  grabbed_keycode = 0;
}
#endif

FlMethodResponse* error(const char* code, const char* message) {
  return FL_METHOD_RESPONSE(
      fl_method_error_response_new(code, message, nullptr));
}

FlMethodResponse* success(FlValue* value) {
  return FL_METHOD_RESPONSE(fl_method_success_response_new(value));
}

#ifdef GDK_WINDOWING_X11
gboolean bool_arg(FlValue* args, const char* name) {
  FlValue* value = fl_value_lookup_string(args, name);
  return value != nullptr && fl_value_get_type(value) == FL_VALUE_TYPE_BOOL &&
         fl_value_get_bool(value);
}
#endif

FlMethodResponse* set_hotkey(FlValue* args) {
#ifdef GDK_WINDOWING_X11
  Display* display = x_display();
  if (display != nullptr) {
    if (args == nullptr || fl_value_get_type(args) != FL_VALUE_TYPE_MAP) {
      return error("invalid", "Missing hotkey");
    }
    FlValue* key = fl_value_lookup_string(args, "key");
    if (key == nullptr || fl_value_get_type(key) != FL_VALUE_TYPE_STRING) {
      return error("invalid", "Missing hotkey");
    }
    KeySym keysym = XStringToKeysym(fl_value_get_string(key));
    int keycode = keysym == NoSymbol ? 0 : XKeysymToKeycode(display, keysym);
    if (keycode == 0) return error("invalid", "This key cannot be used");

    ungrab();
    unsigned modifiers = (bool_arg(args, "ctrl") ? ControlMask : 0) |
                         (bool_arg(args, "shift") ? ShiftMask : 0) |
                         (bool_arg(args, "alt") ? Mod1Mask : 0);
    GdkDisplay* gdk_display = gdk_display_get_default();
    gdk_x11_display_error_trap_push(gdk_display);
    for (unsigned lock : kLocks) {
      XGrabKey(display, keycode, modifiers | lock, DefaultRootWindow(display),
               False, GrabModeAsync, GrabModeAsync);
    }
    XSync(display, False);
    grabbed_keycode = keycode;
    grabbed_modifiers = modifiers;
    if (gdk_x11_display_error_trap_pop(gdk_display) != 0) {
      ungrab();
      return error("in_use", "Another application already uses this hotkey");
    }
    return success(nullptr);
  }
#endif
  return error("unsupported",
               "Global hotkeys are not available on Wayland. Bind `synapse "
               "--capture` to a shortcut in your desktop settings instead.");
}

void method_call(FlMethodChannel*, FlMethodCall* call, gpointer) {
  const gchar* method = fl_method_call_get_name(call);
  g_autoptr(FlMethodResponse) response = nullptr;
  if (strcmp(method, "takePending") == 0) {
    g_autoptr(FlValue) result = fl_value_new_map();
    fl_value_set_string_take(result, "capture",
                             fl_value_new_bool(capture_pending));
    fl_value_set_string_take(result, "shares", fl_value_new_list());
    capture_pending = FALSE;
    response = success(result);
  } else if (strcmp(method, "setHotkey") == 0) {
    response = set_hotkey(fl_method_call_get_args(call));
  } else if (strcmp(method, "clearHotkey") == 0) {
#ifdef GDK_WINDOWING_X11
    ungrab();
#endif
    response = success(nullptr);
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }
  fl_method_call_respond(call, response, nullptr);
}

void remote_capture(GSimpleAction*, GVariant*, gpointer) {
  request_capture(GDK_CURRENT_TIME);
}

}  // namespace

gboolean capture_channel_forward(char** arguments) {
  capture_pending = g_strv_contains(arguments, "--capture");
  remote = g_application_new(kRemoteId, static_cast<GApplicationFlags>(0));
  g_autoptr(GSimpleAction) action = g_simple_action_new("capture", nullptr);
  g_signal_connect(action, "activate", G_CALLBACK(remote_capture), nullptr);
  g_action_map_add_action(G_ACTION_MAP(remote), G_ACTION(action));

  g_autoptr(GError) failure = nullptr;
  if (!g_application_register(remote, nullptr, &failure)) {
    // No session bus: the app still runs, without `--capture` for other processes.
    g_warning("Capture shortcut unavailable: %s", failure->message);
    g_clear_object(&remote);
    return FALSE;
  }
  if (!capture_pending || !g_application_get_is_remote(remote)) return FALSE;
  g_action_group_activate_action(G_ACTION_GROUP(remote), "capture", nullptr);
  g_dbus_connection_flush_sync(g_application_get_dbus_connection(remote),
                               nullptr, nullptr);
  return TRUE;
}

void capture_channel_register(FlView* view, GtkWindow* window) {
  main_window = window;
  g_signal_connect(window, "destroy", G_CALLBACK(gtk_widget_destroyed),
                   &main_window);
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "synapse/capture", FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, method_call, nullptr,
                                            nullptr);
#ifdef GDK_WINDOWING_X11
  if (x_display() != nullptr) {
    gdk_window_add_filter(gdk_get_default_root_window(), key_filter, nullptr);
  }
#endif
}
