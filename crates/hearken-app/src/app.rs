//! The screen stack and the frame loop that drives it.

use crate::bindings::PadChord;
use crate::controller::CONTROLLER_DISCONNECTED;
use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{InputEvent, Key, Mods};
use crate::pad_keys::{pad_input_reason, typed_char};
use crate::shell::Shell;
use crate::state::{Reveal, StackOp, State};
use crate::touch::{menu_key, system_key, Gesture, Haptic, TouchMode};

/// Rounds of stack changes applied at once. An `enter` may queue more, and a
/// screen that always does would otherwise hang the game.
const MAX_STACK_ROUNDS: usize = 16;

pub struct App<G: Game> {
    pub ctx: Ctx<G>,
    states: Vec<Box<dyn State<G>>>,
}

impl<G: Game> App<G> {
    /// Enter the first screen, then speak any notices behind its
    /// announcement.
    pub fn new(mut ctx: Ctx<G>, mut first: Box<dyn State<G>>) -> Self {
        ctx.screen = first.name();
        ctx.note_screen(format!("start on {}", first.name()));
        first.enter(&mut ctx);
        for notice in std::mem::take(&mut ctx.notices) {
            ctx.say_queued(notice);
        }
        let mut app = App {
            ctx,
            states: vec![first],
        };
        app.apply_pending();
        app
    }

    /// One frame: input to the top screen, the game's events, the top
    /// screen's update, speech and audio upkeep (the duck lifts once the
    /// event voice is done), and the stack changes asked for.
    pub fn step(&mut self, events: Vec<InputEvent>, dt: f64) {
        // The clock the held-key pulses run on; see `held_keys`.
        self.ctx.held.begin_frame(dt);
        // Drain asynchronous Game Center callbacks and flush pending writes.
        self.ctx.game_center.tick();
        // What the voices last said of themselves, before any screen asks
        // whether speech is playing.
        self.ctx.observe_voices();
        self.refresh_pad_keys();
        for event in events {
            if self.admit(&event) {
                let event = self.stand_in(event);
                self.dispatch(&event);
            }
            // A stick or trigger that crossed its threshold presses or
            // releases a button of its own.
            for event in self.ctx.controller.take_stick_events() {
                if self.admit(&event) {
                    let event = self.stand_in(event);
                    self.dispatch(&event);
                }
            }
        }
        // A held D-pad left or right repeats, for adjusting a setting.
        for event in self.ctx.controller.tick(dt) {
            let event = self.stand_in(event);
            self.dispatch(&event);
        }
        self.ctx.note_rumble();
        // A screen that pushed or popped from a key must not also get this
        // frame's update.
        self.apply_pending();

        for event in G::pump(&mut self.ctx, dt) {
            G::observe(&mut self.ctx, &event);
            if let Some(top) = self.states.last_mut() {
                top.on_event(&mut self.ctx, &event);
            }
        }
        // The take's clock runs on the frames its owner is on top for.
        self.ctx.audio.advance_take(dt);
        if let Some(top) = self.states.last_mut() {
            top.update(&mut self.ctx, dt);
        }
        self.ctx.update_commentary(dt);
        #[cfg(feature = "online")]
        {
            let top = self.states.last().map_or("none", |s| s.name());
            self.ctx.update_quiet(top);
            self.ctx.update_online();
            self.ctx.update_lobby(top);
            self.ctx.flush_chat();
        }
        #[cfg(feature = "update")]
        self.ctx
            .update_updates(self.states.last().is_some_and(|s| s.allows_update_prompt()));
        #[cfg(feature = "report")]
        self.ctx
            .update_reports(self.states.last().is_some_and(|s| s.allows_update_prompt()));
        self.ctx.speech.poll(dt);
        self.ctx.follow_voice_language();
        self.ctx.update_audio();
        self.ctx.update_soundtrack();
        self.ctx.update_duck();

        self.apply_pending();
        self.update_presence();
        self.ctx.frame += 1;
        self.ctx.clock += dt;
        self.ctx.sync_pacer_clock();
    }

