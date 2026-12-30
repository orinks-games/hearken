mod common;

use common::{TestData, TestGame};
use hearken_app::testing::Headless;
use hearken_app::{Ctx, InputEvent, Key, State};

struct MenuScreen {
    custom_silence: Option<Key>,
    silent_next: bool,
}

impl State<TestGame> for MenuScreen {
    fn name(&self) -> &'static str {
        "menu"
    }

    fn help(&self, _ctx: &Ctx<TestGame>) -> String {
        "Press Enter to play.".into()
    }

    fn enter(&mut self, ctx: &mut Ctx<TestGame>) {
        ctx.say("Main menu");
    }

    fn handle_input(&mut self, ctx: &mut Ctx<TestGame>, event: &InputEvent) {
        if let Some(key) = self.custom_silence {
            if event.pressed() == Some(key) {
                ctx.stop_speech();
                return;
            }
        }
        if event.pressed() == Some(Key::Return) {
            ctx.push(PlayScreen {
                speak_on_enter: !self.silent_next,
            });
        }
    }
}

struct PlayScreen {
    speak_on_enter: bool,
}

impl State<TestGame> for PlayScreen {
    fn name(&self) -> &'static str {
        "play"
    }

    fn help(&self, _ctx: &Ctx<TestGame>) -> String {
        "Gameplay help.".into()
    }

    fn enter(&mut self, ctx: &mut Ctx<TestGame>) {
        if self.speak_on_enter {
            ctx.say("Gameplay started");
        }
    }
}

#[test]
fn default_silence_key_contract_passes() {
    let mut h = Headless::<TestGame>::new(
        TestData::default(),
        MenuScreen {
            custom_silence: None,
            silent_next: false,
        },
    );
    h.assert_silence_key();
}

#[test]
fn custom_silence_key_contract_passes() {
    let mut h = Headless::<TestGame>::new(
        TestData::default(),
        MenuScreen {
            custom_silence: Some(Key::Space),
            silent_next: false,
        },
    );
    h.assert_silence_key_with(Key::Space);
}

#[test]
fn transition_speaks_contract_passes_and_returns_lines() {
    let mut h = Headless::<TestGame>::new(
        TestData::default(),
        MenuScreen {
            custom_silence: None,
            silent_next: false,
        },
    );
    let lines = h.assert_transition_speaks(|app| app.press(Key::Return));
    assert_eq!(h.screen(), "play");
    assert!(lines.iter().any(|l| l == "Gameplay started"));
}

#[test]
#[should_panic(expected = "spoke no main-channel lines")]
fn transition_speaks_contract_catches_silent_enter() {
    let mut h = Headless::<TestGame>::new(
        TestData::default(),
        MenuScreen {
            custom_silence: None,
            silent_next: true,
        },
    );
    h.assert_transition_speaks(|app| app.press(Key::Return));
}

#[test]
fn event_speech_routing_contract_passes_and_restores_duck_setting() {
    let mut h = Headless::<TestGame>::new(
        TestData::default(),
        MenuScreen {
            custom_silence: None,
            silent_next: false,
        },
    );
    h.app.ctx.settings.audio.duck_for_speech = false;
    h.assert_event_speech_routing();
    assert!(!h.app.ctx.settings.audio.duck_for_speech);
}
