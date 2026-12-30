//! A headless app for tests: captured speech, a throwaway data folder, no
//! window. The capture answers like a player with a real voice: a screen
//! reader that can change rate, and a separate event voice.

use std::cell::RefCell;
use std::rc::Rc;

use hearken_audio::{Audio, MemoryClips, Recorder, RecordingBackend};
use hearken_speech::{CaptureSpeech, SharedCapture, SpokenEntry};

use crate::app::App;
use crate::controller::fakes::{FakePad, MotorCall};
use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{InputEvent, Key};
use crate::paths::Paths;
use crate::settings::Settings;
use crate::speech_delivery::SayEvent;
use crate::state::State;
use crate::touch::{Gesture, Recognizer};

/// The engine's default global silence key.
pub const DEFAULT_SILENCE_KEY: Key = Key::F2;

pub struct Headless<G: Game> {
    pub app: App<G>,
    pub speech: Rc<RefCell<CaptureSpeech>>,
    /// Records every call the pool makes to its backend, for assertions.
    pub sounds: Recorder,
    /// `Ctx::changed` at the last `clear`, so `changes` reports only what
    /// came after it.
    changes_seen: u64,
    /// The recognizer `stroke` feeds, and its clock.
    pub touch: Recognizer,
    touch_clock: f64,
    _dir: tempfile::TempDir,
}

impl<G: Game> Headless<G> {
    pub fn new(game: G::Data, first: impl State<G> + 'static) -> Self {
        let dir = tempfile::tempdir().expect("a temporary data folder");
        let speech = Rc::new(RefCell::new(CaptureSpeech::full_voice()));
        let settings = Settings {
            language: G::default_language().to_string(),
            ..Settings::default()
        };
        let mut ctx = Ctx::new(
            Box::new(SharedCapture(speech.clone())),
            settings,
            Paths::at(dir.path()),
            game,
        );
        // Game tests read and write plain files, whatever the build.
        ctx.vault = crate::Vault::with_key(dir.path(), None);
        let (backend, sounds) = RecordingBackend::new();
        ctx.install_audio(Audio::new(
            Box::new(backend),
            crate::sound::clip_source::<G>(MemoryClips::default()),
        ));
        ctx.apply_language();
        Headless {
            app: App::new(ctx, Box::new(first)),
            speech,
            sounds,
            changes_seen: 0,
            touch: Recognizer::new(),
            touch_clock: 0.0,
            _dir: dir,
        }
    }

