//! A headless app for tests: captured speech, a throwaway data folder, no
//! window. The capture answers like a player with a real voice: a screen
//! reader that can change rate, and a separate event voice.

use std::cell::RefCell;
use std::rc::Rc;

use hearken_audio::{Audio, MemoryClips, Recorder, RecordingBackend};
use hearken_speech::{CaptureSpeech, SharedCapture};

use crate::app::App;
use crate::controller::fakes::{FakePad, MotorCall};
use crate::ctx::Ctx;
use crate::game::Game;
use crate::input::{InputEvent, Key};
use crate::paths::Paths;
use crate::settings::Settings;
use crate::state::State;
use crate::touch::{Gesture, Recognizer};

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

    /// Main-channel lines spoken since the last `clear`.
    pub fn spoken(&self) -> Vec<String> {
        self.speech.borrow().main_lines()
    }

    /// Forgets what was spoken, played and changed so far.
    pub fn clear(&mut self) {
        self.speech.borrow_mut().clear();
        self.sounds.clear();
        self.changes_seen = self.app.ctx.changed;
    }
}
