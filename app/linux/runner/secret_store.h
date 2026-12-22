#ifndef RUNNER_SECRET_STORE_H_
#define RUNNER_SECRET_STORE_H_

#include <flutter_linux/flutter_linux.h>

// Registers the channel `synapse/secrets` (read/write/delete), backed by libsecret.
void secret_store_register(FlBinaryMessenger* messenger);

#endif  // RUNNER_SECRET_STORE_H_
