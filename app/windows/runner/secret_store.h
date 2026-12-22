#ifndef RUNNER_SECRET_STORE_H_
#define RUNNER_SECRET_STORE_H_

#include <flutter/binary_messenger.h>

// Registers the channel `synapse/secrets` (read/write/delete), backed by the Windows
// Credential Manager.
void RegisterSecretStore(flutter::BinaryMessenger* messenger);

#endif  // RUNNER_SECRET_STORE_H_
