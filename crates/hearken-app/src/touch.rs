//! Touch input: the gestures a game binds its actions to, their names for
//! prompts and help, and the recognizer that reads them from fingers on the
//! screen.
//!
//! The rule: a flick is one step, a swipe and hold is continuous. A stroke
//! that travels [`Tuning::flick_points`] and lifts is a flick. One that
//! stays down becomes a hold in its direction until the fingers lift. Every
//! gesture works anywhere on the screen.
//!
//! The recognizer is plain Rust fed with finger positions, so iPhone and
//! Android share it and tests run it with no screen.

use crate::input::{InputEvent, Key};

/// The way a stroke travelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub const ALL: [Direction; 4] = [
        Direction::Up,
        Direction::Down,
        Direction::Left,
        Direction::Right,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Direction::Up => "up",
            Direction::Down => "down",
            Direction::Left => "left",
            Direction::Right => "right",
        }
    }

    fn parse(text: &str) -> Option<Direction> {
        Direction::ALL.into_iter().find(|d| d.name() == text)
    }
}

/// One touch gesture, made with one to three fingers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Gesture {
    /// The fingers touch and lift without travelling, `taps` times in a
    /// row (1 to 3).
    Tap { fingers: u8, taps: u8 },
    /// A short stroke that lifts: one step.
    Flick { fingers: u8, direction: Direction },
    /// A stroke that stays down (`Some(direction)`), or fingers resting
    /// where they landed (`None`): continuous until they lift.
    Hold {
        fingers: u8,
        direction: Option<Direction>,
    },
}

impl Gesture {
    pub const TAP: Gesture = Gesture::taps(1, 1);
    pub const DOUBLE_TAP: Gesture = Gesture::taps(1, 2);
    pub const TRIPLE_TAP: Gesture = Gesture::taps(1, 3);
    /// Stops speech on every screen; the engine keeps it.
    pub const TWO_FINGER_TAP: Gesture = Gesture::taps(2, 1);
    /// VoiceOver's magic tap.
    pub const TWO_FINGER_DOUBLE_TAP: Gesture = Gesture::taps(2, 2);
    pub const THREE_FINGER_TAP: Gesture = Gesture::taps(3, 1);
    pub const FLICK_UP: Gesture = Gesture::flick(Direction::Up);
    pub const FLICK_DOWN: Gesture = Gesture::flick(Direction::Down);
    pub const FLICK_LEFT: Gesture = Gesture::flick(Direction::Left);
    pub const FLICK_RIGHT: Gesture = Gesture::flick(Direction::Right);
    /// Help, on every screen that does not bind it.
    pub const TWO_FINGER_FLICK_UP: Gesture = Gesture::flick_with(2, Direction::Up);
    /// Back, on every screen that does not bind it.
    pub const TWO_FINGER_FLICK_DOWN: Gesture = Gesture::flick_with(2, Direction::Down);
    pub const TWO_FINGER_FLICK_LEFT: Gesture = Gesture::flick_with(2, Direction::Left);
    pub const TWO_FINGER_FLICK_RIGHT: Gesture = Gesture::flick_with(2, Direction::Right);
    pub const THREE_FINGER_FLICK_UP: Gesture = Gesture::flick_with(3, Direction::Up);
    pub const THREE_FINGER_FLICK_DOWN: Gesture = Gesture::flick_with(3, Direction::Down);
    pub const THREE_FINGER_FLICK_LEFT: Gesture = Gesture::flick_with(3, Direction::Left);
    pub const THREE_FINGER_FLICK_RIGHT: Gesture = Gesture::flick_with(3, Direction::Right);
    pub const HOLD_UP: Gesture = Gesture::hold(Direction::Up);
    pub const HOLD_DOWN: Gesture = Gesture::hold(Direction::Down);
    pub const HOLD_LEFT: Gesture = Gesture::hold(Direction::Left);
    pub const HOLD_RIGHT: Gesture = Gesture::hold(Direction::Right);
    /// One finger resting where it landed.
    pub const TOUCH_AND_HOLD: Gesture = Gesture::Hold {
        fingers: 1,
        direction: None,
    };

    pub const fn taps(fingers: u8, taps: u8) -> Gesture {
        Gesture::Tap { fingers, taps }
    }

    /// A one-finger flick.
    pub const fn flick(direction: Direction) -> Gesture {
        Gesture::Flick {
            fingers: 1,
            direction,
        }
    }

    pub const fn flick_with(fingers: u8, direction: Direction) -> Gesture {
        Gesture::Flick { fingers, direction }
    }

    /// A one-finger swipe and hold.
    pub const fn hold(direction: Direction) -> Gesture {
        Gesture::Hold {
            fingers: 1,
            direction: Some(direction),
        }
    }

    pub const fn hold_with(fingers: u8, direction: Option<Direction>) -> Gesture {
        Gesture::Hold { fingers, direction }
    }

    pub const fn fingers(self) -> u8 {
        match self {
            Gesture::Tap { fingers, .. }
            | Gesture::Flick { fingers, .. }
            | Gesture::Hold { fingers, .. } => fingers,
        }
    }

