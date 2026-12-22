#ifndef RUNNER_CAPTURE_CHANNEL_H_
#define RUNNER_CAPTURE_CHANNEL_H_

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>

// The `synapse/capture` channel: a system-wide hotkey (RegisterHotKey).
class CaptureChannel {
 public:
  CaptureChannel(flutter::BinaryMessenger* messenger, HWND window);
  ~CaptureChannel();

  CaptureChannel(const CaptureChannel&) = delete;
  CaptureChannel& operator=(const CaptureChannel&) = delete;

  // True when the window message was the hotkey.
  bool HandleMessage(UINT message, WPARAM wparam);

 private:
  void HandleCall(
      const flutter::MethodCall<flutter::EncodableValue>& call,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result);
  void Unregister();

  HWND window_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  bool registered_ = false;
  // The hotkey was pressed and Dart has not taken it yet.
  bool pending_ = false;
};

#endif  // RUNNER_CAPTURE_CHANNEL_H_
