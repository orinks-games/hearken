//! Hello Hearken: a blank Hearken game. One screen: Space plays a sound,
//! F1 says the keys, Escape quits. Grow it from here.

use hearken::{
    Action, Bus, Chord, ControllerButton, Ctx, Gesture, InputEvent, Key, PadChord, State, TouchMode,
};

/// The help document, compiled in.
pub const HELP: &str = include_str!("../help.md");

pub struct HelloGame;

impl hearken::Game for HelloGame {
    const TITLE: &'static str = "Hello Hearken";
    const DATA_DIR: &'static str = "HelloHearken";
    const ENV_PREFIX: &'static str = "HELLO_HEARKEN";
    type Event = ();
    type Data = ();
    type Settings = ();
    type Action = HelloAction;
    type Category = hearken::NoCategory;
}

/// The controls the player can move to other keys and buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HelloAction {
    Ping,
}

impl Action for HelloAction {
    fn all() -> &'static [Self] {
        &[HelloAction::Ping]
    }
    fn id(self) -> &'static str {
        "ping"
    }
    fn label(self) -> &'static str {
        "Ping"
    }
    fn default_keys(self) -> &'static [Chord] {
        const { &[Chord::plain(Key::Space)] }
    }
    fn default_pad(self) -> &'static [PadChord] {
        const { &[PadChord::plain(ControllerButton::A)] }
    }
    /// On a touch screen.
    fn default_gestures(self) -> &'static [Gesture] {
        &[Gesture::DOUBLE_TAP]
    }
}

/// The only screen.
#[derive(Default)]
pub struct Start;

impl State<HelloGame> for Start {
    fn name(&self) -> &'static str {
        "start"
    }

    fn enter(&mut self, ctx: &mut Ctx<HelloGame>) {
        let ping = ctx.control_prompt(HelloAction::Ping);
        let quit = ctx.keys_or_touch(" Escape quits.", "");
        ctx.say(format!("Hello Hearken. {ping} to ping.{quit}"));
    }

    /// Gestures here are the game's own, not a menu's.
    fn touch_mode(&self) -> TouchMode {
        TouchMode::Play
    }

    /// Escape quits here, and switching apps on a phone must not.
    fn app_paused(&mut self, _ctx: &mut Ctx<HelloGame>) {}

    fn handle_input(&mut self, ctx: &mut Ctx<HelloGame>, event: &InputEvent) {
        if event.is_repeat() {
            return;
        }
        if ctx.action_for(event) == Some(HelloAction::Ping) {
            // sounds/ping.ogg (or .wav, .opus, ...); a beep until it exists.
            ctx.audio.play("ping", Bus::EFFECTS);
        } else if event.pressed() == Some(Key::Escape) {
            ctx.quit();
        }
    }

    fn lines(&self, _ctx: &Ctx<HelloGame>) -> Vec<String> {
        vec!["Hello Hearken".to_string()]
    }

    fn help(&self, ctx: &Ctx<HelloGame>) -> String {
        format!(
            "{} to play the ping sound.{}",
            ctx.control_prompt(HelloAction::Ping),
            ctx.keys_or_touch(" Escape quits.", "")
        )
    }
}
