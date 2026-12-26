//! Android's side of [`crate::platform`].
//!
//! Fingers arrive as SDL finger events and go through the shared
//! recognizer, so gestures need nothing here. What is left is what only
//! the Android framework can answer, and each is a slot to fill through
//! JNI once a game ships on Android: whether TalkBack is running (then the
//! activity's view should be marked so touches pass through to the game,
//! as the direct-touch area does on iPhone), TalkBack's own back gesture,
//! the vibrator, and whether a hardware keyboard is attached. Until then
//! each answers the way a phone with no screen reader and no keyboard
//! would, and a haptic does nothing.

use super::NativeEvent;
use crate::touch::Haptic;

/// `Configuration.keyboard != KEYBOARD_NOKEYS`, once wired through JNI.
pub(super) fn hardware_keyboard() -> bool {
    false
}

/// `AccessibilityManager.isTouchExplorationEnabled()`, once wired.
pub(super) fn touch_screen_reader() -> bool {
    false
}

/// `Vibrator.vibrate(VibrationEffect)`, once wired. SDL's own haptic API
/// does not reach the phone's vibrator.
pub(super) fn haptic(_kind: Haptic) {}

/// Nothing to set up: SDL's activity delivers the fingers.
pub(super) fn install(_title: &str) {}

/// TalkBack's gestures and the activity's pause and resume, once wired.
/// SDL reports the activity's lifecycle itself; see `sdl_shell`.
pub(super) fn poll() -> Vec<NativeEvent> {
    Vec::new()
}
