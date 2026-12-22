#include "capture_channel.h"

#include <flutter/standard_method_codec.h>

#include <string>

namespace {

// Any value in 0x0000..0xBFFF unused by this window.
constexpr int kHotkeyId = 0x5CA9;

using flutter::EncodableList;
using flutter::EncodableMap;
using flutter::EncodableValue;

bool BoolArg(const EncodableMap& args, const char* name) {
  auto it = args.find(EncodableValue(name));
  if (it == args.end()) return false;
  const bool* value = std::get_if<bool>(&it->second);
  return value != nullptr && *value;
}

// Virtual-key code of "a".."z", "0".."9", "space" or "F1".."F12"; 0 for others.
UINT VirtualKey(const std::string& key) {
  if (key == "space") return VK_SPACE;
  if (key.size() == 1) {
    char c = key[0];
    if (c >= 'a' && c <= 'z') return static_cast<UINT>(c - 'a' + 'A');
    if (c >= '0' && c <= '9') return static_cast<UINT>(c);
    return 0;
  }
  if (key.size() >= 2 && key.size() <= 3 && key[0] == 'F') {
    int n = 0;
    for (size_t i = 1; i < key.size(); i++) {
      if (key[i] < '0' || key[i] > '9') return 0;
      n = n * 10 + (key[i] - '0');
    }
    if (n >= 1 && n <= 12) return static_cast<UINT>(VK_F1 + n - 1);
  }
  return 0;
}

}  // namespace

CaptureChannel::CaptureChannel(flutter::BinaryMessenger* messenger, HWND window)
    : window_(window),
      channel_(std::make_unique<flutter::MethodChannel<EncodableValue>>(
          messenger, "synapse/capture",
          &flutter::StandardMethodCodec::GetInstance())) {
  channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    HandleCall(call, std::move(result));
  });
}

CaptureChannel::~CaptureChannel() {
  Unregister();
  channel_->SetMethodCallHandler(nullptr);
}

bool CaptureChannel::HandleMessage(UINT message, WPARAM wparam) {
  if (message != WM_HOTKEY || wparam != static_cast<WPARAM>(kHotkeyId)) {
    return false;
  }
  pending_ = true;
  if (::IsIconic(window_)) ::ShowWindow(window_, SW_RESTORE);
  ::SetForegroundWindow(window_);
  channel_->InvokeMethod("pending", nullptr);
  return true;
}

void CaptureChannel::Unregister() {
  if (registered_) ::UnregisterHotKey(window_, kHotkeyId);
  registered_ = false;
}

void CaptureChannel::HandleCall(
    const flutter::MethodCall<EncodableValue>& call,
    std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
  if (call.method_name() == "takePending") {
    EncodableMap pending{
        {EncodableValue("capture"), EncodableValue(pending_)},
        {EncodableValue("shares"), EncodableValue(EncodableList{})},
    };
    pending_ = false;
    result->Success(EncodableValue(pending));
  } else if (call.method_name() == "setHotkey") {
    const auto* args = std::get_if<EncodableMap>(call.arguments());
    UINT key = 0;
    if (args != nullptr) {
      auto it = args->find(EncodableValue("key"));
      if (it != args->end()) {
        const auto* name = std::get_if<std::string>(&it->second);
        if (name != nullptr) key = VirtualKey(*name);
      }
    }
    if (key == 0) {
      result->Error("invalid", "This key cannot be used");
      return;
    }
    UINT modifiers = MOD_NOREPEAT;
    if (BoolArg(*args, "ctrl")) modifiers |= MOD_CONTROL;
    if (BoolArg(*args, "shift")) modifiers |= MOD_SHIFT;
    if (BoolArg(*args, "alt")) modifiers |= MOD_ALT;
    Unregister();
    registered_ = ::RegisterHotKey(window_, kHotkeyId, modifiers, key) != 0;
    if (registered_) {
      result->Success();
    } else {
      result->Error("in_use", "Another application already uses this hotkey");
    }
  } else if (call.method_name() == "clearHotkey") {
    Unregister();
    result->Success();
  } else {
    result->NotImplemented();
  }
}