    /// Whether the gesture lasts until the fingers lift.
    pub const fn is_hold(self) -> bool {
        matches!(self, Gesture::Hold { .. })
    }

    /// The flick a swipe and hold starts as: a hold in a direction is that
    /// direction's flick, repeated. `None` for anything else.
    pub const fn as_flick(self) -> Option<Gesture> {
        match self {
            Gesture::Hold {
                fingers,
                direction: Some(direction),
            } => Some(Gesture::Flick { fingers, direction }),
            _ => None,
        }
    }

    /// The gesture as a noun, for a list of controls: "double tap", "flick
    /// right", "two-finger flick down", "swipe up and hold".
    pub fn spoken(self) -> String {
        let fingers = match self.fingers() {
            2 => "two-finger ",
            3 => "three-finger ",
            _ => "",
        };
        match self {
            Gesture::Tap { taps, .. } => match taps {
                2 => format!("{fingers}double tap"),
                3 => format!("{fingers}triple tap"),
                _ => format!("{fingers}tap"),
            },
            Gesture::Flick { direction, .. } => format!("{fingers}flick {}", direction.name()),
            Gesture::Hold {
                direction: Some(direction),
                ..
            } => format!("{fingers}swipe {} and hold", direction.name()),
            Gesture::Hold {
                fingers: 1,
                direction: None,
            } => "touch and hold".to_string(),
            Gesture::Hold {
                direction: None, ..
            } => format!("{fingers}hold"),
        }
    }

    /// The gesture as an instruction that starts a sentence: "Double tap",
    /// "Flick down with two fingers", "Swipe up and hold".
    pub fn instruction(self) -> String {
        let with = match self.fingers() {
            2 => " with two fingers",
            3 => " with three fingers",
            _ => "",
        };
        match self {
            Gesture::Tap { taps, .. } => match taps {
                2 => format!("Double tap{with}"),
                3 => format!("Triple tap{with}"),
                _ => format!("Tap{with}"),
            },
            Gesture::Flick { direction, .. } => format!("Flick {}{with}", direction.name()),
            Gesture::Hold {
                direction: Some(direction),
                ..
            } => format!("Swipe {}{with} and hold", direction.name()),
            Gesture::Hold {
                direction: None, ..
            } => format!("Touch{with} and hold"),
        }
    }

    /// A stable id, for the agent server and saved files: `tap`,
    /// `double_tap`, `2_tap`, `flick_right`, `2_flick_down`, `hold_up`,
    /// `3_hold`.
    pub fn id(self) -> String {
        let prefix = match self.fingers() {
            1 => String::new(),
            n => format!("{n}_"),
        };
        match self {
            Gesture::Tap { taps, .. } => match taps {
                2 => format!("{prefix}double_tap"),
                3 => format!("{prefix}triple_tap"),
                _ => format!("{prefix}tap"),
            },
            Gesture::Flick { direction, .. } => format!("{prefix}flick_{}", direction.name()),
            Gesture::Hold {
                direction: Some(direction),
                ..
            } => format!("{prefix}hold_{}", direction.name()),
            Gesture::Hold {
                direction: None, ..
            } => format!("{prefix}hold"),
        }
    }

    /// Reads [`Gesture::id`] back; `None` for anything else.
    pub fn parse(text: &str) -> Option<Gesture> {
        let text = text.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        let (fingers, rest) = match text.split_once('_') {
            Some(("2", rest)) => (2, rest),
            Some(("3", rest)) => (3, rest),
            _ => (1, text.as_str()),
        };
        Some(match rest {
            "tap" => Gesture::taps(fingers, 1),
            "double_tap" => Gesture::taps(fingers, 2),
            "triple_tap" => Gesture::taps(fingers, 3),
            "hold" => Gesture::hold_with(fingers, None),
            other => {
                if let Some(direction) = other.strip_prefix("flick_") {
                    Gesture::flick_with(fingers, Direction::parse(direction)?)
                } else {
                    let direction = other.strip_prefix("hold_")?;
                    Gesture::hold_with(fingers, Some(Direction::parse(direction)?))
                }
            }
        })
    }
}

/// What a screen wants from the touch screen. See [`crate::State::touch_mode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TouchMode {
    /// A menu or a reader: gestures press the keys the screen already
    /// reads (see [`menu_key`]).
    #[default]
    Menu,
    /// Play: every gesture reaches the screen as itself, and
    /// `Ctx::action_for` names the game's action for it.
    Play,
    /// Listening for a new touch binding: every gesture except the
    /// two-finger tap and the system gestures (two-finger flick down and
    /// up) reaches the screen as itself, with no menu keys and no
    /// hold-to-flick rewrite.
    Capture,
}

