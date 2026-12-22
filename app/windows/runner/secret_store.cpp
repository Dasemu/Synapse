#include "secret_store.h"

#include <windows.h>
// wincred.h needs windows.h first.
#include <wincred.h>

#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <memory>
#include <string>

namespace {

using flutter::EncodableMap;
using flutter::EncodableValue;
using Result = flutter::MethodResult<EncodableValue>;

std::wstring TargetName(const std::string& name) {
  const std::string full = "Synapse/" + name;
  const int length = ::MultiByteToWideChar(CP_UTF8, 0, full.data(),
                                           static_cast<int>(full.size()),
                                           nullptr, 0);
  std::wstring wide(length, L'\0');
  ::MultiByteToWideChar(CP_UTF8, 0, full.data(), static_cast<int>(full.size()),
                        &wide[0], length);
  return wide;
}

const std::string* StringArg(const EncodableMap* args, const char* key) {
  if (args == nullptr) return nullptr;
  const auto it = args->find(EncodableValue(key));
  if (it == args->end()) return nullptr;
  return std::get_if<std::string>(&it->second);
}

void Fail(Result* result, DWORD error) {
  result->Error("keystore",
                "Credential Manager error " + std::to_string(error));
}

void Read(const std::wstring& target, Result* result) {
  PCREDENTIALW credential = nullptr;
  if (!::CredReadW(target.c_str(), CRED_TYPE_GENERIC, 0, &credential)) {
    const DWORD error = ::GetLastError();
    if (error == ERROR_NOT_FOUND) {
      result->Success(EncodableValue());
    } else {
      Fail(result, error);
    }
    return;
  }
  const std::string value(
      reinterpret_cast<const char*>(credential->CredentialBlob),
      credential->CredentialBlobSize);
  ::CredFree(credential);
  result->Success(EncodableValue(value));
}

void Write(std::wstring target, const std::string& value, Result* result) {
  CREDENTIALW credential = {};
  credential.Type = CRED_TYPE_GENERIC;
  credential.TargetName = &target[0];
  credential.CredentialBlobSize = static_cast<DWORD>(value.size());
  credential.CredentialBlob =
      reinterpret_cast<LPBYTE>(const_cast<char*>(value.data()));
  // This user on this machine only: not roamed.
  credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
  if (!::CredWriteW(&credential, 0)) {
    Fail(result, ::GetLastError());
    return;
  }
  result->Success();
}

void Delete(const std::wstring& target, Result* result) {
  if (!::CredDeleteW(target.c_str(), CRED_TYPE_GENERIC, 0)) {
    const DWORD error = ::GetLastError();
    if (error != ERROR_NOT_FOUND) {
      Fail(result, error);
      return;
    }
  }
  result->Success();
}

}  // namespace

void RegisterSecretStore(flutter::BinaryMessenger* messenger) {
  // The handler outlives this channel object: it is registered on the messenger.
  flutter::MethodChannel<EncodableValue> channel(
      messenger, "synapse/secrets",
      &flutter::StandardMethodCodec::GetInstance());
  channel.SetMethodCallHandler(
      [](const flutter::MethodCall<EncodableValue>& call,
         std::unique_ptr<Result> result) {
        const std::string& method = call.method_name();
        if (method != "read" && method != "write" && method != "delete") {
          result->NotImplemented();
          return;
        }
        const auto* args = std::get_if<EncodableMap>(call.arguments());
        const std::string* name = StringArg(args, "name");
        const std::string* value = StringArg(args, "value");
        if (name == nullptr || (method == "write" && value == nullptr)) {
          result->Error("bad_args", "missing argument");
          return;
        }
        if (method == "read") {
          Read(TargetName(*name), result.get());
        } else if (method == "write") {
          Write(TargetName(*name), *value, result.get());
        } else {
          Delete(TargetName(*name), result.get());
        }
      });
}
