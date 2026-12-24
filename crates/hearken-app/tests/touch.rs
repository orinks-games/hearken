//! Gestures through the app: menus, play, prompts and help.

mod common;

use common::{take_log, Probe, TestAction as T, TestData, TestGame};
use hearken_app::bindings::KeyBindings;
use hearken_app::menu::{Menu, MenuCore, MenuItem, TOUCH_INTRO_HELP};
use hearken_app::{
    ControllerButton, Ctx, Gesture, Haptic, Headless, InputEvent, Key, State, TouchMode,
};

struct Rows {
    menu: MenuCore<Self, TestGame>,
    volume: i32,
}

impl Rows {
    fn new() -> Self {
        Rows {
            menu: MenuCore::new("Rows"),
            volume: 5,
        }
    }
}

impl Menu for Rows {
    type Game = TestGame;

    fn name(&self) -> &'static str {
        "rows"
    }
    fn menu(&self) -> &MenuCore<Self, TestGame> {
        &self.menu
    }
    fn menu_mut(&mut self) -> &mut MenuCore<Self, TestGame> {
        &mut self.menu
    }
    fn build_items(&mut self, _ctx: &mut Ctx<TestGame>) -> Vec<MenuItem<Self, TestGame>> {
        let mut items = vec![
            MenuItem::new("Start", |_s: &mut Self, ctx: &mut Ctx<TestGame>| {
                ctx.push(Play)
            })
            .help("Enter starts a game."),
            MenuItem::new(
                hearken_app::menu::Label::dynamic(|s: &Self, _| format!("Volume {}", s.volume)),
                |_s: &mut Self, _ctx: &mut Ctx<TestGame>| {},
            )
            .adjustable(|s: &mut Self, _, delta| s.volume += delta),
        ];
        for n in 3..=25 {
            items.push(MenuItem::inert(format!("Row {n}")));
        }
        items
    }
    fn on_escape(&mut self, ctx: &mut Ctx<TestGame>) {
        ctx.say("Back.");
    }
}

/// A screen in play: writes what it is told into the game's log.
struct Play;

impl State<TestGame> for Play {
    fn name(&self) -> &'static str {
        "play"
    }
    fn touch_mode(&self) -> TouchMode {
        TouchMode::Play
    }
    fn handle_input(&mut self, ctx: &mut Ctx<TestGame>, event: &InputEvent) {
        let line = match event {
            InputEvent::KeyDown { key, .. } => format!("key {key:?}"),
            InputEvent::Gesture { gesture, repeat } => format!(
                "{}{} -> {:?}",
                gesture.id(),
                if *repeat { " again" } else { "" },
                ctx.action_for(event)
            ),
            InputEvent::GestureEnd { gesture } => {
                format!("{} ends -> {:?}", gesture.id(), ctx.action_released(event))
            }
            other => format!("{other:?}"),
        };
        ctx.game.log.push(line);
        if event.pressed() == Some(Key::Escape) {
            ctx.pop();
        }
    }
    fn help(&self, ctx: &Ctx<TestGame>) -> String {
        format!("{} to jump.", ctx.control_prompt(T::Jump))
    }
}

fn menu() -> Headless<TestGame> {
    let mut h = Headless::new(TestData::default(), Rows::new());
    h.clear();
    h
}

fn play() -> Headless<TestGame> {
    let mut h = Headless::new(TestData::default(), Play);
    h.clear();
    h
}

#[test]
fn menu_gestures_move_choose_adjust_and_go_back() {
    let mut h = menu();
    h.gesture(Gesture::FLICK_RIGHT);
    assert_eq!(h.spoken(), ["Volume 5. 2 of 25."]);
    h.clear();
    h.gesture(Gesture::FLICK_UP);
    h.gesture(Gesture::FLICK_UP);
    h.gesture(Gesture::FLICK_DOWN);
    assert_eq!(h.spoken().last().unwrap(), "Volume 6. 2 of 25.");
    h.clear();
    h.gesture(Gesture::FLICK_LEFT);
    assert_eq!(h.spoken(), ["Start. 1 of 25."]);
    h.clear();
    h.gesture(Gesture::TWO_FINGER_FLICK_DOWN);
    assert_eq!(h.spoken(), ["Back."]);
    h.gesture(Gesture::DOUBLE_TAP);
    assert_eq!(h.app.top_name(), "play");
}

