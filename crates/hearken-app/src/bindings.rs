//! Rebindable controls: the game's actions, the keys and pad buttons they
//! are on, and the player's changes to them, saved in `settings.json`.
//!
//! Menu keys, Escape, Enter, F1 and F2 belong to the engine and never move;
//! a game keeps more for itself through [`Action::reserved_key`] and
//! [`Action::reserved_pad`]. The game's reason is asked first, so its
//! wording wins over the engine's; a game that names every key it keeps,
//! the engine's among them, can turn the engine's list off with
//! [`Action::keeps_engine_reserved`].
//!
//! Extracted from Freight Fate (commit c5d3ef8d), `bindings.rs`, with its
//! driving actions replaced by a game-supplied [`Action`] type.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::held_keys::HeldKeys;
use crate::input::{ControllerButton, Key, Mods};
use crate::touch::Gesture;

pub(crate) mod names;

pub use names::{key_saved_name, key_spoken_name, pad_button_short_name, parse_key_name};

/// One control a player can move to another key or button. Usually a
/// plain enum; `all` gives the order the rebinding screen lists them in.
pub trait Action: Copy + Eq + Hash + Debug + 'static {
    /// Every action, in the order the rebinding screen lists them.
    fn all() -> &'static [Self];
    /// The id the settings file stores. Never change one a release has
    /// shipped: players' saved bindings are keyed by it.
    fn id(self) -> &'static str;
    /// What the control does, as the rebinding screen reads it.
    fn label(self) -> &'static str;
    /// The keys that trigger it until the player moves it. Empty: not on
    /// the keyboard. Once moved, a control has exactly one key.
    fn default_keys(self) -> &'static [Chord];
    /// The pad buttons that trigger it until the player moves it. Empty:
    /// not on the controller.
    fn default_pad(self) -> &'static [PadChord] {
        &[]
    }
    /// The touch gestures that trigger it. Empty (the default): not on the
    /// touch screen. Keep the set small: the action used most gets the
    /// simplest gesture, a double tap or a one-finger flick. A swipe and
    /// hold (`Gesture::hold`) is a control that is held, as a held key is;
    /// an action with a flick and no hold in that direction gets the flick
    /// again and again while the swipe is held. The two-finger tap stops
    /// speech and cannot be bound.
    fn default_gestures(self) -> &'static [Gesture] {
        &[]
    }
    /// A key the game keeps for itself, with the reason the rebinding
    /// screen gives. Asked before the engine's own list, so a game can word
    /// the engine's keys its own way ("Escape is the pause menu").
    fn reserved_key(_chord: &Chord) -> Option<&'static str> {
        None
    }
    /// A pad button the game keeps for itself, likewise.
    fn reserved_pad(_chord: &PadChord) -> Option<&'static str> {
        None
    }
    /// A touch gesture the game keeps for itself, likewise.
    fn reserved_gesture(_gesture: Gesture) -> Option<&'static str> {
        None
    }
    /// Whether the engine's own reserved keys and buttons
    /// ([`reserved_key_reason`], [`reserved_pad_reason`]) still apply after
    /// the game's. A game returns false only when its `reserved_key` and
    /// `reserved_pad` already keep every key its screens need, Escape and
    /// Enter included: the engine then refuses nothing on its own.
    fn keeps_engine_reserved() -> bool {
        true
    }
}

/// Why `chord` cannot be chosen for a game's action: the game's reason
/// first, then the engine's unless the game turned them off.
pub fn key_reason<A: Action>(chord: &Chord) -> Option<&'static str> {
    A::reserved_key(chord).or_else(|| {
        if A::keeps_engine_reserved() {
            reserved_key_reason(chord)
        } else {
            None
        }
    })
}

/// Why a pad chord cannot be chosen for a game's action, likewise.
pub fn pad_reason<A: Action>(chord: &PadChord) -> Option<&'static str> {
    A::reserved_pad(chord).or_else(|| {
        if A::keeps_engine_reserved() {
            reserved_pad_reason(chord)
        } else {
            None
        }
    })
}

/// Why a touch gesture cannot be chosen for a game's action, likewise.
pub fn gesture_reason<A: Action>(gesture: Gesture) -> Option<&'static str> {
    A::reserved_gesture(gesture).or_else(|| {
        if A::keeps_engine_reserved() {
            reserved_gesture_reason(gesture)
        } else {
            None
        }
    })
}