/// The key a gesture presses on a screen in [`TouchMode::Menu`]: flick
/// right and left are Down and Up (the next and previous row), flick up and
/// down are Right and Left (raise and lower the row's value), double tap is
/// Enter, a two-finger flick down is Escape and up is F1, three-finger
/// flicks up and down are Home and End, and left and right Page Up and
/// Page Down. A swipe and hold presses its flick's key, repeating.
pub fn menu_key(gesture: Gesture) -> Option<Key> {
    let gesture = gesture.as_flick().unwrap_or(gesture);
    Some(match gesture {
        Gesture::FLICK_RIGHT => Key::Down,
        Gesture::FLICK_LEFT => Key::Up,
        Gesture::FLICK_UP => Key::Right,
        Gesture::FLICK_DOWN => Key::Left,
        Gesture::DOUBLE_TAP => Key::Return,
        _ => {
            return system_key(gesture).or(match gesture {
                Gesture::THREE_FINGER_FLICK_UP => Some(Key::Home),
                Gesture::THREE_FINGER_FLICK_DOWN => Some(Key::End),
                Gesture::THREE_FINGER_FLICK_LEFT => Some(Key::PageUp),
                Gesture::THREE_FINGER_FLICK_RIGHT => Some(Key::PageDown),
                _ => None,
            })
        }
    })
}

/// The key a gesture presses on every screen unless the game bound the
/// gesture to an action of its own: a two-finger flick down is Escape
/// (back, or the pause menu) and a two-finger flick up is F1 (help).
pub fn system_key(gesture: Gesture) -> Option<Key> {
    match gesture {
        Gesture::TWO_FINGER_FLICK_DOWN => Some(Key::Escape),
        Gesture::TWO_FINGER_FLICK_UP => Some(Key::F1),
        _ => None,
    }
}

/// Help written for the keyboard, reworded for the touch screen: each key
/// the engine's menus read becomes the gesture that presses it (see
/// [`menu_key`]), so "Up and Down move, Enter chooses, Escape goes back."
/// reads "Flicks right and left move, a double tap chooses, a two-finger
/// flick down goes back." Menus pass their help through this while the
/// player is on the touch screen. English only: a translated line names no
/// key this knows, and passes through unchanged. A screen that wants its
/// own words asks `Ctx::uses_touch` and writes them.
pub fn touch_wording(help: &str) -> String {
    if help == crate::menu::DEFAULT_INTRO_HELP {
        return crate::menu::TOUCH_INTRO_HELP.to_string();
    }
    // A text field's keys, which no menu gesture list covers.
    const FIELD_KEYS: &str = "Type, then press Enter. Left and Right review what you have \
         typed, Home and End jump to the start or end, and Up reads it all.";
    const FIELD_TOUCH: &str = "Type, then double tap. Flick down and up to review what you \
         have typed. Flick right to read it all.";
    let reworded;
    let help = if help.contains(FIELD_KEYS) {
        reworded = help.replace(FIELD_KEYS, FIELD_TOUCH);
        reworded.as_str()
    } else {
        help
    };
    // Longest first, so "Up and Down" is not read as two keys.
    const KEYS: &[(&str, &str)] = &[
        (
            "Enter, Left or Right",
            "a double tap, or a flick up or down,",
        ),
        ("Up and Down", "flicks right and left"),
        ("Down and Up", "flicks right and left"),
        ("Left and Right", "flicks down and up"),
        ("Left or Right", "a flick down or up"),
        ("Press Enter", "double tap"),
        ("Enter", "a double tap"),
        ("Escape", "a two-finger flick down"),
        ("F1", "a two-finger flick up"),
        ("F2", "a two-finger tap"),
    ];
    let mut out = String::with_capacity(help.len() + 32);
    let mut rest = help;
    'scan: while !rest.is_empty() {
        let boundary = out.chars().last().is_none_or(|c| !c.is_alphanumeric());
        if boundary {
            for (key, gesture) in KEYS {
                let Some(after) = rest.strip_prefix(key) else {
                    continue;
                };
                // A whole word, and not the verb in "Enter it at ...".
                if after.chars().next().is_some_and(char::is_alphanumeric)
                    || (*key == "Enter" && after.starts_with(" it"))
                {
                    continue;
                }
                let starts_sentence = out
                    .trim_end()
                    .chars()
                    .last()
                    .is_none_or(|c| matches!(c, '.' | '!' | '?' | ':'));
                if starts_sentence {
                    let mut chars = gesture.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                } else {
                    out.push_str(gesture);
                }
                rest = after;
                continue 'scan;
            }
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            out.push(c);
        }
        rest = chars.as_str();
    }
    out
}

/// How the device answers a touch. Does nothing where there is no motor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Haptic {
    /// A flick or a tap landed.
    Step,
    /// A hold began.
    Hold,
    /// Something went well.
    Success,
    /// Something to notice.
    Warning,
    /// Something failed.
    Failure,
}

/// What the game knows about the touch screen right now.
#[derive(Clone, Debug, Default)]
pub struct TouchState {
    /// Whether prompts name gestures: the screen was touched last, or this
    /// is a phone or tablet with no keyboard connected.
    pub(crate) active: bool,
    /// The hold in progress, as the top screen was told about it.
    pub(crate) held: Option<Gesture>,
    /// Haptics asked for since the last frame, for tests and the shell.
    pub(crate) haptics: Vec<Haptic>,
    /// The key being dispatched was made by a gesture, not a keyboard.
    pub(crate) pressing_for_gesture: bool,
}

