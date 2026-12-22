import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'keymap.dart';

/// A key press as the block editor sees it, with everything needed to run it later: by then
/// the modifiers may have been released.
class HeldKey {
  const HeldKey(
    this.key, {
    this.shift = false,
    this.ctrl = false,
    this.alt = false,
    this.typed,
    this.accent,
    this.intent,
  });

  final LogicalKeyboardKey key;
  final bool shift;
  final bool ctrl;
  final bool alt;

  /// Text the key inserts, if any.
  final String? typed;

  /// The accent of a dead key, which joins the next character.
  final String? accent;

  /// What the app's shortcuts do with the key (caret movement, deletion, undo, paste...).
  final Intent? intent;

  Combo get combo => Combo(key, ctrl: ctrl, shift: shift, alt: alt);
}

/// Accents of the GTK dead keys, by key value (`GDK_KEY_dead_*`).
const deadKeyAccents = {
  0xfe50: '`',
  0xfe51: '´',
  0xfe52: '^',
  0xfe53: '~',
  0xfe57: '¨',
  0xfe58: '°',
  0xfe5a: 'ˇ',
  0xfe5b: '¸',
};

/// Letters each accent joins, followed by the result.
const _accented = {
  '`': 'aàeèiìoònǹuù',
  '´': 'aácćeégǵiílĺnńoórŕsśuúwẃyýzź',
  '^': 'aâcĉeêgĝhĥiîjĵoôsŝuûwŵyŷ',
  '~': 'aãeẽiĩnñoõuũyỹ',
  '¨': 'aäeëiïoöuüwẅyÿ',
  '°': 'aåuů',
  'ˇ': 'cčdďeěnňrřsštťzž',
  '¸': 'cçgģkķlļnņrŗsştţ',
};

/// What a dead key followed by `typed` inserts.
String withAccent(String accent, String typed) {
  if (typed == ' ' || typed == accent) return accent;
  final pairs = _accented[accent] ?? '';
  final lower = typed.toLowerCase();
  for (var i = 0; i < pairs.length; i += 2) {
    if (pairs[i] != lower) continue;
    return typed == lower ? pairs[i + 1] : pairs[i + 1].toUpperCase();
  }
  return '$accent$typed';
}