#[test]
fn a_tap_reads_the_row_again_and_three_fingers_jump() {
    let mut h = menu();
    h.gesture(Gesture::TAP);
    assert_eq!(h.spoken(), ["Start. 1 of 25."]);
    h.clear();
    h.gesture(Gesture::THREE_FINGER_FLICK_DOWN);
    assert_eq!(h.spoken(), ["Row 25. 25 of 25."]);
    h.clear();
    h.gesture(Gesture::THREE_FINGER_FLICK_UP);
    assert_eq!(h.spoken(), ["Start. 1 of 25."]);
    h.clear();
    h.gesture(Gesture::THREE_FINGER_FLICK_RIGHT);
    assert_eq!(h.spoken(), ["Row 11. 11 of 25."]);
    h.gesture(Gesture::THREE_FINGER_FLICK_RIGHT);
    h.gesture(Gesture::THREE_FINGER_FLICK_RIGHT);
    assert_eq!(h.spoken().last().unwrap(), "Row 25. 25 of 25.");
    h.clear();
    h.gesture(Gesture::THREE_FINGER_FLICK_LEFT);
    assert_eq!(h.spoken(), ["Row 15. 15 of 25."]);
}

#[test]
fn a_swipe_and_hold_in_a_menu_keeps_moving_until_it_lifts() {
    let mut h = menu();
    h.stroke(1, (60.0, 0.0), 0.05, false);
    assert!(h.spoken().is_empty(), "not yet a hold");
    h.frame(0.2);
    assert_eq!(h.spoken(), ["Volume 5. 2 of 25."]);
    h.clear();
    h.frame(0.45);
    h.frame(0.2);
    assert_eq!(h.spoken(), ["Row 3. 3 of 25.", "Row 4. 4 of 25."]);
    h.clear();
    h.lift_stroke(1, (60.0, 0.0));
    h.frame(1.0);
    assert!(h.spoken().is_empty());
}

#[test]
fn real_strokes_are_read_as_gestures() {
    let mut h = menu();
    h.stroke(1, (45.0, 3.0), 0.06, true);
    assert_eq!(h.spoken(), ["Volume 5. 2 of 25."]);
    h.clear();
    // Two taps in a row choose; one tap alone reads the row.
    h.stroke(1, (0.0, 0.0), 0.05, true);
    h.frame(0.4);
    assert_eq!(h.spoken(), ["Volume 5. 2 of 25."]);
    h.stroke(2, (0.0, 70.0), 0.08, true);
    assert_eq!(h.spoken().last().unwrap(), "Back.");
    h.stroke(1, (-45.0, 0.0), 0.06, true);
    h.stroke(1, (0.0, 0.0), 0.05, true);
    h.frame(0.1);
    h.stroke(1, (0.0, 0.0), 0.05, true);
    h.frame(0.4);
    assert_eq!(h.app.top_name(), "play");
}

#[test]
fn a_two_finger_tap_stops_speech_and_reaches_no_screen() {
    let mut h = Headless::new(TestData::default(), Probe::new("probe"));
    take_log(&mut h.app.ctx);
    let stops = h.speech.borrow().stop_calls();
    h.gesture(Gesture::TWO_FINGER_TAP);
    assert!(h.speech.borrow().stop_calls() > stops);
    assert!(take_log(&mut h.app.ctx).is_empty());
}