/// The actions of a game with nothing to rebind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoAction {}

impl Action for NoAction {
    fn all() -> &'static [Self] {
        &[]
    }
    fn id(self) -> &'static str {
        match self {}
    }
    fn label(self) -> &'static str {
        match self {}
    }
    fn default_keys(self) -> &'static [Chord] {
        match self {}
    }
}

/// A key with the modifiers held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: Key,
    pub mods: Mods,
}

impl Chord {
    pub const fn plain(key: Key) -> Chord {
        Chord {
            key,
            mods: Mods::NONE,
        }
    }

    pub const fn shift(key: Key) -> Chord {
        Chord {
            key,
            mods: Mods::SHIFT,
        }
    }

    pub const fn alt(key: Key) -> Chord {
        Chord {
            key,
            mods: Mods::ALT,
        }
    }

    /// The chord as a player hears it: "Alt J", "the Up arrow", "T".
    pub fn spoken(&self) -> String {
        let mut out = String::new();
        if self.mods.ctrl {
            out.push_str("Control ");
        }
        if self.mods.alt {
            out.push_str("Alt ");
        }
        if self.mods.shift {
            out.push_str("Shift ");
        }
        out.push_str(&key_spoken_name(self.key));
        out
    }

    /// The chord as the settings file stores it: "alt+j", "up", "shift+k".
    pub fn saved(&self) -> Option<String> {
        let key = key_saved_name(self.key)?;
        let mut out = String::new();
        if self.mods.ctrl {
            out.push_str("ctrl+");
        }
        if self.mods.alt {
            out.push_str("alt+");
        }
        if self.mods.shift {
            out.push_str("shift+");
        }
        out.push_str(key);
        Some(out)
    }

    pub fn parse(text: &str) -> Option<Chord> {
        let mut mods = Mods::NONE;
        let mut key = None;
        for part in text.split('+') {
            match part {
                "ctrl" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                name => key = Some(parse_key_name(name)?),
            }
        }
        key.map(|key| Chord { key, mods })
    }
}

/// A pad button, on the plain layer or with the right bumper held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PadChord {
    pub button: ControllerButton,
    pub modified: bool,
}

impl PadChord {
    pub const fn plain(button: ControllerButton) -> PadChord {
        PadChord {
            button,
            modified: false,
        }
    }

    pub const fn modified(button: ControllerButton) -> PadChord {
        PadChord {
            button,
            modified: true,
        }
    }

    /// As a prompt names it: "the A button", "D-pad down", "right bumper
    /// plus Y".
    pub fn spoken(&self) -> String {
        let short = pad_button_short_name(self.button);
        if self.modified {
            format!("right bumper plus {short}")
        } else if matches!(
            self.button,
            ControllerButton::A | ControllerButton::B | ControllerButton::X | ControllerButton::Y
        ) {
            format!("the {short} button")
        } else {
            short.to_string()
        }
    }

    pub fn saved(&self) -> String {
        let name = names::pad_button_saved_name(self.button);
        if self.modified {
            format!("mod+{name}")
        } else {
            name.to_string()
        }
    }

    pub fn parse(text: &str) -> Option<PadChord> {
        let (modified, name) = match text.strip_prefix("mod+") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        names::parse_pad_button_name(name).map(|button| PadChord { button, modified })
    }
}

/// Why the engine will not let a key be chosen, as the rebinding screen
/// says it.
pub fn reserved_key_reason(chord: &Chord) -> Option<&'static str> {
    match chord.key {
        Key::Escape => Some("Escape goes back"),
        Key::F1 => Some("F1 is help"),
        Key::F2 => Some("F2 stops speech"),
        Key::LCtrl | Key::RCtrl | Key::LShift | Key::RShift | Key::LAlt | Key::RAlt => {
            Some("a modifier key on its own cannot be a shortcut")
        }
        Key::Other(_) => Some("that key cannot be used"),
        // Menus choose on a bare Enter; with a modifier it is free.
        Key::Return | Key::KpEnter if chord.mods == Mods::NONE => Some("Enter chooses"),
        _ => None,
    }
}

