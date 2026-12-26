//! Hello Hearken: the smallest complete Hearken game.

#[cfg(feature = "live")]
mod harbor;
#[cfg(feature = "online")]
pub mod online;
mod practice;
mod sound;
mod title;

use hearken::{Action, Chord, ControllerButton, Gesture, Key, PadChord};

pub use practice::Practice;
pub use title::Title;

/// The help document, compiled in.
pub const HELP: &str = include_str!("../help.md");
/// The same document for the touch screen, naming gestures instead of keys.
pub const HELP_TOUCH: &str = include_str!("../help_touch.md");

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

    #[cfg(feature = "lobby")]
    fn lobby() -> Option<hearken::LobbyConfig<Self>> {
        Some(
            hearken::LobbyConfig::new(|_| vec![online::pebbles_kind()])
                .title("Lobby and friends")
                .key(Chord::plain(Key::F3))
                // Holding announcements also disables a room's chat keys.
                .hold(|_, top| matches!(top, "harbor" | "text_entry")),
        )
    }

    #[cfg(feature = "live")]
    fn live_voice_chat() -> bool {
        true
    }

    #[cfg(feature = "live")]
    fn chat_for(_ctx: &hearken::Ctx<Self>, top: &str) -> Option<hearken::ChatConfig> {
        if top == "harbor" {
            None
        } else {
            Self::chat()
        }
    }

    /// The relay that emails problem reports, from `HELLO_HEARKEN_REPORTS_URL`
    /// (an https address, or http on this machine). A game of your own would
    /// name its relay here outright.
    #[cfg(feature = "report")]
    fn reports() -> Option<hearken::ReportConfig> {
        let endpoint = std::env::var("HELLO_HEARKEN_REPORTS_URL").ok()?;
        hearken::ReportConfig::new(Self::TITLE, env!("CARGO_PKG_VERSION"), endpoint)
    }
}

/// The controls the player can move to other keys and buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HelloAction {
    Count,
    Throttle,
}

impl Action for HelloAction {
    fn all() -> &'static [Self] {
        &[HelloAction::Count, HelloAction::Throttle]
    }
    fn id(self) -> &'static str {
        match self {
            HelloAction::Count => "count",
            HelloAction::Throttle => "throttle",
        }
    }
    fn label(self) -> &'static str {
        match self {
            HelloAction::Count => "Count",
            HelloAction::Throttle => "Engine",
        }
    }
    fn default_keys(self) -> &'static [Chord] {
        match self {
            HelloAction::Count => const { &[Chord::plain(Key::Space)] },
            HelloAction::Throttle => const { &[Chord::plain(Key::Up)] },
        }
    }
    fn default_pad(self) -> &'static [PadChord] {
        match self {
            HelloAction::Count => const { &[PadChord::plain(ControllerButton::A)] },
            HelloAction::Throttle => const { &[PadChord::plain(ControllerButton::X)] },
        }
    }
    /// On a touch screen: the commonest action gets the simplest gesture,
    /// and one that is held gets a swipe and hold.
    fn default_gestures(self) -> &'static [Gesture] {
        match self {
            HelloAction::Count => &[Gesture::DOUBLE_TAP],
            HelloAction::Throttle => &[Gesture::HOLD_UP],
        }
    }
}