#[test]
fn a_two_finger_flick_up_reads_help_in_touch_words() {
    let mut h = menu();
    h.gesture(Gesture::TWO_FINGER_FLICK_UP);
    assert_eq!(h.spoken(), ["A double tap starts a game."]);
    h.clear();
    h.gesture(Gesture::FLICK_RIGHT);
    h.clear();
    h.gesture(Gesture::TWO_FINGER_FLICK_UP);
    assert_eq!(h.spoken(), [TOUCH_INTRO_HELP]);
    // A key press brings the keyboard's words back.
    h.clear();
    h.press(Key::F1);
    assert_eq!(h.spoken(), [hearken_app::menu::DEFAULT_INTRO_HELP]);
}

#[test]
fn a_screen_that_reads_keys_gets_keys_from_gestures() {
    let mut h = Headless::new(TestData::default(), Probe::new("probe"));
    take_log(&mut h.app.ctx);
    h.gesture(Gesture::FLICK_RIGHT);
    h.gesture(Gesture::DOUBLE_TAP);
    h.gesture(Gesture::TWO_FINGER_FLICK_DOWN);
    h.gesture(Gesture::TWO_FINGER_DOUBLE_TAP);
    let log = take_log(&mut h.app.ctx);
    assert_eq!(
        log[..3],
        ["probe key Down", "probe key Return", "probe key Escape"]
    );
    assert!(log[3].contains("Gesture"), "{log:?}");
}

#[test]
fn in_play_gestures_are_the_games_actions() {
    let mut h = play();
    h.gesture(Gesture::DOUBLE_TAP);
    h.gesture(Gesture::THREE_FINGER_TAP);
    h.gesture(Gesture::FLICK_UP);
    // No action has it: the screen still hears it.
    h.gesture(Gesture::FLICK_LEFT);
    assert_eq!(
        take_log(&mut h.app.ctx),
        [
            "double_tap -> Some(Jump)",
            "3_tap -> Some(Map)",
            "flick_up -> Some(Horn)",
            "flick_left -> None",
        ]
    );
}

#[test]
fn a_held_swipe_is_a_held_control_until_it_lifts() {
    let mut h = play();
    assert!(!h.app.ctx.action_held(T::Duck));
    h.gesture(Gesture::HOLD_DOWN);
    assert!(h.app.ctx.action_held(T::Duck));
    assert_eq!(h.app.ctx.held_gesture(), Some(Gesture::HOLD_DOWN));
    h.send(InputEvent::Gesture {
        gesture: Gesture::HOLD_DOWN,
        repeat: true,
    });
    h.lift(Gesture::HOLD_DOWN);
    assert!(!h.app.ctx.action_held(T::Duck));
    assert_eq!(
        take_log(&mut h.app.ctx),
        [
            "hold_down -> Some(Duck)",
            "hold_down again -> Some(Duck)",
            "hold_down ends -> Some(Duck)",
        ]
    );
}

#[test]
fn a_swipe_and_hold_with_no_action_of_its_own_repeats_its_flick() {
    let mut h = play();
    h.gesture(Gesture::HOLD_UP);
    h.send(InputEvent::Gesture {
        gesture: Gesture::HOLD_UP,
        repeat: true,
    });
    assert!(h.app.ctx.action_held(T::Horn));
    assert_eq!(h.app.ctx.held_gesture(), Some(Gesture::HOLD_UP));
    h.lift(Gesture::HOLD_UP);
    assert!(!h.app.ctx.action_held(T::Horn));
    assert_eq!(
        take_log(&mut h.app.ctx),
        [
            "flick_up -> Some(Horn)",
            "flick_up again -> Some(Horn)",
            "hold_up ends -> Some(Horn)",
        ]
    );
}

#[test]
fn in_play_two_finger_flicks_are_back_and_help() {
    let mut h = Headless::new(TestData::default(), Rows::new());
    h.gesture(Gesture::DOUBLE_TAP);
    h.clear();
    h.gesture(Gesture::TWO_FINGER_FLICK_UP);
    assert_eq!(h.spoken(), ["Double tap to jump."]);
    h.gesture(Gesture::TWO_FINGER_FLICK_DOWN);
    assert_eq!(h.app.top_name(), "rows");
}

