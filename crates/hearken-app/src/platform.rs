//! What a phone or tablet does differently from a desktop: whether a
//! keyboard is connected, the screen reader's own gestures, haptics, and
//! the app going to the background.
//!
//! The gesture recognizer and everything a game sees are shared (see
//! [`crate::touch`]); only this module names an operating system. iPhone
//! and iPad are `ios` (Objective-C in `crates/hearken-app/ios`, compiled by
//! the build script), Android is `android`, and every desktop gets the
//! do-nothing `desktop` module.

use crate::input::InputEvent;
use crate::touch::Haptic;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
pub(crate) mod ios;

#[cfg(target_os = "android")]
use android as native;
#[cfg(target_os = "ios")]
use ios as native;

/// Whether this build is for a phone or tablet: the touch screen is the
/// main control, the system closes the app (no Quit row), and the store
/// updates it.
pub const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// What the native side reports besides fingers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeEvent {
    /// The screen reader's activate gesture (VoiceOver's double tap with
    /// direct touch off).
    Activate,
    /// The screen reader's back gesture (VoiceOver's two-finger scrub).
    Escape,
    /// VoiceOver's magic tap, a two-finger double tap.
    MagicTap,
    /// The screen reader's swipe up and down on an adjustable element.
    Increment,
    Decrement,
    /// The screen reader's three-finger scroll, by the way the fingers
    /// moved.
    Scroll(crate::touch::Direction),
    /// The app left the foreground, or its sound was taken.
    Paused,
    /// The app is in front again with its sound back.
    Resumed,
    /// A hardware keyboard was connected or removed.
    KeyboardChanged,
}

impl NativeEvent {
    /// The input event a screen sees for this.
    pub fn input(self) -> Option<InputEvent> {
        use crate::touch::{Direction, Gesture};
        Some(match self {
            NativeEvent::Activate => InputEvent::gesture(Gesture::DOUBLE_TAP),
            NativeEvent::Escape => InputEvent::gesture(Gesture::TWO_FINGER_FLICK_DOWN),
            NativeEvent::MagicTap => InputEvent::gesture(Gesture::TWO_FINGER_DOUBLE_TAP),
            // VoiceOver's swipe up is the previous item, as a flick left is.
            NativeEvent::Increment => InputEvent::gesture(Gesture::FLICK_LEFT),
            NativeEvent::Decrement => InputEvent::gesture(Gesture::FLICK_RIGHT),
            NativeEvent::Scroll(direction) => InputEvent::gesture(Gesture::flick_with(
                3,
                match direction {
                    // Scrolling down a page is a swipe up, and so on.
                    Direction::Down => Direction::Up,
                    Direction::Up => Direction::Down,
                    Direction::Left => Direction::Right,
                    Direction::Right => Direction::Left,
                },
            )),
            NativeEvent::Paused => InputEvent::AppPaused,
            NativeEvent::Resumed => InputEvent::AppResumed,
            NativeEvent::KeyboardChanged => return None,
        })
    }
}

/// Whether a hardware keyboard is connected. Always true on a desktop.
pub fn hardware_keyboard() -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        native::hardware_keyboard()
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        true
    }
}

/// Whether a screen reader that reads touches (VoiceOver, TalkBack) is
/// running. Always false on a desktop.
pub fn touch_screen_reader() -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        native::touch_screen_reader()
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        false
    }
}

/// Play a haptic. Does nothing on a desktop or a device with no motor.
pub fn haptic(_kind: Haptic) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    native::haptic(_kind);
}

/// Set the game's window up for touch: the screen reader's direct-touch
/// area, the sound session, the system gestures kept off the game's own.
/// `title` is what the screen reader calls the game's screen.
pub(crate) fn install(_title: &str) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    native::install(_title);
}

pub(crate) fn set_text_entry(_active: bool) {
    #[cfg(target_os = "ios")]
    ios::set_text_entry(_active);
}

/// What the native side reported since the last call.
pub(crate) fn poll() -> Vec<NativeEvent> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        native::poll()
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        Vec::new()
    }
}

/// Opens `url` in the player's browser, true when the system took it.
#[cfg(any(feature = "online", feature = "report"))]
pub(crate) fn open_url(url: &str) -> bool {
    #[cfg(target_os = "ios")]
    {
        native::open_url(url)
    }
    #[cfg(not(target_os = "ios"))]
    {
        sdl2::url::open_url(url).is_ok()
    }
}

/// Ask for the sound back after an interruption (a call, an alarm). True
/// when sound may play.
pub(crate) fn wake_audio() -> bool {
    #[cfg(target_os = "ios")]
    {
        native::wake_audio()
    }
    #[cfg(not(target_os = "ios"))]
    {
        true
    }
}

/// How many screen pixels make one point, the unit the gesture thresholds
/// are in. iPhone reports touches in points already.
pub(crate) fn pixels_per_point(_dpi: Option<f32>) -> f32 {
    #[cfg(target_os = "android")]
    {
        _dpi.map_or(1.0, |dpi| (dpi / 160.0).max(0.5))
    }
    #[cfg(not(target_os = "android"))]
    {
        1.0
    }
}

/// Which ways the screen may turn from now on, as SDL names them:
/// any of `Portrait`, `PortraitUpsideDown`, `LandscapeLeft` and
/// `LandscapeRight`, separated by spaces. A game locks the screen while the
/// player tilts the phone to steer, say, and frees it afterwards. Does
/// nothing off iPhone and iPad.
pub fn set_orientations(_names: &str) {
    #[cfg(target_os = "ios")]
    native::set_orientations(_names);
}

/// Run `main` the way the platform wants a program started. iOS hands the
/// main thread to UIKit first; everywhere else this just calls it.
pub(crate) fn launch(main: impl FnOnce() -> i32) -> i32 {
    #[cfg(target_os = "ios")]
    {
        native::launch(main)
    }
    #[cfg(not(target_os = "ios"))]
    {
        main()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::{Direction, Gesture};

    #[test]
    fn a_desktop_has_a_keyboard_and_no_touch_screen_reader() {
        if !MOBILE {
            assert!(hardware_keyboard());
            assert!(!touch_screen_reader());
            assert!(poll().is_empty());
        }
    }

    #[test]
    fn screen_reader_gestures_are_the_gestures_they_stand_for() {
        let gesture = |event: NativeEvent| event.input().and_then(|e| e.as_gesture());
        assert_eq!(gesture(NativeEvent::Activate), Some(Gesture::DOUBLE_TAP));
        assert_eq!(
            gesture(NativeEvent::Escape),
            Some(Gesture::TWO_FINGER_FLICK_DOWN)
        );
        assert_eq!(
            gesture(NativeEvent::MagicTap),
            Some(Gesture::TWO_FINGER_DOUBLE_TAP)
        );
        assert_eq!(gesture(NativeEvent::Increment), Some(Gesture::FLICK_LEFT));
        assert_eq!(gesture(NativeEvent::Decrement), Some(Gesture::FLICK_RIGHT));
        assert_eq!(
            gesture(NativeEvent::Scroll(Direction::Down)),
            Some(Gesture::THREE_FINGER_FLICK_UP)
        );
        assert_eq!(NativeEvent::Paused.input(), Some(InputEvent::AppPaused));
        assert_eq!(NativeEvent::KeyboardChanged.input(), None);
    }
}
