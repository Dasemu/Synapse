#include "clipboard_channel.h"

#include <gtk/gtk.h>

#include <cstring>

static void respond(FlMethodCall* call, FlMethodResponse* response) {
  g_autoptr(GError) error = nullptr;
  if (!fl_method_call_respond(call, response, &error)) {
    g_warning("clipboard: %s", error->message);
  }
}

static void html_received(GtkClipboard* clipboard, GtkSelectionData* data,
                          gpointer user_data) {
  g_autoptr(FlMethodCall) call = FL_METHOD_CALL(user_data);
  gint length = gtk_selection_data_get_length(data);
  g_autoptr(FlValue) value =
      length > 0 ? fl_value_new_uint8_list(gtk_selection_data_get_data(data),
                                           length)
                 : fl_value_new_null();
  g_autoptr(FlMethodResponse) response =
      FL_METHOD_RESPONSE(fl_method_success_response_new(value));
  respond(call, response);
}

static void method_call_cb(FlMethodChannel* channel, FlMethodCall* call,
                           gpointer user_data) {
  if (strcmp(fl_method_call_get_name(call), "readHtml") != 0) {
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
    respond(call, response);
    return;
  }
  // Asynchronous: the owner of the selection is another program.
  gtk_clipboard_request_contents(
      gtk_clipboard_get(GDK_SELECTION_CLIPBOARD),
      gdk_atom_intern_static_string("text/html"), html_received,
      g_object_ref(call));
}

void clipboard_channel_register(FlBinaryMessenger* messenger) {
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  // Lives as long as the app.
  FlMethodChannel* channel = fl_method_channel_new(
      messenger, "synapse/clipboard", FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, method_call_cb, nullptr,
                                            nullptr);
}
