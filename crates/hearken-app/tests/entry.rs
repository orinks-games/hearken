mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Probe, TestData, TestGame};
use hearken_app::screens::text_entry::INSTRUCTIONS;
use hearken_app::screens::{TextEntryScreen, TimedMessage};
use hearken_app::shell::NativeTextField;
use hearken_app::{ControllerButton, Ctx, Headless, InputEvent, Key, Shell, State};
use hearken_speech::SpeechChannel;

/// A name field over a root screen. What Enter hands back lands in the
/// returned list.
fn field() -> (Headless<TestGame>, Rc<RefCell<Vec<String>>>) {
    let confirmed = Rc::new(RefCell::new(Vec::new()));
    let seen = confirmed.clone();
    let mut h = Headless::new(TestData::default(), Probe::new("root"));
    h.app.ctx.push(TextEntryScreen::<TestGame>::new(
        "New player",
        "Name",
        move |_ctx: &mut Ctx<TestGame>, text: &str| seen.borrow_mut().push(text.to_string()),
    ));
    h.frame(0.0);
    (h, confirmed)
}

fn type_text(h: &mut Headless<TestGame>, text: &str) {
    for ch in text.chars() {
        h.send(InputEvent::typed(ch));
    }
}

#[test]
fn native_edits_preserve_the_caret_and_normalize_pasted_text() {
    let (mut h, _) = field();
    let mut entry = TextEntryScreen::unlabelled("Name", |_: &mut Ctx<TestGame>, _| {}).max_len(4);
    entry.apply_native_text_edit(&mut h.app.ctx, "A😀\nBCExtra", 4);
    let native = entry.native_text_field().unwrap();
    assert_eq!(native.label, "Name");
    assert_eq!(native.text, "A😀BC");
    assert_eq!(native.cursor, 3);
    assert_eq!(entry.cursor(), 2);

    entry.apply_native_text_edit(&mut h.app.ctx, "A😀BC", 1);
    assert_eq!(entry.cursor(), 1);
    assert_eq!(entry.native_text_field().unwrap().cursor, 1);
    h.clear();
    entry.apply_native_text_edit(&mut h.app.ctx, "Ax😀BC", 2);
    assert_eq!(entry.text(), "A😀BC");
    assert_eq!(entry.cursor(), 1);
    assert_eq!(h.spoken(), ["The field is full."]);
    entry.apply_native_text_edit(&mut h.app.ctx, "", 0);
    assert!(entry.text().is_empty());
    assert_eq!(entry.cursor(), 0);
}

#[test]
fn native_fields_require_editable_text() {
    let (mut h, _) = field();
    let mut entry = TextEntryScreen::unlabelled("Chat", |_: &mut Ctx<TestGame>, _| {}).ready_lines(
        vec!["Hello".into()],
        Some("Sign in first.".into()),
        |_, _| {},
    );
    assert!(entry.native_text_field().is_none());
    entry.apply_native_text_edit(&mut h.app.ctx, "Hello", 5);
    assert!(entry.text().is_empty());
    assert!(Probe::new("capture").native_text_field().is_none());
}

#[test]
fn the_native_edit_arrives_before_return_and_the_field_closes_on_exit() {
    #[derive(Default)]
    struct NativeShell {
        fields: Vec<Option<NativeTextField>>,
        typing: Vec<bool>,
    }

    impl Shell for NativeShell {
        fn poll(&mut self) -> Vec<InputEvent> {
            vec![InputEvent::key(Key::Return)]
        }

        fn render(&mut self, _: &[String]) {}

        fn frame(&mut self) -> f64 {
            0.0
        }

        fn wants_native_text_field(&self) -> bool {
            true
        }

        fn set_native_text_field(&mut self, field: Option<NativeTextField>) -> bool {
            let open = field.is_some();
            self.fields.push(field);
            open
        }

        fn take_native_text_edit(&mut self) -> Option<(String, usize)> {
            Some(("A😀b".into(), 3))
        }

        fn set_text_input(&mut self, on: bool) {
            self.typing.push(on);
        }
    }

    let (mut h, confirmed) = field();
    let mut shell = NativeShell::default();
    h.app
        .run_with(&mut shell, |app, _, _| app.ctx.running = false);
    assert_eq!(*confirmed.borrow(), ["A😀b"]);
    assert_eq!(shell.fields[0].as_ref().unwrap().label, "Name");
    assert_eq!(shell.fields[1].as_ref().unwrap().cursor, 3);
    assert!(shell.fields.last().unwrap().is_none());
    assert!(shell.typing.iter().all(|on| !on));
}

