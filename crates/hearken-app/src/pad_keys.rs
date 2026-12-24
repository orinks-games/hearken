//! Controller keys: a pad input no game action uses can press a keyboard
//! key instead, so every key a game reads (a letter, a number, Home) can
//! be reached from the controller.
//!
//! Three layers give a pad input its key, the first that has one winning:
//! the player's own choice (Settings, Controller keys, saved as
//! `controller.keys`), the top screen's defaults ([`crate::State::pad_keys`]),
//! and the engine's, which put the arrow keys on the left stick. A player's
//! choice of "nothing" also wins, so a default can be taken off.
//!
//! A pad input a game action is bound to is never a key: the action wins.
//! The app turns a press of a pad input with a key into that key's press
//! and release before any screen sees it, with the typed character for a
//! letter or number, and keeps it held while the input is held, so a
//! screen reads it exactly as it reads the keyboard.

use std::collections::BTreeMap;

use crate::bindings::{key_saved_name, parse_key_name, PadChord};
use crate::input::{ControllerButton, Key};

/// A pad input and the key it presses.
pub type PadKey = (PadChord, Key);

/// The engine's defaults: the left stick is the arrow keys, and the left
/// trigger is Backspace, the key games use to take back or go back a step.
pub const ENGINE_PAD_KEYS: &[PadKey] = &[
    (PadChord::plain(ControllerButton::LeftStickUp), Key::Up),
    (PadChord::plain(ControllerButton::LeftStickDown), Key::Down),
    (PadChord::plain(ControllerButton::LeftStickLeft), Key::Left),
    (
        PadChord::plain(ControllerButton::LeftStickRight),
        Key::Right,
    ),
    (
        PadChord::plain(ControllerButton::LeftTrigger),
        Key::Backspace,
    ),
];

/// The keys Left and Right step through on a Controller keys row, after
/// "nothing". Any other key can still be chosen from the keyboard.
pub const CHOOSABLE_KEYS: &[Key] = &[
    Key::A,
    Key::B,
    Key::C,
    Key::D,
    Key::E,
    Key::F,
    Key::G,
    Key::H,
    Key::I,
    Key::J,
    Key::K,
    Key::L,
    Key::M,
    Key::N,
    Key::O,
    Key::P,
    Key::Q,
    Key::R,
    Key::S,
    Key::T,
    Key::U,
    Key::V,
    Key::W,
    Key::X,
    Key::Y,
    Key::Z,
    Key::Num0,
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Space,
    Key::Tab,
    Key::Return,
    Key::Backspace,
    Key::Delete,
    Key::Insert,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
];

/// Why a pad input cannot press a key: it already has a fixed job.
pub fn pad_input_reason(chord: &PadChord) -> Option<&'static str> {
    use ControllerButton as B;
    match chord.button {
        B::Guide => Some("the guide button belongs to the system"),
        B::Back => Some("Back reads help"),
        B::Start => Some("Start pauses and goes back"),
        B::RightShoulder => Some("the right bumper is the second layer"),
        _ if chord.modified => None,
        B::A => Some("A chooses"),
        B::B => Some("B goes back"),
        B::DPadUp | B::DPadDown | B::DPadLeft | B::DPadRight => Some("the D-pad moves"),
        _ => None,
    }
}

/// Why a key cannot be put on a pad input.
pub fn key_reason(key: Key) -> Option<&'static str> {
    match key {
        Key::Escape => Some("Escape goes back"),
        Key::F1 => Some("F1 is help"),
        Key::F2 => Some("F2 stops speech"),
        Key::LCtrl | Key::RCtrl | Key::LShift | Key::RShift | Key::LAlt | Key::RAlt => {
            Some("a modifier key cannot be used")
        }
        Key::Other(_) => Some("that key cannot be used"),
        _ => None,
    }
}

/// The character a key types, for a screen that reads text: letters and
/// numbers, lower case, and the space.
pub fn typed_char(key: Key) -> Option<char> {
    let name = key_saved_name(key)?;
    match key {
        Key::Space => Some(' '),
        _ if name.len() == 1 => name.chars().next(),
        _ => None,
    }
}

/// The player's changes to the controller keys. Only changes are kept:
/// an input left alone takes the screen's or the engine's default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PadKeys {
    moved: Vec<(PadChord, Option<Key>)>,
}