/// Why the engine will not let a pad button be chosen, as the rebinding
/// screen says it.
pub fn reserved_pad_reason(chord: &PadChord) -> Option<&'static str> {
    match chord.button {
        ControllerButton::Guide => Some("the guide button belongs to the system"),
        ControllerButton::Back => Some("Back reads help"),
        ControllerButton::Start => Some("Start pauses and goes back"),
        ControllerButton::RightShoulder => Some("the right bumper is the second layer"),
        _ => None,
    }
}

/// Why the engine will not let a touch gesture be chosen, as the rebinding
/// screen says it.
pub fn reserved_gesture_reason(gesture: Gesture) -> Option<&'static str> {
    match gesture {
        Gesture::TWO_FINGER_TAP => Some("a two-finger tap stops speech"),
        Gesture::TWO_FINGER_FLICK_DOWN => Some("a two-finger flick down pauses and goes back"),
        Gesture::TWO_FINGER_FLICK_UP => Some("a two-finger flick up reads help"),
        _ => None,
    }
}

/// What asking for a new binding did.
#[derive(Debug, PartialEq, Eq)]
pub enum Rebind<A> {
    Done,
    /// The control already has that key or button.
    Unchanged,
    Reserved(&'static str),
    /// Another control has it. Refused, never swapped.
    Taken(A),
}

/// The player's changes as `settings.json` keeps them: action id to chord
/// (`"jump": "alt+j"`), keys, pad buttons and touch gestures apart. Only
/// moved controls appear.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SavedBindings {
    pub keys: BTreeMap<String, String>,
    pub pad: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub touch: BTreeMap<String, String>,
}

/// The live table: the defaults plus what the player moved.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyBindings<A: Action> {
    keys: HashMap<A, Chord>,
    pad: HashMap<A, PadChord>,
    touch: HashMap<A, Gesture>,
}

impl<A: Action> Default for KeyBindings<A> {
    fn default() -> Self {
        KeyBindings {
            keys: HashMap::new(),
            pad: HashMap::new(),
            touch: HashMap::new(),
        }
    }
}

impl<A: Action> KeyBindings<A> {
    /// The table `saved` describes. An entry that does not read (an unknown
    /// id or key name, a key for a control the keyboard does not have, or a
    /// key the engine or the game keeps for itself) is skipped, so one bad
    /// line never costs the rest.
    pub fn from_saved(saved: &SavedBindings) -> Self {
        let mut out = Self::default();
        for (id, value) in &saved.keys {
            if let (Some(action), Some(chord)) = (from_id::<A>(id), Chord::parse(value)) {
                let reserved = key_reason::<A>(&chord).is_some();
                if !action.default_keys().is_empty() && !reserved {
                    out.keys.insert(action, chord);
                }
            }
        }
        for (id, value) in &saved.pad {
            if let (Some(action), Some(chord)) = (from_id::<A>(id), PadChord::parse(value)) {
                let reserved = pad_reason::<A>(&chord).is_some();
                if !action.default_pad().is_empty() && !reserved {
                    out.pad.insert(action, chord);
                }
            }
        }
        for (id, value) in &saved.touch {
            if let (Some(action), Some(gesture)) = (from_id::<A>(id), Gesture::parse(value)) {
                let reserved = gesture_reason::<A>(gesture).is_some();
                let valid = !needs_hold(action) || gesture.is_hold();
                if !action.default_gestures().is_empty() && !reserved && valid {
                    out.touch.insert(action, gesture);
                }
            }
        }
        out
    }

    /// Write the moved controls into `saved`, replacing what it held.
    pub fn store(&self, saved: &mut SavedBindings) {
        saved.keys = A::all()
            .iter()
            .filter_map(|action| Some((action.id().to_string(), self.keys.get(action)?.saved()?)))
            .collect();
        saved.pad = A::all()
            .iter()
            .filter_map(|action| Some((action.id().to_string(), self.pad.get(action)?.saved())))
            .collect();
        saved.touch = A::all()
            .iter()
            .filter_map(|action| Some((action.id().to_string(), self.touch.get(action)?.id())))
            .collect();
    }

    /// A table with these moves already made, taken as they are: no entry
    /// is checked against the reserved keys or the defaults. For a game that
    /// keeps its bindings in its own format and has read them itself; a move
    /// for an action not on the keyboard (or not on the pad) is dropped.
    pub fn from_parts(
        keys: impl IntoIterator<Item = (A, Chord)>,
        pad: impl IntoIterator<Item = (A, PadChord)>,
    ) -> Self {
        KeyBindings {
            keys: keys
                .into_iter()
                .filter(|(action, _)| !action.default_keys().is_empty())
                .collect(),
            pad: pad
                .into_iter()
                .filter(|(action, _)| !action.default_pad().is_empty())
                .collect(),
            touch: HashMap::new(),
        }
    }

