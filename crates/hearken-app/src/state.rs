//! Screens, and the changes to the screen stack they ask for.

use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{InputEvent, Key};
use crate::touch::TouchMode;

/// One screen. Only `name` and `help` are required.
pub trait State<G: Game> {
    /// A stable identifier for logs and tests.
    fn name(&self) -> &'static str;
    /// Whether an automatic offer (an update, or reporting a crash) may
    /// cover this screen. Opt in only on a safe home/title menu, never
    /// during play or another modal.
    fn allows_update_prompt(&self) -> bool {
        false
    }
    /// Pushed onto the stack.
    fn enter(&mut self, _ctx: &mut Ctx<G>) {}
    /// Popped or replaced.
    fn exit(&mut self, _ctx: &mut Ctx<G>) {}
    /// Another screen was pushed over this one. It gets no `update` until
    /// it is revealed again, so anything it keeps going stops here.
    fn cover(&mut self, _ctx: &mut Ctx<G>) {}
    /// Revealed again when the screen above it closes. Announces afresh by
    /// default.
    fn resume(&mut self, ctx: &mut Ctx<G>) {
        self.enter(ctx)
    }
    /// Revealed again by a quiet pop (`Ctx::pop_quiet`, `Ctx::pop_to_quiet`):
    /// the player is back here and must hear nothing more. Does nothing by
    /// default; a screen whose rows may have changed underneath it rebuilds
    /// them here without speaking, as menus do.
    fn resume_quiet(&mut self, _ctx: &mut Ctx<G>) {}
    /// Revealed again by a pop that carries a result line (`Ctx::pop_with`,
    /// `Ctx::pop_to_with`), such as "Via Ames added.": the result is spoken
    /// first, then where the player is. By default the result interrupts
    /// and `resume` follows it queued, so its announcement cannot cut the
    /// result off. Menus speak the result, then only the current row.
    fn resume_with(&mut self, ctx: &mut Ctx<G>, result: &str) {
        ctx.say(crate::text::end_sentence(result));
        ctx.queued_speech(|ctx| self.resume(ctx));
    }
    fn handle_input(&mut self, _ctx: &mut Ctx<G>, _event: &InputEvent) {}

    /// What gestures do on this screen. [`TouchMode::Menu`] (the default)
    /// suits anything read with the menu keys: gestures press those keys,
    /// so the screen needs no touch code. A screen in play returns
    /// [`TouchMode::Play`] and reads its actions' gestures through
    /// `Ctx::action_for`, `Ctx::action_held` and `Ctx::action_released`.
    fn touch_mode(&self) -> TouchMode {
        TouchMode::Menu
    }
    /// A phone or tablet sent the game to the background, or a call took
    /// its sound. By default a screen in play gets an Escape press, which
    /// by convention opens its pause menu; menus do nothing.
    fn app_paused(&mut self, ctx: &mut Ctx<G>) {
        if self.touch_mode() == TouchMode::Play {
            self.handle_input(ctx, &InputEvent::key(Key::Escape));
        }
    }
    /// The game is in front again. Nothing by default; menus read
    /// themselves out again, since what they said on the way out was lost.
    fn app_resumed(&mut self, _ctx: &mut Ctx<G>) {}

    /// The keyboard keys this screen puts on free controller inputs, for
    /// the keys it reads that no game action covers: `(PadChord::plain(
    /// ControllerButton::RightTrigger), Key::J)`. A player's own choice in
    /// Settings, Controller keys, outranks these, and an input a game action
    /// is bound to never presses a key. See [`crate::pad_keys`].
    fn pad_keys(&self) -> &'static [crate::pad_keys::PadKey] {
        &[]
    }
    /// Whether the screen takes typed text or any key as a whole (a text
    /// field, a key-binding capture), so engine-wide letter keys such as
    /// the chat keys stay out of its way.
    fn takes_text(&self) -> bool {
        false
    }
    fn native_text_field(&self) -> Option<crate::shell::NativeTextField> {
        None
    }
    fn apply_native_text_edit(&mut self, _ctx: &mut Ctx<G>, _text: &str, _cursor: usize) {}
    /// An event from the game's rules, after `Game::observe`.
    fn on_event(&mut self, _ctx: &mut Ctx<G>, _event: &G::Event) {}
    /// Once per frame, top screen only.
    fn update(&mut self, _ctx: &mut Ctx<G>, _dt: f64) {}
    /// The screen as text, used by the display and headless tests.
    fn lines(&self, _ctx: &Ctx<G>) -> Vec<String> {
        Vec::new()
    }
    /// A read-only snapshot for drawing. Override to add a game scene.
    fn visuals(&self, ctx: &Ctx<G>) -> crate::visuals::Scene {
        crate::visuals::Scene::from_lines(self.lines(ctx))
    }
    /// Spoken on F1.
    fn help(&self, ctx: &Ctx<G>) -> String;
    /// The screen's current phase, by name, for the agent server's `screen`
    /// tool, `Headless::phase` and recordings: `Some(self.phases.name())`
    /// for a screen that keeps a [`crate::Phases`]. `None` (the default)
    /// for a screen with no phases, such as every menu. Never spoken.
    fn phase(&self) -> Option<&'static str> {
        None
    }
    /// What Discord shows the player doing on this screen, or `None` to
    /// leave it to the screen underneath (then `Game::presence`). Asked
    /// each frame while Discord status is on, from the top screen down, so
    /// a help or Settings screen over play can say nothing and the status
    /// stays on the game. Plain, public game content only.
    fn presence(&self, _ctx: &Ctx<G>) -> Option<crate::discord::Presence> {
        None
    }
    /// F1 (or a controller's Back) was pressed: speaks [`State::help`] by
    /// default. A screen whose help depends on what it is doing, or that
    /// must remember the press (a second press reading more), takes it here.
    fn help_pressed(&mut self, ctx: &mut Ctx<G>) {
        let help = self.help(ctx);
        if ctx.uses_touch() {
            ctx.say(crate::touch::touch_wording(&help));
        } else {
            ctx.say(help);
        }
    }
}

/// A change to the stack, queued on the context and applied once the
/// current handler has returned, so a screen never changes the stack it is
/// running on.
pub enum StackOp<G: Game> {
    Push(Box<dyn State<G>>),
    /// Push a screen the player passes through on the way to another
    /// pushed after it: it enters saying nothing.
    PushQuiet(Box<dyn State<G>>),
    /// Close the top screen; the one revealed announces itself (`resume`).
    Pop,
    /// Close the top screen; the one revealed hears `Reveal`.
    PopReveal(Reveal),
    /// Close screens until the top one's `State::name` is the name given;
    /// the one revealed hears `Reveal`. Nothing is closed when no screen on
    /// the stack has that name.
    PopTo(String, Reveal),
    Replace(Box<dyn State<G>>),
    Reset(Box<dyn State<G>>),
}

/// What the screen revealed by a pop hears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reveal {
    /// Its full announcement, through `State::resume`.
    Announce,
    /// Nothing, through `State::resume_quiet`.
    Quiet,
    /// This result line, then its context, through `State::resume_with`.
    /// A blank result is `Announce`.
    With(String),
}
