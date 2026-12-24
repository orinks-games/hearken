//! Controller keys: stick directions and triggers as inputs of their own,
//! and free pad inputs pressing keyboard keys.

mod common;

use common::{take_log, TestData, TestGame};
use hearken_app::pad_keys::{PadKeys, ENGINE_PAD_KEYS};
use hearken_app::screens::PadKeysScreen;
use hearken_app::{
    ControllerAxis as Ax, ControllerButton as B, Ctx, Headless, InputEvent, Key, PadChord, PadKey,
    State,
};

/// A play screen that logs what it reads, with J on the right trigger and
/// Home on right bumper plus X by default.
struct Play {
    text: bool,
}

const PLAY_KEYS: &[PadKey] = &[
    (PadChord::plain(B::RightTrigger), Key::J),
    (PadChord::modified(B::LeftTrigger), Key::Home),
    // X is the Duck action's: the action wins.
    (PadChord::plain(B::X), Key::K),
];

impl State<TestGame> for Play {
    fn name(&self) -> &'static str {
        "play"
    }
    fn pad_keys(&self) -> &'static [PadKey] {
        PLAY_KEYS
    }
    fn takes_text(&self) -> bool {
        self.text
    }
    fn handle_input(&mut self, ctx: &mut Ctx<TestGame>, event: &InputEvent) {
        let line = match event {
            InputEvent::KeyDown { key, text, .. } => format!("down {key:?} {text:?}"),
            InputEvent::KeyUp { key, .. } => format!("up {key:?}"),
            InputEvent::ControllerButtonDown { button, .. } => format!("button {button:?}"),
            InputEvent::ControllerButtonUp { button, .. } => format!("button up {button:?}"),
            _ => return,
        };
        ctx.game.log.push(line);
    }
    fn help(&self, _ctx: &Ctx<TestGame>) -> String {
        "play help".into()
    }
}

fn play() -> Headless<TestGame> {
    let mut h = Headless::new(TestData::default(), Play { text: false });
    h.connect_pad();
    h.frame(0.0);
    take_log(&mut h.app.ctx);
    h.clear();
    h
}

fn axis(axis: Ax, value: f64) -> InputEvent {
    InputEvent::axis(axis, (value * 32767.0) as i16)
}

#[test]
fn the_left_stick_is_the_arrow_keys_by_default_and_holds_them() {
    let mut h = play();
    h.send(axis(Ax::LeftY, -1.0));
    assert!(h.app.ctx.held.is_pressed(Key::Up));
    assert!(h.app.ctx.controller.is_down(B::LeftStickUp));
    h.send(axis(Ax::LeftY, 0.0));
    assert!(!h.app.ctx.held.is_pressed(Key::Up));
    assert_eq!(take_log(&mut h.app.ctx), ["down Up None", "up Up"]);
}

#[test]
fn a_stick_presses_past_its_threshold_and_lets_go_under_a_lower_one() {
    let mut h = play();
    h.send(axis(Ax::LeftX, 0.5));
    assert!(take_log(&mut h.app.ctx).is_empty(), "not far enough yet");
    h.send(axis(Ax::LeftX, 0.8));
    h.send(axis(Ax::LeftX, 0.45));
    assert_eq!(take_log(&mut h.app.ctx), ["down Right None"], "still held");
    h.send(axis(Ax::LeftX, 0.2));
    assert_eq!(take_log(&mut h.app.ctx), ["up Right"]);
}

#[test]
fn a_stick_pushed_off_straight_presses_only_its_stronger_direction() {
    let mut h = play();
    h.send(axis(Ax::LeftX, 0.7));
    h.send(axis(Ax::LeftY, 0.9));
    // Right pressed first and stays; Down never beat it while Right was
    // the stronger push when it crossed.
    let log = take_log(&mut h.app.ctx);
    assert_eq!(log[0], "down Right None");
    h.send(axis(Ax::LeftX, 0.0));
    h.send(axis(Ax::LeftY, 0.0));
    h.send(axis(Ax::LeftY, 0.9));
    let log = take_log(&mut h.app.ctx);
    assert!(log.contains(&"down Down None".to_string()), "{log:?}");
}

#[test]
fn the_right_stick_and_triggers_are_buttons_of_their_own() {
    let mut h = play();
    h.send(axis(Ax::RightX, -1.0));
    h.send(axis(Ax::RightX, 0.0));
    h.send(axis(Ax::TriggerLeft, 1.0));
    h.send(axis(Ax::TriggerLeft, 0.0));
    assert_eq!(
        take_log(&mut h.app.ctx),
        [
            "button RightStickLeft",
            "button up RightStickLeft",
            // The left trigger is Backspace by default.
            "down Backspace None",
            "up Backspace"
        ]
    );
}

