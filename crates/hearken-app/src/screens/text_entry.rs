//! Accessible text entry: characters are echoed as they are typed, and a
//! review cursor lets the player check what they typed without retyping
//! it.
//!
//! Left and Right step the cursor one character and speak the character
//! moved over, the way a screen reader reads caret movement in a text
//! field. Home and End jump to either end. Typing and Backspace act at the
//! cursor, so a player who arrows back to fix a letter edits in place. Up
//! and Down read the whole text, as they do in a one-line field under a
//! screen reader. Enter confirms; Escape cancels.
//!
//! Extracted from Freight Fate (commit c5d3ef8d), `states/text_entry.rs`.
//! Freight Fate read the whole text on F2; F2 stops speech everywhere here.

use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{InputEvent, Key};
use crate::shell::NativeTextField;
use crate::sound::UiSound;
use crate::state::State;
use crate::text::{end_sentence, spoken_char};

/// The longest text a field takes unless the game says otherwise.
pub const MAX_LEN: usize = 24;

/// How the field works, spoken on arrival and on F1.
pub const INSTRUCTIONS: &str = "Type, then press Enter. Left and Right review what you have \
     typed, Home and End jump to the start or end, and Up reads it all. Escape cancels.";
const NATIVE_INSTRUCTIONS: &str =
    "Use the text editing rotor to move the cursor. Return confirms. A two-finger scrub cancels.";

/// What the screen does with the text on Enter. The screen stays open
/// unless this closes it, so a game can refuse a text and say why.
pub type OnConfirm<G> = Box<dyn FnMut(&mut Ctx<G>, &str)>;

/// What the screen does with a ready line chosen on Enter: its index.
pub type OnReady<G> = Box<dyn FnMut(&mut Ctx<G>, usize)>;

/// Ready lines a field offers on Up and Down while it is empty: a chat
/// field's "Good game.", say. The field is an explicit state machine:
///
/// | State | Means | Leaves when |
/// |---|---|---|
/// | Empty | Nothing typed, no ready line | A character: Typing. Up or Down: Ready |
/// | Typing | Text in the field | Backspace to nothing: Empty |
/// | Ready | A ready line chosen | Up or Down: another. A character: Typing (when typing is allowed) |
///
/// Enter sends what the state holds; Escape closes from any state.
struct Ready<G: Game> {
    lines: Vec<String>,
    /// The line chosen, while the field is in Ready.
    at: Option<usize>,
    /// Whether characters may be typed; `Some(line)` says why not.
    no_typing: Option<String>,
    on_ready: OnReady<G>,
}

pub struct TextEntryScreen<G: Game> {
    private: bool,
    heading: String,
    label: String,
    /// The typed text, as characters, so the cursor counts characters.
    chars: Vec<char>,
    /// A gap from 0 to `chars.len()`, the way a text field's caret works.
    cursor: usize,
    max_len: usize,
    /// How the field works, spoken on arrival and on F1.
    instructions: String,
    on_confirm: OnConfirm<G>,
    ready: Option<Ready<G>>,
}

impl<G: Game> TextEntryScreen<G> {
    pub fn new(
        heading: &str,
        label: &str,
        on_confirm: impl FnMut(&mut Ctx<G>, &str) + 'static,
    ) -> Self {
        TextEntryScreen {
            private: false,
            heading: heading.to_string(),
            label: label.to_string(),
            chars: Vec::new(),
            cursor: 0,
            max_len: MAX_LEN,
            instructions: INSTRUCTIONS.to_string(),
            on_confirm: Box::new(on_confirm),
            ready: None,
        }
    }

    /// Offers `lines` on Up and Down while the field is empty; Enter on
    /// one calls `on_ready` with its index. With `no_typing` set, typed
    /// characters are refused with that line, and only the ready lines go.
    pub fn ready_lines(
        mut self,
        lines: Vec<String>,
        no_typing: Option<String>,
        on_ready: impl FnMut(&mut Ctx<G>, usize) + 'static,
    ) -> Self {
        if !lines.is_empty() || no_typing.is_some() {
            self.ready = Some(Ready {
                lines,
                at: None,
                no_typing,
                on_ready: Box::new(on_ready),
            });
        }
        self
    }

    /// The ready line chosen, if the field is in Ready.
    pub fn ready_line(&self) -> Option<&str> {
        let ready = self.ready.as_ref()?;
        ready.lines.get(ready.at?).map(String::as_str)
    }

    /// Up or Down in an empty field steps through the ready lines.
    fn step_ready(&mut self, ctx: &mut Ctx<G>, delta: i64) -> bool {
        if !self.chars.is_empty() {
            return false;
        }
        let Some(ready) = self.ready.as_mut() else {
            return false;
        };
        let n = ready.lines.len() as i64;
        if n == 0 {
            return false;
        }
        let next = match ready.at {
            None if delta > 0 => 0,
            None => n - 1,
            Some(at) => (at as i64 + delta).rem_euclid(n),
        };
        ready.at = Some(next as usize);
        ctx.play_ui(UiSound::Move);
        ctx.say(ready.lines[next as usize].clone());
        true
    }

