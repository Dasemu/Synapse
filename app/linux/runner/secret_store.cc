#include "secret_store.h"

#include <libsecret/secret.h>

// Every libsecret call is asynchronous: the Secret Service may show an unlock prompt, and the
// UI thread must not block on it. Each callback owns one reference to the method call.

static const SecretSchema* secret_schema() {
  static const SecretSchema schema = {
      "dev.dasemu.synapse.secret",
      SECRET_SCHEMA_NONE,
      {{"name", SECRET_SCHEMA_ATTRIBUTE_STRING},
       {nullptr, SECRET_SCHEMA_ATTRIBUTE_STRING}},
      // Reserved fields.
      0, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr};
  return &schema;
}

static void respond(FlMethodCall* call, FlMethodResponse* response) {
  g_autoptr(FlMethodResponse) owned = response;
  g_autoptr(GError) error = nullptr;
  if (!fl_method_call_respond(call, owned, &error)) {
    g_warning("synapse/secrets: %s", error->message);
  }
  g_object_unref(call);
}

static FlMethodResponse* success(FlValue* value) {
  return FL_METHOD_RESPONSE(fl_method_success_response_new(value));
}

static FlMethodResponse* failure(const GError* error) {
  g_autofree gchar* message = g_strdup_printf(
      "No usable secret service (is a keyring running and unlocked?): %s",
      error->message);
  return FL_METHOD_RESPONSE(
      fl_method_error_response_new("keystore", message, nullptr));
}

static void on_lookup(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(GError) error = nullptr;
  gchar* password = secret_password_lookup_finish(result, &error);
  if (error != nullptr) {
    respond(FL_METHOD_CALL(data), failure(error));
    return;
  }
  g_autoptr(FlValue) value = password == nullptr ? fl_value_new_null()
                                                 : fl_value_new_string(password);
  secret_password_free(password);
  respond(FL_METHOD_CALL(data), success(value));
}

static void on_store(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(GError) error = nullptr;
  secret_password_store_finish(result, &error);
  respond(FL_METHOD_CALL(data),
          error != nullptr ? failure(error) : success(nullptr));
}

static void on_clear(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(GError) error = nullptr;
  // FALSE without an error only means there was nothing to delete.
  secret_password_clear_finish(result, &error);
  respond(FL_METHOD_CALL(data),
          error != nullptr ? failure(error) : success(nullptr));
}

static const gchar* string_arg(FlValue* args, const gchar* key) {
  if (args == nullptr || fl_value_get_type(args) != FL_VALUE_TYPE_MAP) {
    return nullptr;
  }
  FlValue* value = fl_value_lookup_string(args, key);
  if (value == nullptr || fl_value_get_type(value) != FL_VALUE_TYPE_STRING) {
    return nullptr;
  }
  return fl_value_get_string(value);
}

static void method_call_cb(FlMethodChannel*, FlMethodCall* call, gpointer) {
  const gchar* method = fl_method_call_get_name(call);
  FlValue* args = fl_method_call_get_args(call);
  const gchar* name = string_arg(args, "name");
  const gchar* value = string_arg(args, "value");
  const bool read = g_strcmp0(method, "read") == 0;
  const bool write = g_strcmp0(method, "write") == 0;
  const bool remove = g_strcmp0(method, "delete") == 0;
  g_object_ref(call);

  if (!read && !write && !remove) {
    respond(call, FL_METHOD_RESPONSE(fl_method_not_implemented_response_new()));
  } else if (name == nullptr || (write && value == nullptr)) {
    respond(call, FL_METHOD_RESPONSE(fl_method_error_response_new(
                      "bad_args", "missing argument", nullptr)));
  } else if (read) {
    secret_password_lookup(secret_schema(), nullptr, on_lookup, call, "name",
                           name, nullptr);
  } else if (write) {
    g_autofree gchar* label = g_strdup_printf("Synapse: %s", name);
    secret_password_store(secret_schema(), SECRET_COLLECTION_DEFAULT, label,
                          value, nullptr, on_store, call, "name", name, nullptr);
  } else {
    secret_password_clear(secret_schema(), nullptr, on_clear, call, "name",
                          name, nullptr);
  }
}

void secret_store_register(FlBinaryMessenger* messenger) {
  // Kept alive for the whole process: disposing a channel removes its handler.
  static FlMethodChannel* channel = nullptr;
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_clear_object(&channel);
  channel = fl_method_channel_new(messenger, "synapse/secrets",
                                  FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, method_call_cb, nullptr,
                                            nullptr);
}