    /// The controller keys the screens give, read again whenever the stack
    /// may have changed.
    fn refresh_pad_keys(&mut self) {
        self.ctx.screen_pad_keys = self.states.last().map_or(&[], |s| s.pad_keys());
        self.ctx.stack_pad_keys = self
            .states
            .iter()
            .rev()
            .map(|s| s.pad_keys())
            .find(|keys| !keys.is_empty())
            .unwrap_or(&[]);
    }

    /// A pad press or release as the screen should see it: the key the
    /// input presses (see [`crate::pad_keys`]) when no game action has the
    /// input, else the button itself. A screen taking a whole key or button
    /// (a text field, a binding capture) gets the button as it is.
    fn stand_in(&mut self, event: InputEvent) -> InputEvent {
        match event {
            InputEvent::ControllerButtonDown { button, repeat, .. } => {
                if let Some((_, key)) = self.ctx.pad_held.iter().find(|(b, _)| *b == button) {
                    // Only a repeat reaches here for a button already down.
                    return InputEvent::KeyDown {
                        key: *key,
                        mods: Mods::NONE,
                        text: typed_char(*key),
                        repeat,
                    };
                }
                if repeat || self.states.last().is_some_and(|s| s.takes_text()) {
                    return event;
                }
                let chord = PadChord {
                    button,
                    modified: self.ctx.controller.modifier(),
                };
                if pad_input_reason(&chord).is_some()
                    || self
                        .ctx
                        .bindings
                        .pad_action_for(chord.button, chord.modified)
                        .is_some()
                {
                    return event;
                }
                let Some(key) = self.ctx.pad_keys.key(chord, self.ctx.screen_pad_keys) else {
                    return event;
                };
                self.ctx.pad_held.push((button, key));
                self.ctx.held.press(key, Mods::NONE);
                InputEvent::KeyDown {
                    key,
                    mods: Mods::NONE,
                    text: typed_char(key),
                    repeat: false,
                }
            }
            InputEvent::ControllerButtonUp { button, .. } => {
                match self.ctx.pad_held.iter().position(|(b, _)| *b == button) {
                    Some(at) => {
                        let (_, key) = self.ctx.pad_held.remove(at);
                        self.ctx.held.release(key, Mods::NONE);
                        InputEvent::KeyUp {
                            key,
                            mods: Mods::NONE,
                        }
                    }
                    None => event,
                }
            }
            other => other,
        }
    }

    /// Let go of every key a pad input is holding down.
    fn release_pad_keys(&mut self) {
        for (_, key) in std::mem::take(&mut self.ctx.pad_held) {
            self.ctx.held.release(key, Mods::NONE);
        }
    }

    /// What Discord shows: the first screen from the top that reports a
    /// presence, else the game's fallback. Only asked while it is on.
    fn update_presence(&mut self) {
        if !self.ctx.discord.is_on() {
            return;
        }
        let presence = self
            .states
            .iter()
            .rev()
            .find_map(|s| s.presence(&self.ctx))
            .or_else(|| G::presence(&self.ctx));
        self.ctx.discord.update(presence);
    }

    /// The bookkeeping every event gets before any screen sees it. False
    /// when no screen should see it at all.
    fn admit(&mut self, event: &InputEvent) -> bool {
        match event {
            InputEvent::Quit => {
                self.ctx.running = false;
                return false;
            }
            // Coming back to the window re-checks which screen reader is
            // running and the keyboard's repeat timing, either of which the
            // player may have changed while away, and nothing held before
            // they left is held now. The screen still sees the event.
            InputEvent::WindowFocusGained => {
                self.ctx.speech.request_refresh();
                self.ctx.held.refresh_repeat_timing();
                self.ctx.held.clear_pulses();
            }
            InputEvent::WindowFocusLost => {
                self.ctx.pad_held.clear();
                self.ctx.held.clear();
                self.ctx.controller.release_all();
                self.end_hold();
            }
            InputEvent::KeyDown { key, mods, .. } => {
                self.ctx.held.press(*key, *mods);
                self.ctx.controller.note_keyboard();
                self.ctx.touch.active = false;
            }
            InputEvent::Gesture { gesture, repeat } => {
                self.ctx.touch.active = true;
                if !repeat {
                    self.ctx.haptic(if gesture.is_hold() {
                        Haptic::Hold
                    } else {
                        Haptic::Step
                    });
                }
            }
            // Nothing held before the game left the screen is held now.
            InputEvent::AppPaused => {
                self.ctx.pad_held.clear();
                self.ctx.held.clear();
                self.ctx.controller.release_all();
                self.end_hold();
            }
            InputEvent::AppResumed => {
                self.ctx.speech.request_refresh();
                self.ctx.held.clear_pulses();
            }
            InputEvent::KeyUp { key, mods } => self.ctx.held.release(*key, *mods),
            // Only the bound pad's presses and releases, and its removal,
            // reach a screen.
            e if e.is_controller_event() => {
                if !self.ctx.controller.process_event(e) {
                    return false;
                }
                if matches!(e, InputEvent::ControllerButtonDown { .. }) {
                    self.ctx.touch.active = false;
                }
                if self.ctx.controller.take_disconnect() {
                    self.release_pad_keys();
                    self.ctx.say(CONTROLLER_DISCONNECTED);
                }
            }
            _ => {}
        }
        true
    }