    /// A field with no label of its own, for a heading that already says
    /// what to type ("Name your route."): arrival speaks the heading, any
    /// starting text, then the instructions. `new` with an empty label is
    /// the same.
    pub fn unlabelled(heading: &str, on_confirm: impl FnMut(&mut Ctx<G>, &str) + 'static) -> Self {
        TextEntryScreen::new(heading, "", on_confirm)
    }

    /// Speak `instructions` on arrival and on F1 in place of
    /// [`INSTRUCTIONS`], such as a shorter line for a player who has heard
    /// the full one, or one naming what the field accepts. Empty speaks
    /// none on arrival.
    pub fn instructions(mut self, instructions: impl Into<String>) -> Self {
        self.instructions = instructions.into();
        self
    }

    /// Take up to `max_len` characters.
    pub fn max_len(mut self, max_len: usize) -> Self {
        self.max_len = max_len;
        self
    }

    /// Keep typed contents and character echoes out of the session log.
    /// The text is still spoken and shown. This is not a password field.
    pub fn without_transcript(mut self) -> Self {
        self.private = true;
        self
    }

    fn echo(&self, ctx: &mut Ctx<G>, text: String) {
        if self.private {
            ctx.say_private(&text, true);
        } else {
            ctx.say(text);
        }
    }

    /// Start with `text` in the field, the cursor at its end.
    pub fn with_text(mut self, text: &str) -> Self {
        self.chars = text.chars().collect();
        self.cursor = self.chars.len();
        self
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    fn whole(&self) -> String {
        if self.chars.is_empty() {
            "Empty.".to_string()
        } else {
            self.text()
        }
    }

    fn instructions_for(&self, ctx: &Ctx<G>, instructions: &str) -> String {
        if cfg!(target_os = "ios") && crate::platform::touch_screen_reader() && self.is_editable() {
            if self.has_ready_lines() {
                format!("{NATIVE_INSTRUCTIONS} In an empty field, choose a ready line in the Actions rotor.")
            } else {
                NATIVE_INSTRUCTIONS.to_owned()
            }
        } else if ctx.uses_touch() {
            crate::touch::touch_wording(instructions)
        } else {
            instructions.to_owned()
        }
    }

    fn is_editable(&self) -> bool {
        self.ready
            .as_ref()
            .is_none_or(|ready| ready.no_typing.is_none())
    }

    fn has_ready_lines(&self) -> bool {
        self.ready
            .as_ref()
            .is_some_and(|ready| !ready.lines.is_empty())
    }

    fn field_full(ctx: &mut Ctx<G>) {
        ctx.play_ui(UiSound::Error);
        ctx.say("The field is full.");
    }

    fn insert(&mut self, ctx: &mut Ctx<G>, ch: char) {
        if let Some(ready) = self.ready.as_mut() {
            if let Some(why) = ready.no_typing.clone() {
                ctx.play_ui(UiSound::Error);
                ctx.say(why);
                return;
            }
            // Typing leaves the ready line behind.
            ready.at = None;
        }
        if self.chars.len() >= self.max_len {
            Self::field_full(ctx);
            return;
        }
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
        ctx.play_ui(UiSound::Tick);
        self.echo(ctx, spoken_char(ch));
    }

    fn backspace(&mut self, ctx: &mut Ctx<G>) {
        if self.cursor == 0 {
            ctx.play_ui(UiSound::Error);
            return;
        }
        let removed = self.chars.remove(self.cursor - 1);
        self.cursor -= 1;
        let rest = self.whole();
        self.echo(ctx, format!("Deleted {}. {rest}", spoken_char(removed)));
    }

    /// Step the cursor one character left or right and speak the character
    /// that sat between the old and new positions: the one moved over.
    fn move_cursor(&mut self, ctx: &mut Ctx<G>, delta: i64) {
        let next = self.cursor as i64 + delta;
        if next < 0 || next > self.chars.len() as i64 {
            ctx.play_ui(UiSound::Error);
            return;
        }
        let next = next as usize;
        let ch = self.chars[self.cursor.min(next)];
        self.cursor = next;
        self.echo(ctx, spoken_char(ch));
    }

    fn jump_cursor(&mut self, ctx: &mut Ctx<G>, target: usize, label: &str) {
        if self.cursor == target {
            ctx.play_ui(UiSound::Error);
            return;
        }
        self.cursor = target;
        // A jump that moves the cursor means the field is not empty.
        let edge = if target == 0 {
            self.chars[0]
        } else {
            self.chars[self.chars.len() - 1]
        };
        self.echo(ctx, format!("{label}. {}", spoken_char(edge)));
    }
}

/// Whether `ch` can be typed into a field: printable characters and the
/// space, not control characters or other whitespace.
pub fn is_printable(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    !(ch.is_control() || ch.is_whitespace())
}

impl<G: Game> State<G> for TextEntryScreen<G> {
    fn name(&self) -> &'static str {
        "text_entry"
    }