    /// The top screen's phase, by name, when it reports one
    /// ([`State::phase`]).
    pub fn phase(&self) -> Option<&'static str> {
        self.app.top_phase()
    }

    /// Every state change since the last `clear`, as the logs write them:
    /// `[screen] push pause over play`, `[phase] play: ready -> ending`.
    pub fn changes(&self) -> Vec<String> {
        let ctx = &self.app.ctx;
        let new = (ctx.changed - self.changes_seen).min(ctx.changes.len() as u64) as usize;
        ctx.changes[ctx.changes.len() - new..].to_vec()
    }

    /// Phase changes since the last `clear`, as `"play: ready -> ending"`.
    pub fn transitions(&self) -> Vec<String> {
        self.changes_of("[phase] ")
    }

    /// Screen-stack changes since the last `clear`, as
    /// `"push pause over play"`.
    pub fn screens(&self) -> Vec<String> {
        self.changes_of("[screen] ")
    }

    /// Rumble changes since the last `clear`: each effect asked for and
    /// each state change, as `"thump"`, `"still -> running"`.
    pub fn rumbles(&self) -> Vec<String> {
        self.changes_of("[rumble] ")
    }

    fn changes_of(&self, prefix: &str) -> Vec<String> {
        self.changes()
            .iter()
            .filter_map(|line| line.strip_prefix(prefix).map(str::to_string))
            .collect()
    }

    /// Sound keys played (via `Audio::play`/`play_at`/`start_loop`) since the
    /// last `clear`.
    pub fn played(&self) -> Vec<String> {
        self.sounds.played()
    }

    /// Bind a fake controller as instance 0, the id `InputEvent::button`
    /// sends. Returns the pad's motor calls, to read what it felt.
    pub fn connect_pad(&mut self) -> Rc<RefCell<Vec<MotorCall>>> {
        let pad = FakePad::new(0);
        let motors = Rc::clone(&pad.motors);
        let controller = &mut self.app.ctx.controller;
        controller.bind_device(Box::new(pad), "test pad");
        controller.set_id_pending(false);
        motors
    }

    /// One key press, then the rest of that frame.
    pub fn press(&mut self, key: Key) {
        self.send(InputEvent::key(key));
    }

    /// One gesture, then the rest of that frame: a tap or a flick, or a
    /// swipe and hold beginning (end it with [`Headless::lift`]). The
    /// player is on the touch screen from here on, as on a phone.
    pub fn gesture(&mut self, gesture: Gesture) {
        self.send(InputEvent::gesture(gesture));
    }

    /// The fingers of a swipe and hold lift.
    pub fn lift(&mut self, gesture: Gesture) {
        self.send(InputEvent::GestureEnd { gesture });
    }

    /// Fingers on the screen, read by the engine's own recognizer, for a
    /// test of real strokes rather than named gestures: `fingers` land
    /// together, travel `(dx, dy)` points over `seconds` and, when `lift`
    /// is set, come up. Time then runs on with [`Headless::frame`], which
    /// is when a tap that no tap followed, or a hold, is reported.
    pub fn stroke(&mut self, fingers: u8, (dx, dy): (f32, f32), seconds: f64, lift: bool) {
        let mut out = Vec::new();
        let start = |id: u8| (120.0 + 50.0 * f32::from(id), 400.0);
        for id in 0..fingers {
            let (x, y) = start(id);
            self.touch
                .finger_down(i64::from(id), x, y, self.touch_clock, &mut out);
        }
        self.touch_clock += seconds;
        for id in 0..fingers {
            let (x, y) = start(id);
            self.touch
                .finger_move(i64::from(id), x + dx, y + dy, self.touch_clock, &mut out);
        }
        if lift {
            self.lift_fingers(fingers, (dx, dy), &mut out);
        }
        self.app.step(out, 0.0);
    }

    /// The fingers of a `stroke` that stayed down come up.
    pub fn lift_stroke(&mut self, fingers: u8, travel: (f32, f32)) {
        let mut out = Vec::new();
        self.lift_fingers(fingers, travel, &mut out);
        self.app.step(out, 0.0);
    }

    fn lift_fingers(&mut self, fingers: u8, (dx, dy): (f32, f32), out: &mut Vec<InputEvent>) {
        for id in 0..fingers {
            let (x, y) = (120.0 + 50.0 * f32::from(id) + dx, 400.0 + dy);
            self.touch
                .finger_up(i64::from(id), x, y, self.touch_clock, out);
        }
    }

    pub fn send(&mut self, event: InputEvent) {
        self.app.step(vec![event], 0.0);
    }

    pub fn frame(&mut self, dt: f64) {
        self.touch_clock += dt;
        let mut events = Vec::new();
        self.touch.tick(self.touch_clock, &mut events);
        self.app.step(events, dt);
    }

    /// The top screen's [`State::name`].
    pub fn screen(&self) -> &'static str {
        self.app.top_name()
    }

    /// Main-channel lines spoken since the last `clear`.
    pub fn spoken(&self) -> Vec<String> {
        self.speech.borrow().main_lines()
    }

    /// Event-channel lines spoken since the last `clear`.
    pub fn spoken_events(&self) -> Vec<String> {
        self.speech.borrow().event_lines()
    }

    /// Every utterance recorded across both main and event channels since the
    /// last `clear`.
    pub fn all_spoken(&self) -> Vec<SpokenEntry> {
        self.speech.borrow().entries().to_vec()
    }

    /// How many times `stop_speech` (both channels) fired since the last
    /// `clear`.
    pub fn speech_stops(&self) -> u32 {
        self.speech.borrow().stop_calls()
    }

    /// Whether gameplay speech ducking is currently engaged.
    pub fn speech_ducked(&self) -> bool {
        self.app.ctx.speech_ducked()
    }

    /// Forgets what was spoken, played and changed so far.
    pub fn clear(&mut self) {
        self.speech.borrow_mut().clear();
        self.sounds.clear();
        self.changes_seen = self.app.ctx.changed;
    }

    /// Asserts that the default global silence key ([`DEFAULT_SILENCE_KEY`],
    /// `F2`) flushes active speech without speaking a stray line, changing
    /// screens, or leaving speech ducking stuck on.
    pub fn assert_silence_key(&mut self) {
        self.assert_silence_key_with(DEFAULT_SILENCE_KEY);
    }

    /// Asserts that `key` silences active speech on the current screen:
    ///
    /// - calls `stop` (or both `stop_main` and `stop_event`) on the speech sink,
    /// - emits no stray spoken line,
    /// - keeps the current top screen unchanged, and
    /// - lifts any active speech duck.
    pub fn assert_silence_key_with(&mut self, key: Key) {
        let before_screen = self.screen();
        let prev_duck = self.app.ctx.settings.audio.duck_for_speech;
        self.app.ctx.settings.audio.duck_for_speech = true;
        self.app.ctx.say("contract silence main probe");
        self.app
            .ctx
            .say_event_with("contract silence event probe", SayEvent::new().force());
        self.clear();

        self.press(key);

        let (stops, stop_main, stop_event, stray) = {
            let s = self.speech.borrow();
            (
                s.stop_calls(),
                s.stop_main_calls(),
                s.stop_event_calls(),
                s.entries().to_vec(),
            )
        };
        self.app.ctx.settings.audio.duck_for_speech = prev_duck;

        let silenced = stops >= 1 || (stop_main >= 1 && stop_event >= 1);
        assert!(
            silenced,
            "pressing silence key {key:?} on screen `{before_screen}` did not silence speech \
             (stop={stops}, stop_main={stop_main}, stop_event={stop_event})"
        );
        assert!(
            stray.is_empty(),
            "pressing silence key {key:?} on screen `{before_screen}` spoke unexpectedly: {stray:?}"
        );
        assert_eq!(
            self.screen(),
            before_screen,
            "pressing silence key {key:?} changed screens from `{before_screen}` to `{}`",
            self.screen()
        );
        assert!(
            !self.speech_ducked(),
            "pressing silence key {key:?} on screen `{before_screen}` left speech ducking engaged"
        );
    }

    /// Runs `trigger`, asserting that a screen transition occurred and the
    /// newly active screen spoke at least one non-empty line on `enter`
    /// (catching swallowed or silent `enter` announcements).
    pub fn assert_transition_speaks(&mut self, trigger: impl FnOnce(&mut Self)) -> Vec<String> {
        let before = self.screen();
        self.clear();
        trigger(self);
        let after = self.screen();
        let screen_changes = self.screens();
        assert!(
            after != before || !screen_changes.is_empty(),
            "expected a screen transition from `{before}`, but stayed on `{after}` with no stack change"
        );
        let lines = self.spoken();
        assert!(
            lines.iter().any(|line| !line.trim().is_empty()),
            "screen transition `{before}` -> `{after}` spoke no main-channel lines"
        );
        lines
    }

    /// Verifies the gameplay event-speech routing contract on the current
    /// screen using [`DEFAULT_SILENCE_KEY`] (`F2`). See
    /// [`Headless::assert_event_speech_routing_with`].
    pub fn assert_event_speech_routing(&mut self) {
        self.assert_event_speech_routing_with(DEFAULT_SILENCE_KEY);
    }

    /// Verifies the gameplay event-speech routing contract on the current
    /// screen:
    ///
    /// - main-channel speech and event-channel speech stay isolated on their
    ///   own channels when a separate event voice is bound (no collision or
    ///   menu flush),
    /// - gameplay event speech engages speech ducking when enabled, and
    /// - pressing `silence_key` flushes active speech and lifts the duck.
    pub fn assert_event_speech_routing_with(&mut self, silence_key: Key) {
        let prev_duck = self.app.ctx.settings.audio.duck_for_speech;
        self.app.ctx.settings.audio.duck_for_speech = true;
        self.clear();

        let main_probe = "contract main routing probe";
        let event_probe = "contract event routing probe";
        self.app.ctx.say(main_probe);
        self.app
            .ctx
            .say_event_with(event_probe, SayEvent::new().force());

        let main_lines = self.spoken();
        let event_lines = self.spoken_events();
        assert!(
            main_lines.iter().any(|l| l == main_probe),
            "main-channel speech probe missing from main lines: {main_lines:?}"
        );
        assert!(
            event_lines.iter().any(|l| l == event_probe),
            "event-channel speech probe missing from event lines: {event_lines:?}"
        );
        assert!(
            !main_lines.iter().any(|l| l == event_probe),
            "event-channel speech leaked onto main channel: {main_lines:?}"
        );
        assert!(
            self.speech_ducked(),
            "gameplay event speech did not engage speech ducking"
        );

        self.clear();
        self.press(silence_key);
        let (stops, stop_main, stop_event) = {
            let s = self.speech.borrow();
            (s.stop_calls(), s.stop_main_calls(), s.stop_event_calls())
        };
        let ducked_after = self.speech_ducked();
        self.app.ctx.settings.audio.duck_for_speech = prev_duck;

        assert!(
            stops >= 1 || (stop_main >= 1 && stop_event >= 1),
            "silence key {silence_key:?} did not flush event speech \
             (stop={stops}, stop_main={stop_main}, stop_event={stop_event})"
        );
        assert!(
            !ducked_after,
            "silence key {silence_key:?} did not lift speech ducking"
        );
    }
}