/// The recognizer's thresholds. Distances are in points (1/160 inch on
/// Android, a UIKit point on iPhone), times in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// How far a stroke travels before it is a flick or a swipe.
    pub flick_points: f32,
    /// How long after reaching `flick_points` a stroke may stay down and
    /// still be a flick.
    pub flick_seconds: f64,
    /// How far fingers may drift and still be tapping or resting.
    pub tap_slop: f32,
    /// How long a tap may stay down.
    pub tap_seconds: f64,
    /// How long after a tap the next one still counts with it.
    pub double_tap_seconds: f64,
    /// How long fingers rest before a hold with no direction begins.
    pub rest_seconds: f64,
    /// A hold's first repeat, then the time between repeats.
    pub repeat_delay: f64,
    pub repeat_interval: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            flick_points: 30.0,
            flick_seconds: 0.15,
            tap_slop: 16.0,
            tap_seconds: 0.4,
            double_tap_seconds: 0.28,
            rest_seconds: 0.5,
            repeat_delay: 0.45,
            repeat_interval: 0.2,
        }
    }
}

/// A stroke still travelling this fraction of `flick_points` per
/// `flick_seconds` when its time is up gets more time, this many times at
/// most, so a long fast flick is not taken for a hold.
const MOVING_FRACTION: f32 = 0.4;
const FLICK_EXTENSIONS: u8 = 3;
/// Fingers past the third are counted as three.
const MAX_FINGERS: u8 = 3;

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: i64,
    start: (f32, f32),
    at: (f32, f32),
    down: bool,
}

/// One stroke: from the first finger down to the last finger up.
#[derive(Clone, Debug)]
struct Stroke {
    began: f64,
    fingers: Vec<Finger>,
    /// When the stroke first travelled `flick_points`, the deadline for it
    /// to lift as a flick, the travel at the last deadline, and the
    /// extensions used.
    swipe: Option<Swipe>,
    /// The hold this stroke turned into, and when it repeats next.
    hold: Option<(Gesture, f64)>,
    /// Too many fingers, or cancelled: the stroke means nothing.
    dead: bool,
}

#[derive(Clone, Copy, Debug)]
struct Swipe {
    deadline: f64,
    travel: f32,
    extensions: u8,
}

impl Stroke {
    fn count(&self) -> u8 {
        (self.fingers.len() as u8).min(MAX_FINGERS)
    }

    /// The mean movement of every finger in the stroke.
    fn travel(&self) -> (f32, f32) {
        let n = self.fingers.len().max(1) as f32;
        let (dx, dy) = self.fingers.iter().fold((0.0, 0.0), |(dx, dy), f| {
            (dx + f.at.0 - f.start.0, dy + f.at.1 - f.start.1)
        });
        (dx / n, dy / n)
    }

    fn distance(&self) -> f32 {
        let (dx, dy) = self.travel();
        dx.hypot(dy)
    }

    fn direction(&self) -> Direction {
        let (dx, dy) = self.travel();
        if dx.abs() >= dy.abs() {
            if dx >= 0.0 {
                Direction::Right
            } else {
                Direction::Left
            }
        } else if dy >= 0.0 {
            Direction::Down
        } else {
            Direction::Up
        }
    }

    fn all_up(&self) -> bool {
        self.fingers.iter().all(|f| !f.down)
    }
}

/// Reads gestures from finger positions. Feed it every finger down, move
/// and up with the time it happened, and [`Recognizer::tick`] once a frame;
/// it appends [`InputEvent::Gesture`] and [`InputEvent::GestureEnd`] to the
/// list given.
#[derive(Clone, Debug, Default)]
pub struct Recognizer {
    pub tuning: Tuning,
    stroke: Option<Stroke>,
    /// Taps counted so far, their finger count, and when the last one
    /// lifted.
    taps: Option<(u8, u8, f64)>,
}

