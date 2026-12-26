//! Controller keys: one row per pad input that presses a keyboard key,
//! naming the key. Left and Right step its key through the letters,
//! numbers and the keys games read most; Enter, then a key on the keyboard,
//! picks any other. "Add a controller button" puts a free input on the
//! list: press it, with the right bumper held for the second layer.
//!
//! An input a game action is bound to, or one with a fixed job (A, B,
//! Start, Back, the D-pad, the right bumper), cannot press a key. The rows
//! include the defaults of the game open under Settings, so a player sees
//! what each input does there. See [`crate::pad_keys`].

use crate::bindings::{key_spoken_name, Action, PadChord};
use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{ControllerButton, InputEvent, Key};
use crate::menu::{menu_input, Label, Menu, MenuCore, MenuItem};
use crate::pad_keys::{key_reason, pad_input_reason, CHOOSABLE_KEYS};
use crate::sound::UiSound;
use crate::text::sentence_start;

/// What the screen is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    /// The new key for this input, from the keyboard.
    Key(PadChord),
    /// A pad input to add to the list.
    Button,
}

pub struct PadKeysScreen<G: Game> {
    menu: MenuCore<Self, G>,
    capturing: Option<Capture>,
}

impl<G: Game> Default for PadKeysScreen<G> {
    fn default() -> Self {
        Self::new()
    }
}

/// The input as a row names it: "Left stick up", "Right bumper plus X".
fn input_name(chord: PadChord) -> String {
    let spoken = chord.spoken();
    let spoken = spoken
        .strip_prefix("the ")
        .map(str::to_string)
        .unwrap_or(spoken);
    sentence_start(&spoken)
}

/// The line for a row a game action has: "X button is used for Duck."
fn used_for(chord: PadChord, action: &str) -> String {
    format!("{} is used for {}.", input_name(chord), action)
}

/// What the input does now: its key, the action bound to it, or nothing.
fn input_value<G: Game>(ctx: &Ctx<G>, chord: PadChord) -> String {
    if let Some(action) = ctx.bindings.pad_action_for(chord.button, chord.modified) {
        return action.label().to_string();
    }
    match ctx.pad_keys.key(chord, ctx.stack_pad_keys()) {
        Some(key) => key_spoken_name(key),
        None => "nothing".to_string(),
    }
}

impl<G: Game> PadKeysScreen<G> {
    pub fn new() -> Self {
        PadKeysScreen {
            menu: MenuCore::new("Controller keys").with_intro_help(
                "Up and Down pick a controller button, Left and Right choose the key it presses, \
                 Escape goes back.",
            ),
            capturing: None,
        }
    }

    fn prompt(&self, ctx: &Ctx<G>) -> String {
        match self.capturing {
            Some(Capture::Key(chord)) => format!(
                "Press the key for {}. Escape keeps {}.",
                chord.spoken(),
                input_value(ctx, chord)
            ),
            Some(Capture::Button) | None => {
                "Press a controller button. Hold the right bumper for the second layer. \
                 B stops."
                    .to_string()
            }
        }
    }

    fn begin(&mut self, ctx: &mut Ctx<G>, capture: Capture) {
        self.capturing = Some(capture);
        let prompt = self.prompt(ctx);
        ctx.say(prompt);
    }

    /// Enter on a row: wait for a key, unless a game action has the input.
    fn choose_key(&mut self, ctx: &mut Ctx<G>, chord: PadChord) {
        if let Some(action) = ctx.bindings.pad_action_for(chord.button, chord.modified) {
            ctx.play_ui(UiSound::Error);
            ctx.say(used_for(chord, action.label()));
            return;
        }
        self.begin(ctx, Capture::Key(chord));
    }