    /// Ends the swipe and hold in progress, telling the top screen.
    fn end_hold(&mut self) {
        if let Some(gesture) = self.ctx.touch.held.take() {
            if let Some(top) = self.states.last_mut() {
                top.handle_input(&mut self.ctx, &InputEvent::GestureEnd { gesture });
            }
        }
    }

    /// A gesture, by what the top screen wants from the touch screen.
    ///
    /// A two-finger tap stops speech everywhere. On a menu
    /// ([`TouchMode::Menu`]) a gesture presses the key the menu reads for
    /// it, and one with no key reaches the screen as itself. In play
    /// ([`TouchMode::Play`]) a gesture the game bound to an action reaches
    /// the screen as itself, a swipe and hold with no action of its own
    /// arriving as its flick, again and again; the two-finger flicks down
    /// and up press Escape and F1 unless the game bound them; and anything
    /// else reaches the screen as itself too, for a screen that reads
    /// gestures without actions.
    fn dispatch_gesture(&mut self, gesture: Gesture, repeat: bool) {
        if gesture == Gesture::TWO_FINGER_TAP {
            self.ctx.stop_speech();
            return;
        }
        let mode = self
            .states
            .last()
            .map_or(TouchMode::Menu, |top| top.touch_mode());
        // A hold that began in play or gesture capture does not turn into
        // menu navigation if the screen returns to menu mode before lift.
        if mode == TouchMode::Menu && repeat && self.ctx.touch.held == Some(gesture) {
            return;
        }
        let bound = self.ctx.bindings.gesture_action_for(gesture).is_some();
        let key = match mode {
            TouchMode::Menu => menu_key(gesture),
            TouchMode::Play if bound => None,
            TouchMode::Play | TouchMode::Capture => system_key(gesture),
        };
        if let Some(key) = key {
            // A hold repeats a move, never a choice, a way back or help:
            // the screen under the one it closed would take the repeat.
            if repeat && matches!(key, Key::Escape | Key::F1 | Key::Return) {
                return;
            }
            self.ctx.touch.pressing_for_gesture = true;
            self.dispatch(&InputEvent::KeyDown {
                key,
                mods: Mods::NONE,
                text: None,
                repeat,
            });
            self.ctx.touch.pressing_for_gesture = false;
            return;
        }
        // A hold the game gave no action of its own is its flick's action
        // for as long as it lasts.
        let exact = |g: Gesture| {
            <G::Action as crate::bindings::Action>::all()
                .iter()
                .any(|action| self.ctx.bindings.gestures(*action).contains(&g))
        };
        // The hold itself is what is held, so `action_held` is true and the
        // lift reaches the screen even when the hold arrives as its flick.
        if gesture.is_hold() && !repeat {
            self.ctx.touch.held = Some(gesture);
        }
        let gesture = match gesture.as_flick() {
            Some(flick) if mode == TouchMode::Play && bound && !exact(gesture) => flick,
            _ => gesture,
        };
        if let Some(top) = self.states.last_mut() {
            top.handle_input(&mut self.ctx, &InputEvent::Gesture { gesture, repeat });
        }
    }