#[test]
fn a_screen_default_presses_its_key_with_the_typed_letter() {
    let mut h = play();
    h.send(axis(Ax::TriggerRight, 1.0));
    assert!(h.app.ctx.held.is_pressed(Key::J));
    h.send(axis(Ax::TriggerRight, 0.0));
    assert_eq!(take_log(&mut h.app.ctx), ["down J Some('j')", "up J"]);
}

#[test]
fn the_second_layer_has_keys_of_its_own() {
    let mut h = play();
    h.send(InputEvent::button(B::RightShoulder));
    h.send(axis(Ax::TriggerLeft, 1.0));
    h.send(axis(Ax::TriggerLeft, 0.0));
    h.send(InputEvent::button_up(B::RightShoulder));
    let log = take_log(&mut h.app.ctx);
    assert!(log.contains(&"down Home None".to_string()), "{log:?}");
    assert!(log.contains(&"up Home".to_string()), "{log:?}");
}

#[test]
fn a_game_action_keeps_its_button() {
    let mut h = play();
    h.send(InputEvent::button(B::X));
    assert_eq!(take_log(&mut h.app.ctx), ["button X"]);
}

#[test]
fn the_players_choice_outranks_the_screen_and_nothing_takes_a_default_off() {
    let mut h = play();
    let trigger = PadChord::plain(B::RightTrigger);
    h.app.ctx.pad_keys.set(trigger, Some(Key::Num3), PLAY_KEYS);
    h.send(axis(Ax::TriggerRight, 1.0));
    h.send(axis(Ax::TriggerRight, 0.0));
    assert_eq!(take_log(&mut h.app.ctx), ["down Num3 Some('3')", "up Num3"]);
    let stick = PadChord::plain(B::LeftStickUp);
    h.app.ctx.pad_keys.set(stick, None, PLAY_KEYS);
    h.send(axis(Ax::LeftY, -1.0));
    assert_eq!(take_log(&mut h.app.ctx), ["button LeftStickUp"]);
}

#[test]
fn a_screen_taking_whole_keys_gets_the_button_itself() {
    let mut h = Headless::new(TestData::default(), Play { text: true });
    h.connect_pad();
    h.frame(0.0);
    take_log(&mut h.app.ctx);
    h.send(axis(Ax::LeftY, -1.0));
    assert_eq!(take_log(&mut h.app.ctx), ["button LeftStickUp"]);
}

#[test]
fn releasing_lets_go_of_the_key_it_pressed_even_after_the_layer_changes() {
    let mut h = play();
    h.send(InputEvent::button(B::RightShoulder));
    h.send(axis(Ax::TriggerLeft, 1.0));
    h.send(InputEvent::button_up(B::RightShoulder));
    assert!(h.app.ctx.held.is_pressed(Key::Home));
    h.send(axis(Ax::TriggerLeft, 0.0));
    assert!(!h.app.ctx.held.is_pressed(Key::Home));
}

#[test]
fn unplugging_the_pad_lets_go_of_its_keys() {
    let mut h = play();
    h.send(axis(Ax::TriggerRight, 1.0));
    assert!(h.app.ctx.held.is_pressed(Key::J));
    h.send(InputEvent::ControllerRemoved { instance_id: 0 });
    assert!(!h.app.ctx.held.is_pressed(Key::J));
}