#[test]
fn the_field_says_what_it_is_and_how_it_works() {
    let (mut h, _) = field();
    assert_eq!(h.spoken(), [format!("New player. Name. {INSTRUCTIONS}")]);
    h.clear();
    h.press(Key::F1);
    assert_eq!(h.spoken(), [INSTRUCTIONS]);
}

#[test]
fn typed_characters_are_echoed_including_space_and_capitals() {
    let (mut h, _) = field();
    h.clear();
    type_text(&mut h, "Jo Ann");
    assert_eq!(h.spoken(), ["cap j", "o", "space", "cap a", "n", "n"]);
}

#[test]
fn left_reviews_back_to_front_and_right_forward_without_changing_the_text() {
    let (mut h, confirmed) = field();
    type_text(&mut h, "Cary");
    h.clear();
    for _ in 0..4 {
        h.press(Key::Left);
    }
    h.press(Key::Right);
    assert_eq!(h.spoken(), ["y", "r", "a", "cap c", "cap c"]);
    h.press(Key::Return);
    assert_eq!(*confirmed.borrow(), ["Cary"]);
}

#[test]
fn home_end_and_up_read_the_ends_and_the_whole_text() {
    let (mut h, _) = field();
    h.clear();
    h.press(Key::Up);
    type_text(&mut h, "Bo");
    h.press(Key::Home);
    h.press(Key::End);
    h.press(Key::Down);
    assert_eq!(
        h.spoken(),
        ["Empty.", "cap b", "o", "Start. cap b", "End. o", "Bo"]
    );
}

#[test]
fn typing_and_backspace_act_where_the_cursor_is() {
    let (mut h, confirmed) = field();
    type_text(&mut h, "Cay");
    h.press(Key::Left);
    type_text(&mut h, "r");
    h.press(Key::Home);
    h.press(Key::Right);
    h.press(Key::Right);
    h.clear();
    h.press(Key::Backspace);
    assert_eq!(h.spoken(), ["Deleted a. Cry"]);
    h.press(Key::Return);
    assert_eq!(*confirmed.borrow(), ["Cry"]);
}

#[test]
fn the_edges_are_quiet_control_characters_are_not_typed_and_a_full_field_says_so() {
    let (mut h, _) = field();
    h.clear();
    h.press(Key::Backspace);
    h.press(Key::Left);
    h.press(Key::Home);
    h.send(InputEvent::key_text(Key::Tab, '\t'));
    assert!(
        h.spoken().is_empty(),
        "nothing to delete, nowhere to go, nothing typed"
    );
    type_text(&mut h, &"x".repeat(24));
    h.clear();
    type_text(&mut h, "y");
    assert_eq!(h.spoken(), ["The field is full."]);
}

#[test]
fn a_controller_confirms_with_a_and_escape_cancels() {
    let (mut h, confirmed) = field();
    h.connect_pad();
    type_text(&mut h, "Al");
    h.send(InputEvent::button(ControllerButton::A));
    assert_eq!(*confirmed.borrow(), ["Al"]);
    assert_eq!(
        h.app.top_name(),
        "text_entry",
        "confirming leaves closing to the game"
    );
    h.press(Key::Escape);
    assert_eq!(h.app.top_name(), "root");
}