    /// The keys that work on every screen, else the top screen.
    fn dispatch(&mut self, event: &InputEvent) {
        match event {
            InputEvent::Gesture { gesture, repeat } => {
                return self.dispatch_gesture(*gesture, *repeat);
            }
            // Only a hold the screen was told about ends.
            InputEvent::GestureEnd { gesture } => {
                if self.ctx.touch.held == Some(*gesture) {
                    self.end_hold();
                }
                return;
            }
            InputEvent::AppPaused => {
                if let Some(top) = self.states.last_mut() {
                    top.app_paused(&mut self.ctx);
                }
                return;
            }
            InputEvent::AppResumed => {
                if let Some(top) = self.states.last_mut() {
                    top.app_resumed(&mut self.ctx);
                }
                return;
            }
            _ => {}
        }
        match event.pressed() {
            // Modifier state is already recorded by admit(). A modifier alone
            // is not a command: forwarding it makes games announce an invalid
            // control while the player is assembling a shortcut.
            Some(Key::LCtrl | Key::RCtrl | Key::LShift | Key::RShift | Key::LAlt | Key::RAlt) => {
                return
            }
            // F2 silences speech everywhere, so no screen can hold it.
            Some(Key::F2) => {
                self.ctx.stop_speech();
                return;
            }
            // Ctrl+Shift+V switches between the chosen built-in voice and
            // automatic selection from any screen, including when the
            // player cannot hear Settings.
            Some(Key::V) if matches!(event, InputEvent::KeyDown { mods, .. } if mods.ctrl && mods.shift && !mods.alt) =>
            {
                self.ctx.toggle_builtin_voice();
                return;
            }
            // F1, or a controller's Back button, reads the top screen's
            // help.
            Some(Key::F1) => {
                if let Some(top) = self.states.last_mut() {
                    top.help_pressed(&mut self.ctx);
                }
                return;
            }
            _ => {}
        }
        // The chat keys act on the room in focus from any screen that is
        // not taking typed text; with no room they are the game's.
        #[cfg(feature = "online")]
        if let Some(chat) = self.ctx.chat_config() {
            let typing = self.states.last().is_some_and(|s| s.takes_text());
            if !typing && self.ctx.chat_key(&chat, event) {
                return;
            }
        }
        // The notice key opens the newest notice from any screen not
        // taking typed text; with none it is the game's.
        #[cfg(feature = "online")]
        if let Some(lobby) = G::lobby().filter(|_| G::lobby_open(&self.ctx)) {
            let typing = self.states.last().is_some_and(|s| s.takes_text());
            if !typing && self.ctx.notice_key(lobby.key, event) {
                return;
            }
        }
        if let Some(top) = self.states.last_mut() {
            top.handle_input(&mut self.ctx, event);
        }
    }

    /// Run until something quits, then let the game finish, save the
    /// settings and shut speech down.
    pub fn run(&mut self, shell: &mut dyn Shell) {
        self.run_with(shell, |_, _, _| {});
    }

    /// `run`, with `before` called each frame ahead of the step with the
    /// window's events, which it may add to, and the frame's length.
    pub fn run_with(
        &mut self,
        shell: &mut dyn Shell,
        mut before: impl FnMut(&mut Self, &mut Vec<InputEvent>, f64),
    ) {
        self.run_paced(shell, |app, events, dt| {
            before(app, events, dt);
            dt
        });
    }

    /// `run_with`, where `before` also returns how many seconds this
    /// frame's step moves the game on. 0 holds game time still: the window
    /// keeps answering, events still land and the screen still redraws,
    /// but no timer, pulse or countdown moves. The agent server's lockstep
    /// uses it.
    pub fn run_paced(
        &mut self,
        shell: &mut dyn Shell,
        mut before: impl FnMut(&mut Self, &mut Vec<InputEvent>, f64) -> f64,
    ) {
        self.sync_text_input(shell);
        while self.ctx.running {
            let mut events = shell.poll();
            if let (Some((text, cursor)), Some(top)) =
                (shell.take_native_text_edit(), self.states.last_mut())
            {
                top.apply_native_text_edit(&mut self.ctx, &text, cursor);
            }
            let dt = shell.frame();
            let dt = before(self, &mut events, dt);
            self.step(events, dt);
            self.sync_text_input(shell);
            shell.render_scene(&self.visual_scene());
        }
        shell.set_native_text_field(None);
        shell.set_text_input(false);
        G::on_exit(&mut self.ctx);
        // Away at once, rather than after the pulse's two minutes.
        #[cfg(feature = "online")]
        self.ctx.rooms.say_away();
        // A clean exit, so the next start does not offer to report a crash.
        #[cfg(feature = "report")]
        self.ctx.reports.end_session();
        self.ctx.controller.shutdown();
        // Saved before the audio shutdown, which can wait up to
        // `SHUTDOWN_WAIT` for a hung driver: a force-close during that wait
        // must not cost the player their settings.
        self.ctx.save_settings();
        self.ctx.flush_soundtrack();
        // Bounded: waits only for a worker connected to Discord, at most
        // two seconds.
        self.ctx.discord.shutdown();
        self.ctx.audio.shutdown();
        // The line in flight (a goodbye, an update notice) gets to finish,
        // and the window keeps answering the OS while it does: events are
        // pumped and dropped, so macOS never reads it as not responding.
        self.ctx.speech.shutdown_pumping(&mut || {
            let _ = shell.poll();
        });
    }