#[test]
fn a_hold_ends_when_the_screen_changes_or_the_app_leaves() {
    let mut h = Headless::new(TestData::default(), Rows::new());
    h.gesture(Gesture::DOUBLE_TAP);
    h.gesture(Gesture::HOLD_DOWN);
    take_log(&mut h.app.ctx);
    h.send(InputEvent::AppPaused);
    assert_eq!(h.app.ctx.held_gesture(), None);
    // The hold ends, and a screen in play gets Escape: its pause.
    assert_eq!(
        take_log(&mut h.app.ctx),
        ["hold_down ends -> Some(Duck)", "key Escape"]
    );
    assert_eq!(h.app.top_name(), "rows");
    h.clear();
    h.send(InputEvent::AppResumed);
    assert_eq!(h.spoken(), ["Rows.", "Start. 1 of 25."]);
}

#[test]
fn prompts_name_the_control_the_player_is_on() {
    let mut h = play();
    assert!(!h.app.ctx.uses_touch(), "a desktop starts on the keyboard");
    assert_eq!(h.app.ctx.control_name(T::Jump), "Space");
    assert_eq!(h.app.ctx.control_prompt(T::Jump), "Press Space");
    assert_eq!(h.app.ctx.keys_or_touch("keys", "touch"), "keys");

    h.gesture(Gesture::TAP);
    assert!(h.app.ctx.uses_touch());
    assert_eq!(h.app.ctx.control_name(T::Jump), "double tap");
    assert_eq!(h.app.ctx.control_prompt(T::Jump), "Double tap");
    assert_eq!(h.app.ctx.control_name(T::Duck), "swipe down and hold");
    assert_eq!(h.app.ctx.control_prompt(T::Map), "Tap with three fingers");
    assert_eq!(h.app.ctx.keys_or_touch("keys", "touch"), "touch");

    h.press(Key::A);
    assert_eq!(h.app.ctx.control_name(T::Jump), "Space");

    h.gesture(Gesture::TAP);
    h.connect_pad();
    h.send(InputEvent::button(ControllerButton::A));
    assert_eq!(h.app.ctx.control_name(T::Jump), "the A button");
}

#[test]
fn bindings_find_the_action_for_a_gesture() {
    let bindings = KeyBindings::<T>::default();
    assert_eq!(
        bindings.gesture_action_for(Gesture::DOUBLE_TAP),
        Some(T::Jump)
    );
    assert_eq!(
        bindings.gesture_action_for(Gesture::HOLD_DOWN),
        Some(T::Duck)
    );
    // A flick is not the hold in its direction, but a hold is its flick.
    assert_eq!(bindings.gesture_action_for(Gesture::FLICK_DOWN), None);
    assert_eq!(bindings.gesture_action_for(Gesture::HOLD_UP), Some(T::Horn));
    assert_eq!(bindings.gesture_action_for(Gesture::TAP), None);
    assert_eq!(bindings.gestures(T::Map), [Gesture::THREE_FINGER_TAP]);
    assert_eq!(bindings.gesture_spoken(T::Horn), "flick up");
}

#[test]
fn gestures_are_answered_with_haptics_unless_turned_off() {
    let mut h = play();
    h.gesture(Gesture::DOUBLE_TAP);
    h.gesture(Gesture::HOLD_DOWN);
    h.send(InputEvent::Gesture {
        gesture: Gesture::HOLD_DOWN,
        repeat: true,
    });
    assert_eq!(h.app.ctx.take_haptics(), [Haptic::Step, Haptic::Hold]);
    h.app.ctx.settings.touch.haptics = false;
    h.gesture(Gesture::DOUBLE_TAP);
    assert!(h.app.ctx.take_haptics().is_empty());
}