    /// The controls moved off their default keys, in [`Action::all`] order.
    pub fn moved_keys(&self) -> impl Iterator<Item = (A, Chord)> + '_ {
        A::all()
            .iter()
            .filter_map(|action| Some((*action, *self.keys.get(action)?)))
    }

    /// The controls moved off their default pad buttons, likewise.
    pub fn moved_pad(&self) -> impl Iterator<Item = (A, PadChord)> + '_ {
        A::all()
            .iter()
            .filter_map(|action| Some((*action, *self.pad.get(action)?)))
    }

    /// The controls moved off their default touch gestures, likewise.
    pub fn moved_gestures(&self) -> impl Iterator<Item = (A, Gesture)> + '_ {
        A::all()
            .iter()
            .filter_map(|action| Some((*action, *self.touch.get(action)?)))
    }

    /// The key the player moved `action` onto, if they moved it.
    pub fn key_override(&self, action: A) -> Option<Chord> {
        self.keys.get(&action).copied()
    }

    /// The pad button the player moved `action` onto, if they moved it.
    pub fn pad_override(&self, action: A) -> Option<PadChord> {
        self.pad.get(&action).copied()
    }

    /// The touch gesture the player moved `action` onto, if they moved it.
    pub fn gesture_override(&self, action: A) -> Option<Gesture> {
        self.touch.get(&action).copied()
    }

    /// True when nothing has been moved from its default.
    pub fn is_default(&self) -> bool {
        self.keys.is_empty() && self.pad.is_empty() && self.touch.is_empty()
    }

    /// Every control back on its defaults: keys, pad and touch alike.
    pub fn reset(&mut self) {
        self.keys.clear();
        self.pad.clear();
        self.touch.clear();
    }

    pub fn reset_keys(&mut self) {
        self.keys.clear();
    }

    pub fn reset_pad(&mut self) {
        self.pad.clear();
    }

    pub fn reset_gestures(&mut self) {
        self.touch.clear();
    }

    // -- keyboard ----------------------------------------------------------------

    /// The chords that trigger `action` today.
    ///
    /// A default the player already moved another control onto stays with
    /// that control: a default added in an update must never take over a key
    /// the player bound before it existed.
    pub fn chords(&self, action: A) -> Vec<Chord> {
        match self.keys.get(&action) {
            Some(chord) => vec![*chord],
            None => action
                .default_keys()
                .iter()
                .copied()
                .filter(|chord| !self.keys.values().any(|moved| moved == chord))
                .collect(),
        }
    }

    /// The control's key for a spoken prompt, first chord only.
    pub fn spoken(&self, action: A) -> String {
        self.chords(action)
            .first()
            .map(Chord::spoken)
            .unwrap_or_else(|| action.label().to_string())
    }

    /// The action a key press means: the exact chord if one is bound, else
    /// the bare key's action.
    pub fn action_for(&self, key: Key, mods: Mods) -> Option<A> {
        self.exact_action(&Chord { key, mods }).or_else(|| {
            if mods == Mods::NONE {
                None
            } else {
                self.exact_action(&Chord::plain(key))
            }
        })
    }

    fn exact_action(&self, chord: &Chord) -> Option<A> {
        A::all()
            .iter()
            .copied()
            .find(|action| self.chords(*action).contains(chord))
    }

    /// Whether `action`'s key is down right now, its modifiers included.
    pub fn pressed(&self, held: &HeldKeys, action: A) -> bool {
        let mods = held.mods();
        self.chords(action).iter().any(|chord| {
            held.is_pressed(chord.key)
                && (!chord.mods.shift || mods.shift)
                && (!chord.mods.ctrl || mods.ctrl)
                && (!chord.mods.alt || mods.alt)
        })
    }

    /// Move `action` to `chord`.
    pub fn set_chord(&mut self, action: A, chord: Chord) -> Rebind<A> {
        if let Some(reason) = key_reason::<A>(&chord) {
            return Rebind::Reserved(reason);
        }
        if self.chords(action).contains(&chord) {
            return Rebind::Unchanged;
        }
        if let Some(other) = self.exact_action(&chord) {
            return Rebind::Taken(other);
        }
        if action.default_keys() == [chord] {
            self.keys.remove(&action);
        } else {
            self.keys.insert(action, chord);
        }
        Rebind::Done
    }

    // -- pad ---------------------------------------------------------------------

    /// Same rule as [`Self::chords`]: a player's binding outranks a default.
    pub fn pad_chords(&self, action: A) -> Vec<PadChord> {
        match self.pad.get(&action) {
            Some(chord) => vec![*chord],
            None => action
                .default_pad()
                .iter()
                .copied()
                .filter(|chord| !self.pad.values().any(|moved| moved == chord))
                .collect(),
        }
    }

    pub fn pad_spoken(&self, action: A) -> String {
        self.pad_chords(action)
            .first()
            .map(PadChord::spoken)
            .unwrap_or_else(|| action.label().to_string())
    }

    pub fn pad_action_for(&self, button: ControllerButton, modified: bool) -> Option<A> {
        let chord = PadChord { button, modified };
        A::all()
            .iter()
            .copied()
            .find(|action| self.pad_chords(*action).contains(&chord))
    }

    // -- touch -------------------------------------------------------------------

    /// The gestures that trigger `action` today. Same rule as
    /// [`Self::chords`]: a player's binding outranks a default.
    pub fn gestures(&self, action: A) -> Vec<Gesture> {
        match self.touch.get(&action) {
            Some(gesture) => vec![*gesture],
            None => action
                .default_gestures()
                .iter()
                .copied()
                .filter(|gesture| !self.touch.values().any(|moved| moved == gesture))
                .collect(),
        }
    }

    fn exact_gesture_action(&self, gesture: Gesture) -> Option<A> {
        A::all()
            .iter()
            .copied()
            .find(|action| self.gestures(*action).contains(&gesture))
    }

    /// The action a gesture means: the first in `Action::all` that has it.
    /// A swipe and hold no action has means its flick's action.
    pub fn gesture_action_for(&self, gesture: Gesture) -> Option<A> {
        if gesture == Gesture::TWO_FINGER_TAP {
            return None;
        }
        self.exact_gesture_action(gesture).or_else(|| {
            gesture
                .as_flick()
                .and_then(|f| self.exact_gesture_action(f))
        })
    }

    /// The control's gesture for a list of controls, first gesture only:
    /// "double tap". The action's label when it has none.
    pub fn gesture_spoken(&self, action: A) -> String {
        self.gestures(action)
            .first()
            .map(|gesture| gesture.spoken())
            .unwrap_or_else(|| action.label().to_string())
    }

    /// Move `action` to `gesture`.
    pub fn set_gesture(&mut self, action: A, gesture: Gesture) -> Rebind<A> {
        if let Some(reason) = gesture_reason::<A>(gesture) {
            return Rebind::Reserved(reason);
        }
        if needs_hold(action) && !gesture.is_hold() {
            return Rebind::Reserved("this control needs a hold gesture");
        }
        if self.gestures(action).contains(&gesture) {
            return Rebind::Unchanged;
        }
        if let Some(other) = self.exact_gesture_action(gesture) {
            return Rebind::Taken(other);
        }
        if action.default_gestures() == [gesture] {
            self.touch.remove(&action);
        } else {
            self.touch.insert(action, gesture);
        }
        Rebind::Done
    }

    pub fn set_pad_chord(&mut self, action: A, chord: PadChord) -> Rebind<A> {
        if let Some(reason) = pad_reason::<A>(&chord) {
            return Rebind::Reserved(reason);
        }
        if self.pad_chords(action).contains(&chord) {
            return Rebind::Unchanged;
        }
        if let Some(other) = self.pad_action_for(chord.button, chord.modified) {
            return Rebind::Taken(other);
        }
        if action.default_pad() == [chord] {
            self.pad.remove(&action);
        } else {
            self.pad.insert(action, chord);
        }
        Rebind::Done
    }
}

fn from_id<A: Action>(id: &str) -> Option<A> {
    A::all().iter().copied().find(|action| action.id() == id)
}

fn needs_hold<A: Action>(action: A) -> bool {
    let defaults = action.default_gestures();
    !defaults.is_empty() && defaults.iter().all(|gesture| gesture.is_hold())
}