    fn sync_text_input(&self, shell: &mut dyn Shell) {
        let top = self.states.last();
        let field = if shell.wants_native_text_field() {
            top.and_then(|s| s.native_text_field())
        } else {
            None
        };
        let native = shell.set_native_text_field(field);
        shell.set_text_input(!native && top.is_some_and(|s| s.takes_text()));
    }

    /// Capture only the active screen: covered screens cannot leak information.
    pub fn visual_scene(&self) -> crate::visuals::Scene {
        let mut scene = self
            .states
            .last()
            .map(|s| s.visuals(&self.ctx))
            .unwrap_or_default();
        scene.caption = self.ctx.transcript.last().cloned().unwrap_or_default();
        scene.captions = self.ctx.transcript.clone();
        scene.enabled = self.ctx.settings.display.enabled;
        scene.high_contrast = self.ctx.settings.display.high_contrast;
        scene.text_percent = self.ctx.settings.display.text_percent.clamp(100, 200);
        scene
    }

    pub fn top_name(&self) -> &'static str {
        self.states.last().map(|s| s.name()).unwrap_or("none")
    }

    /// The top screen's phase ([`State::phase`]), when it reports one.
    pub fn top_phase(&self) -> Option<&'static str> {
        self.states.last().and_then(|s| s.phase())
    }

    /// Every screen on the stack by name, bottom first.
    pub fn stack_names(&self) -> Vec<&'static str> {
        self.states.iter().map(|s| s.name()).collect()
    }

    pub fn depth(&self) -> usize {
        self.states.len()
    }

    /// Holds, resumes or drops the take for the stack as it stands (see
    /// [`Ctx::begin_take`]).
    fn sync_take(&mut self) {
        if self.ctx.take_owner.is_some() {
            let names: Vec<&'static str> = self.states.iter().map(|s| s.name()).collect();
            self.ctx.sync_take(&names);
        }
    }

    /// Keeps `ctx.top_screen()` in step with the stack, after a change.
    fn note_top(&mut self) {
        self.ctx.screen = self.top_name();
    }

    pub fn top_lines(&self) -> Vec<String> {
        self.states
            .last()
            .map(|s| s.lines(&self.ctx))
            .unwrap_or_default()
    }

    fn pop_one(&mut self) {
        if let Some(mut gone) = self.states.pop() {
            gone.exit(&mut self.ctx);
            self.note_top();
        }
    }

    /// Enters `next` as the new top screen, noting it first so anything
    /// `enter` logs or sets a phase on is filed under its own name.
    fn enter_top(&mut self, mut next: Box<dyn State<G>>) {
        self.ctx.screen = next.name();
        // A take is held before the new screen arrives, so what it does on
        // arrival (a pause menu pausing every sound) is not in the take.
        if self.ctx.take_owner.is_some() {
            let mut names: Vec<&'static str> = self.states.iter().map(|s| s.name()).collect();
            names.push(next.name());
            self.ctx.sync_take(&names);
        }
        next.enter(&mut self.ctx);
        self.states.push(next);
    }

    fn apply_pending(&mut self) {
        // A new screen never inherits the last one's held keys, or the
        // swipe it was holding.
        if self.ctx.has_pending() {
            self.ctx.held.clear_pulses();
            self.end_hold();
        }
        for _ in 0..MAX_STACK_ROUNDS {
            if !self.ctx.has_pending() {
                break;
            }
            // What the screen revealed by the last change this round hears,
            // when that change was a pop. Resuming it is deferred until the
            // round has drained: a `Push`, `Replace` or `Reset` later in the
            // same round covers or removes it, so it must never speak an
            // announcement for a screen the player never actually lands on.
            let mut reveal: Option<Reveal> = None;
            for op in self.ctx.take_pending() {
                match op {
                    StackOp::Push(next) => {
                        let over = self.top_name();
                        self.ctx
                            .note_screen(format!("push {} over {over}", next.name()));
                        if let Some(top) = self.states.last_mut() {
                            top.cover(&mut self.ctx);
                        }
                        self.enter_top(next);
                        reveal = None;
                    }
                    StackOp::PushQuiet(next) => {
                        let over = self.top_name();
                        self.ctx
                            .note_screen(format!("push {} quietly over {over}", next.name()));
                        if let Some(top) = self.states.last_mut() {
                            top.cover(&mut self.ctx);
                        }
                        self.ctx.hush = true;
                        self.enter_top(next);
                        self.ctx.hush = false;
                        reveal = None;
                    }
                    StackOp::Pop => {
                        self.ctx.note_screen(format!("pop {}", self.top_name()));
                        self.pop_one();
                        // An empty stack is only judged once the whole queue
                        // has drained: popping the root and pushing its
                        // replacement in one handler is allowed.
                        reveal = Some(Reveal::Announce);
                    }
                    StackOp::PopReveal(how) => {
                        self.ctx.note_screen(format!("pop {}", self.top_name()));
                        self.pop_one();
                        reveal = Some(how);
                    }
                    StackOp::PopTo(name, how) => {
                        let Some(at) = self.states.iter().rposition(|s| s.name() == name) else {
                            log::warn!("pop_to({name:?}): no such screen on the stack");
                            continue;
                        };
                        let popped = self.states.len() - 1 - at;
                        self.ctx
                            .note_screen(format!("pop to {name}, {popped} closed"));
                        for _ in 0..popped {
                            self.pop_one();
                        }
                        // Already on that screen: nothing to reveal, but a
                        // result line is still the player's answer.
                        if popped > 0 || matches!(how, Reveal::With(_)) {
                            reveal = Some(how);
                        }
                    }
                    StackOp::Replace(next) => {
                        self.ctx.note_screen(format!(
                            "replace {} with {}",
                            self.top_name(),
                            next.name()
                        ));
                        if let Some(mut gone) = self.states.pop() {
                            gone.exit(&mut self.ctx);
                        }
                        self.enter_top(next);
                        reveal = None;
                    }
                    StackOp::Reset(next) => {
                        self.ctx.note_screen(format!("reset to {}", next.name()));
                        while let Some(mut gone) = self.states.pop() {
                            gone.exit(&mut self.ctx);
                        }
                        self.enter_top(next);
                        reveal = None;
                    }
                }
                // Held as soon as another screen is on top, so what that
                // screen does on arrival (a pause menu pausing the sound)
                // is not in the take; recording again before the owner
                // resumes.
                self.sync_take();
            }
            if let (Some(how), Some(top)) = (reveal, self.states.last_mut()) {
                let name = top.name();
                match how {
                    Reveal::Announce => {
                        self.ctx.note_screen(format!("{name} resumes"));
                        top.resume(&mut self.ctx)
                    }
                    Reveal::Quiet => {
                        self.ctx.note_screen(format!("{name} resumes quietly"));
                        top.resume_quiet(&mut self.ctx)
                    }
                    Reveal::With(result) if result.trim().is_empty() => {
                        self.ctx.note_screen(format!("{name} resumes"));
                        top.resume(&mut self.ctx)
                    }
                    Reveal::With(result) => {
                        self.ctx
                            .note_screen(format!("{name} resumes with \"{result}\""));
                        top.resume_with(&mut self.ctx, &result)
                    }
                }
            }
        }
        if self.ctx.has_pending() {
            log::error!("screen changes kept queueing themselves; dropping the rest");
            self.ctx.clear_pending();
        }
        self.sync_take();
        if self.states.is_empty() {
            self.note_top();
            self.ctx.running = false;
        }
    }
}
