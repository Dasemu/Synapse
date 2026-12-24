#include "clipboard_channel.h"

#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <cstdint>
#include <memory>
#include <vector>

namespace {

flutter::EncodableValue ReadHtml(HWND window) {
  const UINT format = RegisterClipboardFormatW(L"HTML Format");
  if (!IsClipboardFormatAvailable(format) || !OpenClipboard(window)) {
    return flutter::EncodableValue();
  }
  flutter::EncodableValue result;
  HANDLE handle = GetClipboardData(format);
  if (handle != nullptr) {
    const auto* data = static_cast<const uint8_t*>(GlobalLock(handle));
    if (data != nullptr) {
      result = flutter::EncodableValue(
          std::vector<uint8_t>(data, data + GlobalSize(handle)));
      GlobalUnlock(handle);
    }
  }
  CloseClipboard();
  return result;
}

}  // namespace

void RegisterClipboardChannel(flutter::BinaryMessenger* messenger,
                              HWND window) {
  // Lives as long as the app.
  static std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>>
      channel;
  channel = std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
      messenger, "synapse/clipboard",
      &flutter::StandardMethodCodec::GetInstance());
  channel->SetMethodCallHandler([window](const auto& call, auto result) {
    if (call.method_name() == "readHtml") {
      result->Success(ReadHtml(window));
    } else {
      result->NotImplemented();
    }
  });
}