fn timed(seconds: f64) -> Headless<TestGame> {
    let mut h = Headless::new(TestData::default(), Probe::new("root"));
    h.app.ctx.push(
        TimedMessage::<TestGame>::new(
            "Loading",
            "Loading the course.",
            "Still loading.",
            seconds,
            |ctx: &mut Ctx<TestGame>| ctx.replace(Probe::new("course")),
        )
        .complete_text("Ready."),
    );
    h.frame(0.0);
    h
}

#[test]
fn a_timed_message_answers_keys_with_its_status_and_moves_on_once() {
    let mut h = timed(1.0);
    assert_eq!(h.spoken(), ["Loading the course."]);
    h.clear();
    h.press(Key::Return);
    h.press(Key::F1);
    h.press(Key::Z);
    assert_eq!(
        h.spoken(),
        ["Still loading.", "Still loading."],
        "a stray key does nothing"
    );
    assert_eq!(h.app.top_name(), "timed_message");
    h.clear();
    h.frame(0.6);
    assert_eq!(h.app.top_lines()[3], "Ready in 0.4 seconds.");
    h.frame(0.6);
    assert_eq!(h.app.top_name(), "course");
    assert_eq!(
        h.speech.borrow().calls(SpeechChannel::Main),
        [("Ready.".to_string(), false)]
    );
}

#[test]
fn a_zero_second_message_moves_on_at_the_first_frame() {
    let h = timed(0.0);
    assert_eq!(h.app.top_name(), "course");
}

fn push_field(screen: TextEntryScreen<TestGame>) -> Headless<TestGame> {
    let mut h = Headless::new(TestData::default(), Probe::new("root"));
    h.app.ctx.push(screen);
    h.frame(0.0);
    h
}

#[test]
fn an_unlabelled_field_speaks_its_heading_then_how_it_works() {
    let h = push_field(TextEntryScreen::unlabelled(
        "Name your route",
        |_ctx: &mut Ctx<TestGame>, _text: &str| {},
    ));
    assert_eq!(h.spoken(), [format!("Name your route. {INSTRUCTIONS}")]);
    assert_eq!(h.app.top_lines()[2], "|");

    let h = push_field(
        TextEntryScreen::unlabelled("Rename the route", |_ctx: &mut Ctx<TestGame>, _: &str| {})
            .with_text("Cedar"),
    );
    assert_eq!(
        h.spoken(),
        [format!("Rename the route. Cedar. {INSTRUCTIONS}")]
    );
}

#[test]
fn a_game_can_give_the_field_its_own_instructions() {
    let mut h = push_field(
        TextEntryScreen::new("New player", "Name", |_ctx: &mut Ctx<TestGame>, _: &str| {})
            .instructions("Type a name and press Enter"),
    );
    assert_eq!(
        h.spoken(),
        ["New player. Name. Type a name and press Enter."]
    );
    h.clear();
    h.press(Key::F1);
    assert_eq!(h.spoken(), ["Type a name and press Enter"]);
    assert_eq!(h.app.top_lines()[3], "Type a name and press Enter");
}

#[test]
fn empty_instructions_are_left_out_on_arrival_but_f1_still_explains() {
    let mut h = push_field(
        TextEntryScreen::unlabelled("Name your route", |_ctx: &mut Ctx<TestGame>, _: &str| {})
            .instructions(""),
    );
    assert_eq!(h.spoken(), ["Name your route."]);
    h.clear();
    h.press(Key::F1);
    assert_eq!(h.spoken(), [INSTRUCTIONS]);
}

#[test]
fn a_text_field_names_gestures_on_a_touch_screen() {
    let mut h = Headless::new(TestData::default(), Probe::new("root"));
    h.app.ctx.set_uses_touch(true);
    h.clear();
    h.app.ctx.push(TextEntryScreen::<TestGame>::new(
        "New player",
        "Name",
        |_ctx: &mut Ctx<TestGame>, _text: &str| {},
    ));
    h.frame(0.0);
    let spoken = h.spoken().join(" ");
    assert!(spoken.contains("Type, then double tap."), "{spoken}");
    for key in ["Enter", "Escape", "Home", "Left"] {
        assert!(!spoken.contains(key), "{key} in {spoken}");
    }
}
