import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../state/app_state.dart';
import '../state/capture_controller.dart';
import '../state/keymap.dart';
import '../theme/theme.dart';

/// Capture section of the settings view: the global hotkey on desktop, a note on Android.
class CaptureSettings extends StatelessWidget {
  const CaptureSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final app = AppScope.read(context);
    final capture = app.capture;
    final colors = context.colors;
    final muted = TextStyle(color: colors.muted);
    return ListenableBuilder(
      listenable: Listenable.merge([app, capture]),
      builder: (context, _) => Padding(
        padding: const EdgeInsets.only(bottom: 36),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Quick capture',
              style: Theme.of(context).textTheme.headlineSmall,
            ),
            const SizedBox(height: 4),
            Text(
              "Adds a note, link or image to today's journal."
              '${defaultTargetPlatform == TargetPlatform.android ? ' Share text or images from any app to Synapse.' : ''}',
              style: muted,
            ),
            const SizedBox(height: 8),
            TextButton.icon(
              onPressed: capture.openDialog,
              icon: const Icon(Icons.add_rounded, size: 18),
              label: const Text('Capture now'),
            ),
            if (CaptureController.hotkeySupported) ...[
              SwitchListTile(
                key: const ValueKey('capture-hotkey-enabled'),
                contentPadding: EdgeInsets.zero,
                title: const Text('Global hotkey'),
                subtitle: Text(
                  'Opens the capture dialog from any application while Synapse runs.',
                  style: muted,
                ),
                value: capture.hotkeyEnabled,
                onChanged: capture.setHotkeyEnabled,
              ),
              _HotkeyButton(capture: capture),
              if (capture.hotkeyError != null)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(
                    capture.hotkeyError!,
                    style: TextStyle(color: colors.ref),
                  ),
                ),
              if (defaultTargetPlatform == TargetPlatform.linux)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(
                    'You can also bind `synapse --capture` to a shortcut of your '
                    'desktop (the only way on Wayland).',
                    style: muted,
                  ),
                ),
            ],
          ],
        ),
      ),
    );
  }
}

/// Records the next key combination as the global hotkey; Escape cancels.
class _HotkeyButton extends StatefulWidget {
  const _HotkeyButton({required this.capture});
  final CaptureController capture;

  @override
  State<_HotkeyButton> createState() => _HotkeyButtonState();
}

class _HotkeyButtonState extends State<_HotkeyButton> {
  final _focus = FocusNode();
  bool _listening = false;

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  KeyEventResult _onKey(FocusNode _, KeyEvent e) {
    if (!_listening || e is! KeyDownEvent) return KeyEventResult.ignored;
    if (e.logicalKey != LogicalKeyboardKey.escape) {
      final keyboard = HardwareKeyboard.instance;
      final combo = Combo(
        e.logicalKey,
        ctrl: keyboard.isControlPressed,
        shift: keyboard.isShiftPressed,
        alt: keyboard.isAltPressed,
      );
      if (combo.isModifierOnly) return KeyEventResult.handled;
      widget.capture.setHotkey(combo);
    }
    setState(() => _listening = false);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => Focus(
    focusNode: _focus,
    onKeyEvent: _onKey,
    onFocusChange: (focused) {
      if (!focused && _listening) setState(() => _listening = false);
    },
    child: OutlinedButton(
      key: const ValueKey('capture-hotkey'),
      onPressed: () {
        setState(() => _listening = true);
        _focus.requestFocus();
      },
      child: Text(_listening ? 'Press keys…' : widget.capture.hotkey.label),
    ),
  );
}