impl Recognizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_tuning(tuning: Tuning) -> Self {
        Recognizer {
            tuning,
            ..Self::default()
        }
    }

    /// Whether any finger is on the screen.
    pub fn touching(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn finger_down(&mut self, id: i64, x: f32, y: f32, now: f64, out: &mut Vec<InputEvent>) {
        self.tick(now, out);
        let finger = Finger {
            id,
            start: (x, y),
            at: (x, y),
            down: true,
        };
        match self.stroke.as_mut() {
            None => {
                self.stroke = Some(Stroke {
                    began: now,
                    fingers: vec![finger],
                    swipe: None,
                    hold: None,
                    dead: false,
                });
            }
            Some(stroke) => {
                // A finger joining after the stroke became a hold changes
                // nothing: the hold keeps the fingers it began with.
                if stroke.hold.is_none() && !stroke.fingers.iter().any(|f| f.id == id) {
                    stroke.fingers.push(finger);
                }
            }
        }
    }

    pub fn finger_move(&mut self, id: i64, x: f32, y: f32, now: f64, out: &mut Vec<InputEvent>) {
        if let Some(finger) = self
            .stroke
            .as_mut()
            .and_then(|s| s.fingers.iter_mut().find(|f| f.id == id && f.down))
        {
            finger.at = (x, y);
        }
        self.tick(now, out);
    }

    pub fn finger_up(&mut self, id: i64, x: f32, y: f32, now: f64, out: &mut Vec<InputEvent>) {
        let Some(stroke) = self.stroke.as_mut() else {
            return;
        };
        if let Some(finger) = stroke.fingers.iter_mut().find(|f| f.id == id && f.down) {
            finger.at = (x, y);
            finger.down = false;
        }
        // A hold that began is judged before the lift, a stroke that never
        // had its frame is not: the lift decides it.
        if stroke.all_up() {
            self.finish(now, out);
        } else {
            self.tick(now, out);
        }
    }

    /// Every finger is gone without lifting (the app left the screen): a
    /// hold ends, and nothing else is reported.
    pub fn cancel(&mut self, out: &mut Vec<InputEvent>) {
        if let Some((gesture, _)) = self.stroke.take().and_then(|s| s.hold) {
            out.push(InputEvent::GestureEnd { gesture });
        }
        self.taps = None;
    }

    /// Time passing: holds begin and repeat, and a tap with no tap after
    /// it is reported.
    pub fn tick(&mut self, now: f64, out: &mut Vec<InputEvent>) {
        let tuning = self.tuning;
        if let Some((taps, fingers, lifted)) = self.taps {
            // A tap waits for the next one only while no finger is down.
            if self.stroke.is_none() && now - lifted >= tuning.double_tap_seconds {
                self.taps = None;
                out.push(InputEvent::gesture(Gesture::taps(fingers, taps)));
            }
        }
        let Some(stroke) = self.stroke.as_mut() else {
            return;
        };
        if stroke.dead {
            return;
        }
        if let Some((gesture, next)) = stroke.hold.as_mut() {
            while now >= *next {
                *next += tuning.repeat_interval;
                out.push(InputEvent::Gesture {
                    gesture: *gesture,
                    repeat: true,
                });
            }
            return;
        }
        let distance = stroke.distance();
        let begin = match stroke.swipe.as_mut() {
            None if distance >= tuning.flick_points => {
                stroke.swipe = Some(Swipe {
                    deadline: now + tuning.flick_seconds,
                    travel: distance,
                    extensions: 0,
                });
                None
            }
            None => (distance <= tuning.tap_slop && now - stroke.began >= tuning.rest_seconds)
                .then_some(None),
            Some(swipe) if now >= swipe.deadline => {
                let moving = distance - swipe.travel >= tuning.flick_points * MOVING_FRACTION;
                if moving && swipe.extensions < FLICK_EXTENSIONS {
                    swipe.deadline += tuning.flick_seconds;
                    swipe.travel = distance;
                    swipe.extensions += 1;
                    None
                } else {
                    Some(Some(stroke.direction()))
                }
            }
            Some(_) => None,
        };
        if let Some(direction) = begin {
            let gesture = Gesture::hold_with(stroke.count(), direction);
            stroke.hold = Some((gesture, now + tuning.repeat_delay));
            // Taps before a hold were their own gesture.
            if let Some((taps, fingers, _)) = self.taps.take() {
                out.push(InputEvent::gesture(Gesture::taps(fingers, taps)));
            }
            out.push(InputEvent::gesture(gesture));
        }
    }

    /// The last finger lifted.
    fn finish(&mut self, now: f64, out: &mut Vec<InputEvent>) {
        let Some(stroke) = self.stroke.take() else {
            return;
        };
        let tuning = self.tuning;
        if let Some((gesture, _)) = stroke.hold {
            out.push(InputEvent::GestureEnd { gesture });
            return;
        }
        if stroke.dead {
            return;
        }
        let fingers = stroke.count();
        let distance = stroke.distance();
        let tapped = distance <= tuning.tap_slop && now - stroke.began <= tuning.tap_seconds;
        let earlier = self.taps.take();
        if tapped {
            let taps = match earlier {
                Some((taps, same, _)) if same == fingers => taps + 1,
                Some((taps, other, _)) => {
                    out.push(InputEvent::gesture(Gesture::taps(other, taps)));
                    1
                }
                None => 1,
            };
            if taps >= 3 {
                out.push(InputEvent::gesture(Gesture::taps(fingers, 3)));
            } else {
                self.taps = Some((taps, fingers, now));
            }
            return;
        }
        if let Some((taps, other, _)) = earlier {
            out.push(InputEvent::gesture(Gesture::taps(other, taps)));
        }
        if distance >= tuning.flick_points {
            out.push(InputEvent::gesture(Gesture::flick_with(
                fingers,
                stroke.direction(),
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gestures(events: &[InputEvent]) -> Vec<String> {
        events
            .iter()
            .map(|event| match event {
                InputEvent::Gesture {
                    gesture,
                    repeat: false,
                } => gesture.id(),
                InputEvent::Gesture {
                    gesture,
                    repeat: true,
                } => format!("{} again", gesture.id()),
                InputEvent::GestureEnd { gesture } => format!("{} ends", gesture.id()),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// `fingers` land together at `t`, travel `(dx, dy)` over `seconds` and
    /// lift.
    fn stroke(
        r: &mut Recognizer,
        fingers: i64,
        t: f64,
        (dx, dy): (f32, f32),
        seconds: f64,
    ) -> Vec<InputEvent> {
        let mut out = Vec::new();
        for id in 0..fingers {
            r.finger_down(id, 100.0 + 40.0 * id as f32, 300.0, t, &mut out);
        }
        for id in 0..fingers {
            let x = 100.0 + 40.0 * id as f32 + dx;
            r.finger_move(id, x, 300.0 + dy, t + seconds, &mut out);
        }
        for id in 0..fingers {
            let x = 100.0 + 40.0 * id as f32 + dx;
            r.finger_up(id, x, 300.0 + dy, t + seconds, &mut out);
        }
        out
    }

    #[test]
    fn a_short_stroke_that_lifts_is_a_flick_in_its_direction() {
        for (travel, id) in [
            ((40.0, 5.0), "flick_right"),
            ((-40.0, 5.0), "flick_left"),
            ((5.0, -40.0), "flick_up"),
            ((5.0, 40.0), "flick_down"),
        ] {
            let mut r = Recognizer::new();
            assert_eq!(gestures(&stroke(&mut r, 1, 0.0, travel, 0.08)), [id]);
        }
    }

    #[test]
    fn a_stroke_under_the_flick_distance_is_nothing() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 1, 0.0, (29.0, 0.0), 0.08);
        r.tick(5.0, &mut out);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(
            gestures(&stroke(&mut r, 1, 6.0, (30.0, 0.0), 0.08)),
            ["flick_right"]
        );
    }

    #[test]
    fn flicks_count_their_fingers() {
        let mut r = Recognizer::new();
        assert_eq!(
            gestures(&stroke(&mut r, 2, 0.0, (0.0, 50.0), 0.1)),
            ["2_flick_down"]
        );
        assert_eq!(
            gestures(&stroke(&mut r, 3, 1.0, (0.0, -50.0), 0.1)),
            ["3_flick_up"]
        );
        // A fourth finger is still a three-finger flick.
        assert_eq!(
            gestures(&stroke(&mut r, 4, 2.0, (50.0, 0.0), 0.1)),
            ["3_flick_right"]
        );
    }

    #[test]
    fn fingers_that_land_and_lift_apart_are_one_gesture() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.00, &mut out);
        r.finger_down(2, 160.0, 300.0, 0.03, &mut out);
        r.finger_move(1, 100.0, 350.0, 0.08, &mut out);
        r.finger_move(2, 160.0, 350.0, 0.08, &mut out);
        r.finger_up(1, 100.0, 350.0, 0.10, &mut out);
        assert!(out.is_empty(), "nothing until the last finger lifts");
        r.finger_up(2, 160.0, 350.0, 0.12, &mut out);
        assert_eq!(gestures(&out), ["2_flick_down"]);
    }

    #[test]
    fn a_tap_waits_for_a_second_tap() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 1, 0.0, (2.0, 2.0), 0.05);
        r.tick(0.2, &mut out);
        assert!(out.is_empty(), "still inside the double tap window");
        r.tick(0.34, &mut out);
        assert_eq!(gestures(&out), ["tap"]);
    }

    #[test]
    fn taps_in_a_row_are_double_and_triple_taps() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 1, 0.0, (0.0, 0.0), 0.05);
        out.extend(stroke(&mut r, 1, 0.2, (0.0, 0.0), 0.05));
        r.tick(1.0, &mut out);
        assert_eq!(gestures(&out), ["double_tap"]);

        let mut out = stroke(&mut r, 1, 2.0, (0.0, 0.0), 0.05);
        out.extend(stroke(&mut r, 1, 2.2, (0.0, 0.0), 0.05));
        out.extend(stroke(&mut r, 1, 2.4, (0.0, 0.0), 0.05));
        // The third tap is reported as it lifts: there is no fourth.
        assert_eq!(gestures(&out), ["triple_tap"]);
    }

    #[test]
    fn taps_count_their_fingers() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 2, 0.0, (0.0, 0.0), 0.05);
        r.tick(1.0, &mut out);
        assert_eq!(gestures(&out), ["2_tap"]);
        let mut out = stroke(&mut r, 2, 2.0, (0.0, 0.0), 0.05);
        out.extend(stroke(&mut r, 2, 2.2, (0.0, 0.0), 0.05));
        r.tick(3.0, &mut out);
        assert_eq!(gestures(&out), ["2_double_tap"]);
        let mut out = stroke(&mut r, 3, 4.0, (0.0, 0.0), 0.05);
        r.tick(5.0, &mut out);
        assert_eq!(gestures(&out), ["3_tap"]);
    }

    #[test]
    fn a_tap_then_a_tap_with_more_fingers_are_two_gestures() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 1, 0.0, (0.0, 0.0), 0.05);
        out.extend(stroke(&mut r, 2, 0.2, (0.0, 0.0), 0.05));
        r.tick(1.0, &mut out);
        assert_eq!(gestures(&out), ["tap", "2_tap"]);
    }

    #[test]
    fn a_tap_then_a_flick_reports_both_in_order() {
        let mut r = Recognizer::new();
        let mut out = stroke(&mut r, 1, 0.0, (0.0, 0.0), 0.05);
        out.extend(stroke(&mut r, 1, 0.2, (40.0, 0.0), 0.05));
        assert_eq!(gestures(&out), ["tap", "flick_right"]);
    }

    #[test]
    fn a_slow_press_that_drifts_is_nothing() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.0, &mut out);
        r.finger_move(1, 120.0, 300.0, 0.3, &mut out);
        r.tick(0.9, &mut out);
        r.finger_up(1, 120.0, 300.0, 1.0, &mut out);
        r.tick(2.0, &mut out);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_stroke_that_stays_down_is_a_hold_that_repeats_until_it_lifts() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.0, &mut out);
        r.finger_move(1, 100.0, 260.0, 0.05, &mut out);
        r.tick(0.19, &mut out);
        assert!(out.is_empty(), "150 ms have not passed since 30 points");
        r.tick(0.21, &mut out);
        assert_eq!(gestures(&out), ["hold_up"]);
        out.clear();
        // The first repeat after 450 ms, then every 200 ms.
        r.tick(0.60, &mut out);
        assert!(out.is_empty());
        r.tick(0.66, &mut out);
        r.tick(0.87, &mut out);
        assert_eq!(gestures(&out), ["hold_up again", "hold_up again"]);
        out.clear();
        r.finger_up(1, 100.0, 260.0, 0.9, &mut out);
        assert_eq!(gestures(&out), ["hold_up ends"]);
        r.tick(3.0, &mut out);
        assert_eq!(out.len(), 1, "no flick and no tap after a hold");
    }

    #[test]
    fn a_long_fast_flick_is_not_a_hold() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 600.0, 0.0, &mut out);
        // 300 points a second for half a second.
        for step in 1..=10 {
            let t = step as f64 * 0.05;
            r.finger_move(1, 100.0, 600.0 - 15.0 * step as f32, t, &mut out);
        }
        r.finger_up(1, 100.0, 450.0, 0.51, &mut out);
        assert_eq!(gestures(&out), ["flick_up"]);
    }

    #[test]
    fn a_stroke_that_stops_after_a_fast_start_becomes_a_hold() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 600.0, 0.0, &mut out);
        r.finger_move(1, 100.0, 540.0, 0.1, &mut out);
        r.finger_move(1, 100.0, 500.0, 0.2, &mut out);
        // Stopped: one extension for the travel so far, then the hold.
        r.tick(0.3, &mut out);
        r.tick(0.45, &mut out);
        assert_eq!(gestures(&out), ["hold_up"]);
    }

    #[test]
    fn fingers_at_rest_are_a_hold_with_no_direction() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.0, &mut out);
        r.tick(0.49, &mut out);
        assert!(out.is_empty());
        r.tick(0.5, &mut out);
        assert_eq!(gestures(&out), ["hold"]);
        out.clear();
        r.finger_up(1, 100.0, 300.0, 0.7, &mut out);
        assert_eq!(gestures(&out), ["hold ends"]);

        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 2.0, &mut out);
        r.finger_down(2, 160.0, 300.0, 2.0, &mut out);
        r.tick(2.6, &mut out);
        assert_eq!(gestures(&out), ["2_hold"]);
    }

    #[test]
    fn a_two_finger_swipe_that_stays_down_holds_with_two_fingers() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.0, &mut out);
        r.finger_down(2, 160.0, 300.0, 0.0, &mut out);
        r.finger_move(1, 150.0, 300.0, 0.05, &mut out);
        r.finger_move(2, 210.0, 300.0, 0.05, &mut out);
        r.tick(0.3, &mut out);
        // A third finger now changes nothing.
        r.finger_down(3, 220.0, 300.0, 0.4, &mut out);
        r.finger_up(3, 220.0, 300.0, 0.45, &mut out);
        r.finger_up(1, 150.0, 300.0, 0.5, &mut out);
        r.finger_up(2, 210.0, 300.0, 0.5, &mut out);
        assert_eq!(gestures(&out), ["2_hold_right", "2_hold_right ends"]);
    }

    #[test]
    fn cancelling_ends_a_hold_and_forgets_a_tap() {
        let mut r = Recognizer::new();
        let mut out = Vec::new();
        r.finger_down(1, 100.0, 300.0, 0.0, &mut out);
        r.tick(0.6, &mut out);
        r.cancel(&mut out);
        assert_eq!(gestures(&out), ["hold", "hold ends"]);
        assert!(!r.touching());

        let mut out = stroke(&mut r, 1, 2.0, (0.0, 0.0), 0.05);
        r.cancel(&mut out);
        r.tick(5.0, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn tuning_moves_the_thresholds() {
        let mut r = Recognizer::with_tuning(Tuning {
            flick_points: 60.0,
            ..Tuning::default()
        });
        let mut out = stroke(&mut r, 1, 0.0, (40.0, 0.0), 0.05);
        r.tick(1.0, &mut out);
        assert!(out.is_empty());
        assert_eq!(
            gestures(&stroke(&mut r, 1, 2.0, (60.0, 0.0), 0.05)),
            ["flick_right"]
        );
    }

    #[test]
    fn gestures_have_names_for_lists_and_for_instructions() {
        for (gesture, spoken, instruction) in [
            (Gesture::TAP, "tap", "Tap"),
            (Gesture::DOUBLE_TAP, "double tap", "Double tap"),
            (Gesture::TRIPLE_TAP, "triple tap", "Triple tap"),
            (
                Gesture::TWO_FINGER_TAP,
                "two-finger tap",
                "Tap with two fingers",
            ),
            (
                Gesture::TWO_FINGER_DOUBLE_TAP,
                "two-finger double tap",
                "Double tap with two fingers",
            ),
            (Gesture::FLICK_RIGHT, "flick right", "Flick right"),
            (
                Gesture::TWO_FINGER_FLICK_DOWN,
                "two-finger flick down",
                "Flick down with two fingers",
            ),
            (
                Gesture::THREE_FINGER_FLICK_UP,
                "three-finger flick up",
                "Flick up with three fingers",
            ),
            (Gesture::HOLD_UP, "swipe up and hold", "Swipe up and hold"),
            (
                Gesture::hold_with(2, Some(Direction::Left)),
                "two-finger swipe left and hold",
                "Swipe left with two fingers and hold",
            ),
            (Gesture::TOUCH_AND_HOLD, "touch and hold", "Touch and hold"),
            (
                Gesture::hold_with(2, None),
                "two-finger hold",
                "Touch with two fingers and hold",
            ),
        ] {
            assert_eq!(gesture.spoken(), spoken);
            assert_eq!(gesture.instruction(), instruction);
        }
    }

    #[test]
    fn ids_read_back() {
        let mut all = vec![Gesture::hold_with(1, None), Gesture::hold_with(3, None)];
        for fingers in 1..=3 {
            for taps in 1..=3 {
                all.push(Gesture::taps(fingers, taps));
            }
            for direction in Direction::ALL {
                all.push(Gesture::flick_with(fingers, direction));
                all.push(Gesture::hold_with(fingers, Some(direction)));
            }
        }
        for gesture in all {
            assert_eq!(Gesture::parse(&gesture.id()), Some(gesture), "{gesture:?}");
        }
        assert_eq!(Gesture::parse("Flick Right"), Some(Gesture::FLICK_RIGHT));
        assert_eq!(
            Gesture::parse("2-flick-down"),
            Some(Gesture::TWO_FINGER_FLICK_DOWN)
        );
        assert_eq!(Gesture::parse("wave"), None);
        assert_eq!(Gesture::parse("flick_sideways"), None);
    }

    #[test]
    fn keyboard_help_is_reworded_for_touch() {
        for (keys, touch) in [
            (
                "Up and Down move, Enter chooses, Escape goes back, F2 stops speech.",
                "Flick right or left to move and double tap to choose. Flick down with two \
                 fingers to go back. Tap with two fingers to stop speech.",
            ),
            (
                "Up and Down move between help topics, Enter reads one, Escape goes back.",
                "Flicks right and left move between help topics, a double tap reads one, a \
                 two-finger flick down goes back.",
            ),
            (
                "Whether menus say where you are, such as 2 of 4. Enter, Left or Right changes it.",
                "Whether menus say where you are, such as 2 of 4. A double tap, or a flick up \
                 or down, changes it.",
            ),
            (
                "Left and Right change how fast the game speaks.",
                "Flicks down and up change how fast the game speaks.",
            ),
            (
                crate::screens::text_entry::INSTRUCTIONS,
                "Type, then double tap. Flick down and up to review what you have typed. \
                 Flick right to read it all. A two-finger flick down cancels.",
            ),
            (
                "Press Enter to hear this topic.",
                "Double tap to hear this topic.",
            ),
            ("Enter it at example.org", "Enter it at example.org"),
            ("Go to the practice room.", "Go to the practice room."),
            ("Entering the Escapement.", "Entering the Escapement."),
        ] {
            assert_eq!(touch_wording(keys), touch);
        }
    }

    #[test]
    fn menu_gestures_press_the_keys_menus_read() {
        for (gesture, key) in [
            (Gesture::FLICK_RIGHT, Key::Down),
            (Gesture::FLICK_LEFT, Key::Up),
            (Gesture::FLICK_UP, Key::Right),
            (Gesture::FLICK_DOWN, Key::Left),
            (Gesture::HOLD_RIGHT, Key::Down),
            (Gesture::DOUBLE_TAP, Key::Return),
            (Gesture::TWO_FINGER_FLICK_DOWN, Key::Escape),
            (Gesture::TWO_FINGER_FLICK_UP, Key::F1),
            (Gesture::THREE_FINGER_FLICK_UP, Key::Home),
            (Gesture::THREE_FINGER_FLICK_DOWN, Key::End),
            (Gesture::THREE_FINGER_FLICK_LEFT, Key::PageUp),
            (Gesture::THREE_FINGER_FLICK_RIGHT, Key::PageDown),
        ] {
            assert_eq!(menu_key(gesture), Some(key), "{gesture:?}");
        }
        for gesture in [
            Gesture::TAP,
            Gesture::TWO_FINGER_TAP,
            Gesture::TOUCH_AND_HOLD,
        ] {
            assert_eq!(menu_key(gesture), None, "{gesture:?}");
        }
    }
}