    /// Left or Right on a row: the next key in the list, "nothing" first.
    fn step_key(&mut self, ctx: &mut Ctx<G>, chord: PadChord, delta: i32) {
        if ctx
            .bindings
            .pad_action_for(chord.button, chord.modified)
            .is_some()
        {
            ctx.play_ui(UiSound::Error);
            return; // the row then says what the input is used for
        }
        let screen = ctx.stack_pad_keys();
        let now = ctx.pad_keys.key(chord, screen);
        let choices = CHOOSABLE_KEYS.len() as i32 + 1;
        let at = now
            .and_then(|key| CHOOSABLE_KEYS.iter().position(|k| *k == key))
            .map_or(0, |i| i as i32 + 1);
        let next = (at + delta).rem_euclid(choices);
        let key = (next > 0).then(|| CHOOSABLE_KEYS[next as usize - 1]);
        ctx.pad_keys.set(chord, key, screen);
        ctx.save_pad_keys();
    }

    fn capture_key(&mut self, ctx: &mut Ctx<G>, chord: PadChord, key: Key) {
        if matches!(
            key,
            Key::LCtrl | Key::RCtrl | Key::LShift | Key::RShift | Key::LAlt | Key::RAlt
        ) {
            return;
        }
        if let Some(reason) = key_reason(key) {
            ctx.play_ui(UiSound::Error);
            ctx.say(format!(
                "{}. Press another, or keep {} with Escape.",
                sentence_start(reason),
                input_value(ctx, chord)
            ));
            return;
        }
        self.capturing = None;
        let screen = ctx.stack_pad_keys();
        ctx.pad_keys.set(chord, Some(key), screen);
        ctx.save_pad_keys();
        ctx.play_ui(UiSound::Select);
        ctx.say(format!(
            "{} is now {}.",
            input_name(chord),
            key_spoken_name(key)
        ));
    }

    fn capture_button(&mut self, ctx: &mut Ctx<G>, button: ControllerButton) {
        if button == ControllerButton::RightShoulder {
            return; // the second-layer key, held with the button that is the choice
        }
        let chord = PadChord {
            button,
            modified: ctx.controller.modifier(),
        };
        if chord == PadChord::plain(ControllerButton::B)
            || chord == PadChord::plain(ControllerButton::Start)
        {
            return self.stop_adding(ctx);
        }
        let refusal = pad_input_reason(&chord).map(str::to_string).or_else(|| {
            ctx.bindings
                .pad_action_for(chord.button, chord.modified)
                .map(|action| format!("{} is used for {}", chord.spoken(), action.label()))
        });
        if let Some(refusal) = refusal {
            ctx.play_ui(UiSound::Error);
            ctx.say(format!(
                "{}. Press another, or B to stop.",
                sentence_start(&refusal)
            ));
            return;
        }
        self.capturing = None;
        let screen = ctx.stack_pad_keys();
        let listed = ctx.pad_keys.listed(screen).contains(&chord);
        if !listed {
            ctx.pad_keys.add(chord, screen);
            ctx.save_pad_keys();
        }
        self.refresh(ctx, true);
        if let Some(at) = ctx.pad_keys.listed(screen).iter().position(|c| *c == chord) {
            self.menu.index = at;
        }
        if listed {
            let row = self.current_text(ctx);
            ctx.say(row);
        } else {
            ctx.play_ui(UiSound::Select);
            ctx.say(format!(
                "{} added. Left and Right choose its key.",
                input_name(chord)
            ));
        }
    }

    fn stop_adding(&mut self, ctx: &mut Ctx<G>) {
        self.capturing = None;
        ctx.say("Nothing added.");
    }

    fn keep(&mut self, ctx: &mut Ctx<G>, chord: PadChord) {
        self.capturing = None;
        ctx.say(format!("Kept {}.", input_value(ctx, chord)));
    }

    fn reset_all(&mut self, ctx: &mut Ctx<G>) {
        ctx.pad_keys.reset();
        ctx.save_pad_keys();
        self.refresh(ctx, false);
        ctx.play_ui(UiSound::Select);
        ctx.say("Every controller key is back to its default.");
    }
}

impl<G: Game> Menu for PadKeysScreen<G> {
    type Game = G;