impl PadKeys {
    /// The table the settings file describes. An entry that does not read,
    /// or that names a fixed input or key, is skipped.
    pub fn from_saved(saved: &BTreeMap<String, String>) -> Self {
        let mut out = PadKeys::default();
        for (input, key) in saved {
            let Some(chord) = PadChord::parse(input) else {
                continue;
            };
            if pad_input_reason(&chord).is_some() {
                continue;
            }
            let key = if key.is_empty() {
                None
            } else {
                match parse_key_name(key) {
                    Some(key) if key_reason(key).is_none() => Some(key),
                    _ => continue,
                }
            };
            out.moved.push((chord, key));
        }
        out
    }

    /// Write the changes into `saved`, replacing what it held. "Nothing"
    /// is stored as an empty key.
    pub fn store(&self, saved: &mut BTreeMap<String, String>) {
        saved.clear();
        for (chord, key) in &self.moved {
            let key = match key {
                Some(key) => match key_saved_name(*key) {
                    Some(name) => name.to_string(),
                    None => continue,
                },
                None => String::new(),
            };
            saved.insert(chord.saved(), key);
        }
    }

    /// The player's own choice for `chord`: `Some(None)` when they chose
    /// nothing, `None` when they left it alone.
    pub fn choice(&self, chord: PadChord) -> Option<Option<Key>> {
        self.moved
            .iter()
            .find(|(c, _)| *c == chord)
            .map(|(_, key)| *key)
    }

    /// The default `chord` has on a screen with `screen` defaults.
    pub fn default_key(chord: PadChord, screen: &[PadKey]) -> Option<Key> {
        screen
            .iter()
            .chain(ENGINE_PAD_KEYS)
            .find(|(c, _)| *c == chord)
            .map(|(_, key)| *key)
    }

    /// The key `chord` presses on a screen with `screen` defaults.
    pub fn key(&self, chord: PadChord, screen: &[PadKey]) -> Option<Key> {
        match self.choice(chord) {
            Some(choice) => choice,
            None => Self::default_key(chord, screen),
        }
    }

    /// Put `key` (or nothing) on `chord`. A choice equal to the default is
    /// dropped, so the input follows its default again.
    pub fn set(&mut self, chord: PadChord, key: Option<Key>, screen: &[PadKey]) {
        self.moved.retain(|(c, _)| *c != chord);
        if Self::default_key(chord, screen) != key {
            self.moved.push((chord, key));
        }
    }

    /// Keep `chord` on the player's list, as nothing, when it has no key
    /// of its own yet: a row the player just added.
    pub fn add(&mut self, chord: PadChord, screen: &[PadKey]) {
        if self.choice(chord).is_none() && Self::default_key(chord, screen).is_none() {
            self.moved.push((chord, None));
        }
    }

    /// Every input back on its default.
    pub fn reset(&mut self) {
        self.moved.clear();
    }

    /// True when the player changed nothing.
    pub fn is_default(&self) -> bool {
        self.moved.is_empty()
    }

    /// The pad inputs to list on a screen with `screen` defaults: every one
    /// with a key, and every one the player chose nothing for, in button
    /// order with the plain layer first.
    pub fn listed(&self, screen: &[PadKey]) -> Vec<PadChord> {
        let mut out = Vec::new();
        for modified in [false, true] {
            for button in list_order() {
                let chord = PadChord { button, modified };
                if self.choice(chord).is_some() || Self::default_key(chord, screen).is_some() {
                    out.push(chord);
                }
            }
        }
        out
    }

    /// The pad input that presses `key` on a screen with `screen`
    /// defaults, the plain layer first.
    pub fn input_for(&self, key: Key, screen: &[PadKey]) -> Option<PadChord> {
        self.listed(screen)
            .into_iter()
            .find(|chord| self.key(*chord, screen) == Some(key))
    }
}

/// Every pad input in the order the Controller keys list shows it: each
/// stick's directions then its click, the triggers, the bumpers, the face
/// buttons, then the rest.
fn list_order() -> Vec<ControllerButton> {
    use ControllerButton as B;
    let first = [
        B::LeftStickUp,
        B::LeftStickRight,
        B::LeftStickDown,
        B::LeftStickLeft,
        B::LeftStick,
        B::RightStickUp,
        B::RightStickRight,
        B::RightStickDown,
        B::RightStickLeft,
        B::RightStick,
        B::LeftTrigger,
        B::RightTrigger,
        B::LeftShoulder,
        B::RightShoulder,
        B::A,
        B::B,
        B::X,
        B::Y,
    ];
    let mut out = first.to_vec();
    out.extend(crate::bindings::names::pad_buttons().filter(|b| !first.contains(b)));
    out
}