#[test]
fn the_choices_save_and_read_back() {
    let mut keys = PadKeys::default();
    keys.set(PadChord::plain(B::RightTrigger), Some(Key::R), &[]);
    keys.set(PadChord::modified(B::Y), Some(Key::Num1), &[]);
    keys.set(PadChord::plain(B::LeftStickUp), None, &[]);
    // Back on its default: dropped.
    keys.set(PadChord::plain(B::LeftStickDown), Some(Key::Down), &[]);
    let mut saved = Default::default();
    keys.store(&mut saved);
    assert_eq!(
        saved,
        [
            ("lstick_up".to_string(), String::new()),
            ("mod+y".to_string(), "1".to_string()),
            ("right_trigger".to_string(), "r".to_string()),
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(
        PadKeys::from_saved(&saved).key(PadChord::plain(B::RightTrigger), &[]),
        Some(Key::R)
    );
    // A fixed input or key in a hand-edited file is skipped.
    let bad = [
        ("a".to_string(), "r".to_string()),
        ("x".to_string(), "escape".to_string()),
    ]
    .into_iter()
    .collect();
    assert!(PadKeys::from_saved(&bad).is_default());
}

#[test]
fn the_engine_puts_the_arrows_on_the_left_stick() {
    let keys = PadKeys::default();
    for (chord, key) in ENGINE_PAD_KEYS {
        assert_eq!(keys.key(*chord, &[]), Some(*key));
    }
    assert_eq!(keys.key(PadChord::plain(B::RightStickUp), &[]), None);
}

#[test]
fn the_controller_keys_screen_adds_a_button_and_steps_its_key() {
    let mut h = play();
    h.app.ctx.push(PadKeysScreen::<TestGame>::new());
    h.frame(0.0);
    let spoken = h.spoken();
    assert_eq!(spoken[0], "Controller keys.");
    h.clear();
    // The game's own defaults are listed under it: the stick's four
    // arrows, the right trigger's J, right bumper plus left trigger's Home.
    // X is listed as the action it has.
    h.press(Key::End);
    h.press(Key::Up);
    h.clear();
    // "Add a controller button": the right stick pushed right.
    h.press(Key::Return);
    assert_eq!(
        h.spoken(),
        ["Press a controller button. Hold the right bumper for the second layer. B stops."]
    );
    h.clear();
    h.send(InputEvent::button(B::A));
    assert_eq!(h.spoken(), ["A chooses. Press another, or B to stop."]);
    h.clear();
    h.send(InputEvent::button(B::X));
    assert_eq!(
        h.spoken(),
        ["The X button is used for Duck. Press another, or B to stop."]
    );
    h.clear();
    h.send(axis(Ax::RightX, 1.0));
    h.send(axis(Ax::RightX, 0.0));
    assert_eq!(
        h.spoken(),
        ["Right stick right added. Left and Right choose its key."]
    );
    h.clear();
    h.press(Key::Right);
    assert_eq!(h.spoken(), ["A."]);
    h.press(Key::Right);
    assert_eq!(
        h.app.ctx.settings.controller.keys.get("rstick_right"),
        Some(&"b".to_string())
    );
    h.clear();
    // Enter, then a key from the keyboard.
    h.press(Key::Return);
    h.clear();
    h.press(Key::F5);
    assert_eq!(h.spoken(), ["Right stick right is now F5."]);
    assert_eq!(
        h.app
            .ctx
            .pad_keys
            .key(PadChord::plain(B::RightStickRight), &[]),
        Some(Key::F5)
    );
}

#[test]
fn a_prompt_names_the_pad_input_for_a_key_on_the_controller() {
    let mut h = play();
    assert_eq!(h.app.ctx.key_name(Key::J), "J");
    h.send(InputEvent::button(B::Y));
    assert_eq!(h.app.ctx.key_name(Key::J), "the right trigger");
}

#[test]
fn the_controller_keys_list_goes_stick_by_stick_and_a_row_with_an_action_takes_no_key() {
    let mut h = play();
    h.app.ctx.push(PadKeysScreen::<TestGame>::new());
    h.frame(0.0);
    let rows: Vec<PadChord> = h.app.ctx.pad_keys.listed(PLAY_KEYS);
    assert_eq!(
        rows,
        [
            PadChord::plain(B::LeftStickUp),
            PadChord::plain(B::LeftStickRight),
            PadChord::plain(B::LeftStickDown),
            PadChord::plain(B::LeftStickLeft),
            PadChord::plain(B::LeftTrigger),
            PadChord::plain(B::RightTrigger),
            PadChord::plain(B::X),
            PadChord::modified(B::LeftTrigger),
        ]
    );
    h.press(Key::Home);
    for _ in 0..6 {
        h.press(Key::Down);
    }
    h.clear();
    h.press(Key::Return);
    assert_eq!(h.spoken(), ["X button is used for Duck."]);
    h.clear();
    h.press(Key::K);
    h.press(Key::Right);
    assert_eq!(h.spoken(), ["X button is used for Duck."]);
    assert!(h.app.ctx.settings.controller.keys.is_empty());
}

#[test]
fn the_left_trigger_is_backspace_until_the_player_or_a_screen_moves_it() {
    let keys = PadKeys::default();
    let trigger = PadChord::plain(B::LeftTrigger);
    assert_eq!(keys.key(trigger, &[]), Some(Key::Backspace));
    // A screen's own key for the trigger comes first.
    assert_eq!(keys.key(trigger, &[(trigger, Key::C)]), Some(Key::C));
    let mut h = play();
    h.app.ctx.pad_keys.set(trigger, None, PLAY_KEYS);
    h.send(axis(Ax::TriggerLeft, 1.0));
    h.send(axis(Ax::TriggerLeft, 0.0));
    assert_eq!(
        take_log(&mut h.app.ctx),
        ["button LeftTrigger", "button up LeftTrigger"]
    );
}