    fn name(&self) -> &'static str {
        "pad_keys"
    }

    fn menu(&self) -> &MenuCore<Self, G> {
        &self.menu
    }

    fn menu_mut(&mut self) -> &mut MenuCore<Self, G> {
        &mut self.menu
    }

    fn build_items(&mut self, ctx: &mut Ctx<G>) -> Vec<MenuItem<Self, G>> {
        let mut items: Vec<MenuItem<Self, G>> = ctx
            .pad_keys
            .listed(ctx.stack_pad_keys())
            .into_iter()
            .map(|chord| {
                MenuItem::new(
                    Label::dynamic(move |_s: &Self, ctx: &Ctx<G>| {
                        format!("{}: {}", input_name(chord), input_value(ctx, chord))
                    }),
                    move |s: &mut Self, ctx: &mut Ctx<G>| s.choose_key(ctx, chord),
                )
                .help(
                    "Left and Right choose the key this presses. Enter, then press a key on the \
                     keyboard.",
                )
                .adjustable(move |s: &mut Self, ctx: &mut Ctx<G>, delta| {
                    s.step_key(ctx, chord, delta)
                })
                .adjusted_text(Label::dynamic(move |_s: &Self, ctx: &Ctx<G>| {
                    match ctx.bindings.pad_action_for(chord.button, chord.modified) {
                        Some(action) => used_for(chord, action.label()),
                        None => input_value(ctx, chord),
                    }
                }))
            })
            .collect();
        items.push(
            MenuItem::new(
                "Add a controller button",
                |s: &mut Self, ctx: &mut Ctx<G>| s.begin(ctx, Capture::Button),
            )
            .help("Enter, then press a free controller button to give it a key."),
        );
        items.push(
            MenuItem::new(
                "Reset every controller key",
                |s: &mut Self, ctx: &mut Ctx<G>| s.reset_all(ctx),
            )
            .help("Puts every controller key back where it started.")
            .select_sound(None),
        );
        items
    }

    fn takes_text(&self) -> bool {
        self.capturing.is_some()
    }

    fn handle_input(&mut self, ctx: &mut Ctx<G>, event: &InputEvent) {
        let Some(capture) = self.capturing else {
            return menu_input(self, ctx, event);
        };
        if event.is_repeat() {
            return;
        }
        match (capture, event) {
            (
                Capture::Key(chord),
                InputEvent::KeyDown {
                    key: Key::Escape, ..
                },
            ) => self.keep(ctx, chord),
            (
                Capture::Key(chord),
                InputEvent::ControllerButtonDown {
                    button: ControllerButton::B | ControllerButton::Start,
                    ..
                },
            ) => self.keep(ctx, chord),
            (Capture::Key(chord), InputEvent::KeyDown { key, .. }) => {
                self.capture_key(ctx, chord, *key)
            }
            // Any other pad button: the key comes from the keyboard.
            (
                Capture::Key(_),
                InputEvent::ControllerButtonDown {
                    button: ControllerButton::RightShoulder,
                    ..
                },
            ) => {}
            (Capture::Key(chord), InputEvent::ControllerButtonDown { .. }) => {
                ctx.play_ui(UiSound::Error);
                ctx.say(format!(
                    "Press a key on the keyboard, or B to keep {}.",
                    input_value(ctx, chord)
                ));
            }
            (
                Capture::Button,
                InputEvent::KeyDown {
                    key: Key::Escape, ..
                },
            ) => self.stop_adding(ctx),
            (Capture::Button, InputEvent::ControllerButtonDown { button, .. }) => {
                self.capture_button(ctx, *button)
            }
            _ => {}
        }
    }

    /// While listening, F1 repeats what the screen is waiting for.
    fn help(&self, ctx: &Ctx<G>) -> String {
        match self.capturing {
            Some(_) => self.prompt(ctx),
            None => self
                .current_help(ctx)
                .unwrap_or_else(|| self.menu().intro_help.clone()),
        }
    }
}