    fn takes_text(&self) -> bool {
        true
    }

    fn native_text_field(&self) -> Option<NativeTextField> {
        if !self.is_editable() {
            return None;
        }
        Some(NativeTextField {
            label: if self.label.is_empty() {
                &self.heading
            } else {
                &self.label
            }
            .clone(),
            text: self.text(),
            cursor: self.chars[..self.cursor]
                .iter()
                .map(|ch| ch.len_utf16())
                .sum(),
            ready_lines: self.has_ready_lines(),
        })
    }

    fn apply_native_text_edit(&mut self, ctx: &mut Ctx<G>, text: &str, cursor: usize) {
        if !self.is_editable() {
            return;
        }
        let mut offset = 0;
        let mut caret = 0;
        let mut chars = Vec::new();
        for ch in text.chars() {
            offset += ch.len_utf16();
            if is_printable(ch) {
                chars.push(ch);
                caret += usize::from(offset <= cursor);
            }
        }
        if chars.len() > self.max_len {
            Self::field_full(ctx);
            let suffix_len = chars[caret..]
                .iter()
                .rev()
                .zip(self.chars.iter().rev())
                .take_while(|(new, old)| new == old)
                .count();
            let Some(keep_before_suffix) = self.max_len.checked_sub(suffix_len) else {
                return;
            };
            chars.drain(keep_before_suffix..chars.len() - suffix_len);
            caret = caret.min(keep_before_suffix);
        }
        if !chars.is_empty() {
            if let Some(ready) = self.ready.as_mut() {
                ready.at = None;
            }
        }
        self.chars = chars;
        self.cursor = caret;
    }

    fn enter(&mut self, ctx: &mut Ctx<G>) {
        let field = match (self.label.is_empty(), self.chars.is_empty()) {
            (true, true) => String::new(),
            (true, false) => self.text(),
            (false, true) => self.label.clone(),
            (false, false) => format!("{}: {}", self.label, self.text()),
        };
        let instructions = self.instructions_for(ctx, &self.instructions);
        let parts = [self.heading.as_str(), field.as_str(), &instructions];
        let line = parts
            .iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| end_sentence(p))
            .collect::<Vec<_>>()
            .join(" ");
        self.echo(ctx, line);
    }

    fn handle_input(&mut self, ctx: &mut Ctx<G>, event: &InputEvent) {
        let Some(key) = event.pressed() else {
            return;
        };
        match key {
            Key::Escape => {
                ctx.play_ui(UiSound::Back);
                ctx.pop();
            }
            Key::Return | Key::KpEnter => {
                if self.chars.is_empty() {
                    if let Some(ready) = self.ready.as_mut() {
                        if let Some(at) = ready.at {
                            (ready.on_ready)(ctx, at);
                            return;
                        }
                    }
                }
                let text = self.text();
                (self.on_confirm)(ctx, &text);
            }
            Key::Backspace => self.backspace(ctx),
            Key::Left => self.move_cursor(ctx, -1),
            Key::Right => self.move_cursor(ctx, 1),
            Key::Home => self.jump_cursor(ctx, 0, "Start"),
            Key::End => {
                let end = self.chars.len();
                self.jump_cursor(ctx, end, "End");
            }
            Key::Up | Key::Down => {
                let delta = if key == Key::Up { -1 } else { 1 };
                if self.step_ready(ctx, delta) {
                    return;
                }
                let whole = self.whole();
                self.echo(ctx, whole);
            }
            _ => {
                if let Some((_, _, Some(ch))) = event.key_down() {
                    if is_printable(ch) {
                        self.insert(ctx, ch);
                    }
                }
            }
        }
    }

    fn lines(&self, ctx: &Ctx<G>) -> Vec<String> {
        let before: String = self.chars[..self.cursor].iter().collect();
        let after: String = self.chars[self.cursor..].iter().collect();
        let field = if self.label.is_empty() {
            format!("{before}|{after}")
        } else {
            format!("{}: {before}|{after}", self.label)
        };
        vec![
            self.heading.clone(),
            String::new(),
            field,
            self.instructions_for(ctx, &self.instructions),
        ]
    }

    fn help(&self, _ctx: &Ctx<G>) -> String {
        if self.instructions.trim().is_empty() {
            INSTRUCTIONS.to_string()
        } else {
            self.instructions.clone()
        }
    }

    fn help_pressed(&mut self, ctx: &mut Ctx<G>) {
        ctx.say(self.instructions_for(ctx, &self.help(ctx)));
    }
}
