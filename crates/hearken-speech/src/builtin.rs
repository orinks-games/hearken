//! The built-in voice: genny's formant synth (`hearken-genny`) played
//! through the game's own sound device, for a player with no screen reader
//! and no speech engine (a handheld, a bare Linux install).
//!
//! It is one more backend in the registry, named [`BUILTIN_BACKEND`], ranked
//! below every Prism voice, so `pick_backend` reaches it only when nothing
//! else can speak; Settings can also choose it outright (see
//! [`crate::SpeechSettings::self_voicing`]). The registry keeps one engine
//! and every `acquire` hands out a handle to it, the way Prism caches one
//! instance per backend, so the three-second health check costs nothing.
//!
//! Lines are rendered a sentence at a time on a worker thread and queued for
//! the output stream, so a long help page starts speaking after its first
//! sentence. An interrupting line bumps a generation counter: the renderer
//! drops anything older and the queue is cleared at once.
//!
//! When the sound device goes away, fails or stops asking for sound, the
//! voice opens the default device again, whatever rate it runs at, and
//! renders from then on at that rate; what was queued for the old device is
//! dropped. Until a device opens the voice reports itself unusable, so
//! speech can move to another voice. See [`output`].

mod output;

pub use output::wake_output;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::backend::{BackendId, SpeechError, VoiceBackend, VoiceFeatures, VoiceRegistry};
use crate::BUILTIN_BACKEND;

/// The built-in voice's registry id; Prism's ids are hashes of the name.
pub const BUILTIN_ID: BackendId = 0x4745_4E4E_5900_0001;

/// Below Prism's UIA last resort: the built-in voice speaks only when
/// nothing on the machine can.
pub const BUILTIN_PRIORITY: i32 = crate::UIA_LAST_RESORT_PRIORITY - 1;

/// The speed multiplier for the 0..1 rate setting: 0.6x to 1.2x across
/// the lower half, then up to 3x, so the middle sounds natural and the top
/// is as quick as a fast screen reader user wants.
pub fn rate_multiplier(rate: f64) -> f64 {
    let r = rate.clamp(0.0, 1.0);
    if r <= 0.5 {
        0.6 + 1.2 * r
    } else {
        1.2 + 3.6 * (r - 0.5)
    }
}

/// Pitch setting 0..1 to a factor on the voice's own pitch, 0.5 = as built.
pub fn pitch_factor(pitch: f64) -> f64 {
    2f64.powf((pitch.clamp(0.0, 1.0) - 0.5) * 1.2)
}

struct Voicing {
    voice: usize,
    rate: f64,
    pitch: f64,
}

struct Shared {
    queue: Mutex<VecDeque<f32>>,
    generation: AtomicU64,
    /// Lines handed to the renderer and not finished yet.
    pending: AtomicUsize,
    /// f32 bits of the volume, 0..1.
    volume: AtomicU32,
    voicing: Mutex<Voicing>,
    /// The output stream's sample rate in whole Hz. The renderer renders
    /// each sentence at it, and changes it only under the queue's lock.
    rate: AtomicU32,
    /// The output stream is open and healthy.
    output_ok: AtomicBool,
    quit: AtomicBool,
}

impl Shared {
    fn new(rate: u32, output_ok: bool) -> Shared {
        Shared {
            queue: Mutex::new(VecDeque::new()),
            generation: AtomicU64::new(0),
            pending: AtomicUsize::new(0),
            volume: AtomicU32::new(1.0f32.to_bits()),
            voicing: Mutex::new(Voicing {
                voice: 0,
                rate: 0.5,
                pitch: 0.5,
            }),
            rate: AtomicU32::new(rate),
            output_ok: AtomicBool::new(output_ok),
            quit: AtomicBool::new(false),
        }
    }

    /// The output now plays at `hz`. On a change, what was queued for the
    /// old rate is dropped; the renderer sees the new rate before it queues
    /// anything more, since both happen under the queue's lock.
    fn follow_rate(&self, hz: u32) {
        let queue = self.queue.lock();
        if self.rate.swap(hz, Ordering::AcqRel) != hz {
            if let Ok(mut queue) = queue {
                queue.clear();
            }
        }
    }
}

struct Job {
    text: String,
    generation: u64,
}

enum OutputOpener {
    Live,
    Hook(fn() -> bool),
}

impl OutputOpener {
    fn open(&self, shared: Arc<Shared>) -> bool {
        match self {
            Self::Live => output::open(shared),
            Self::Hook(hook) => hook(),
        }
    }
}

/// One synth, one renderer thread and one output stream, shared by every
/// handle the registry gives out.
///
/// The sound device and renderer thread open lazily on the first spoken line
/// so enumerating backends (for example `event_backend_options` while a
/// screen reader is active) never opens an unused output stream.
pub struct BuiltinEngine {
    shared: Arc<Shared>,
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    started: OnceLock<bool>,
    open_output: OutputOpener,
}

impl BuiltinEngine {
    /// Prepare a live engine whose sound device opens on first speech. A
    /// machine with no sound device marks the voice unusable on that first
    /// attempt.
    pub fn start() -> Arc<BuiltinEngine> {
        let shared = Arc::new(Shared::new(0, true));
        Arc::new(BuiltinEngine {
            shared,
            jobs: Mutex::new(None),
            started: OnceLock::new(),
            open_output: OutputOpener::Live,
        })
    }

    /// Prepare a lazy offline engine whose `on_open` hook runs on the first
    /// spoken line (for tests verifying lazy device opening).
    #[doc(hidden)]
    pub fn lazy_offline(on_open: fn() -> bool) -> Arc<BuiltinEngine> {
        let shared = Arc::new(Shared::new(16_000, true));
        Arc::new(BuiltinEngine {
            shared,
            jobs: Mutex::new(None),
            started: OnceLock::new(),
            open_output: OutputOpener::Hook(on_open),
        })
    }

    /// An engine with no sound device that still renders, its samples
    /// left in the queue: for tests, and for checking a line's length.
    pub fn offline() -> Arc<BuiltinEngine> {
        let shared = Arc::new(Shared::new(16_000, true));
        let (jobs, rx) = mpsc::channel::<Job>();
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || render_loop(&worker, &rx));
        let started = OnceLock::new();
        let _ = started.set(true);
        Arc::new(BuiltinEngine {
            shared,
            jobs: Mutex::new(Some(jobs)),
            started,
            open_output: OutputOpener::Hook(|| true),
        })
    }

    fn ensure_started(&self) -> bool {
        *self.started.get_or_init(|| {
            let opened = self.open_output.open(Arc::clone(&self.shared));
            if !opened {
                self.shared.output_ok.store(false, Ordering::Release);
                return false;
            }
            let (tx, rx) = mpsc::channel::<Job>();
            let worker = Arc::clone(&self.shared);
            match std::thread::Builder::new()
                .name("builtin-voice".into())
                .spawn(move || render_loop(&worker, &rx))
            {
                Ok(_) => {
                    if let Ok(mut slot) = self.jobs.lock() {
                        *slot = Some(tx);
                    }
                    true
                }
                Err(err) => {
                    log::warn!("Built-in voice: no renderer thread: {err}");
                    self.shared.output_ok.store(false, Ordering::Release);
                    false
                }
            }
        })
    }

    /// What the output thread does when it opens a device at `hz`: tests
    /// call it to stand in for a device at another rate.
    #[doc(hidden)]
    pub fn follow_rate(&self, hz: u32) {
        self.shared.follow_rate(hz);
    }

    /// Samples rendered and not yet played.
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().map_or(0, |q| q.len())
    }

    /// Wait until everything handed over is rendered (tests).
    pub fn wait_rendered(&self, limit: Duration) -> bool {
        let start = std::time::Instant::now();
        while self.shared.pending.load(Ordering::Acquire) > 0 {
            if start.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn usable(&self) -> bool {
        self.shared.output_ok.load(Ordering::Acquire)
    }

    fn say(&self, text: &str, interrupt: bool) -> bool {
        if !self.ensure_started() {
            return false;
        }
        let generation = if interrupt {
            self.cut()
        } else {
            self.shared.generation.load(Ordering::Acquire)
        };
        self.shared.pending.fetch_add(1, Ordering::AcqRel);
        let sent = self.jobs.lock().ok().and_then(|guard| {
            guard.as_ref().map(|tx| {
                tx.send(Job {
                    text: text.to_string(),
                    generation,
                })
                .is_ok()
            })
        });
        if sent != Some(true) {
            self.shared.pending.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Drop everything queued or being rendered; the new generation.
    fn cut(&self) -> u64 {
        let generation = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.clear();
        }
        generation
    }

    fn speaking(&self) -> bool {
        self.shared.pending.load(Ordering::Acquire) > 0
            || self.shared.queue.lock().is_ok_and(|q| !q.is_empty())
    }
}

impl Drop for BuiltinEngine {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
    }
}

/// How far a sentence got into the queue.
enum Queued {
    All,
    /// An interrupting line came first.
    Cut,
    /// The output's rate changed; render it again at the new one.
    Stale,
}

fn render_loop(shared: &Shared, rx: &mpsc::Receiver<Job>) {
    let voices: Vec<hearken_genny::Voice> = hearken_genny::VOICE_NAMES
        .iter()
        .filter_map(|name| hearken_genny::voice(name))
        .collect();
    while let Ok(job) = rx.recv() {
        if shared.quit.load(Ordering::Acquire) {
            return;
        }
        'sentences: for sentence in hearken_genny::sentences(&job.text) {
            loop {
                if shared.generation.load(Ordering::Acquire) != job.generation {
                    break 'sentences;
                }
                let hz = shared.rate.load(Ordering::Acquire);
                match render(shared, &voices, sentence, &job, hz) {
                    Queued::All => continue 'sentences,
                    Queued::Cut => break 'sentences,
                    Queued::Stale => {}
                }
            }
        }
        shared.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Renders one sentence at `hz` and queues it a chunk at a time.
fn render(
    shared: &Shared,
    voices: &[hearken_genny::Voice],
    sentence: &str,
    job: &Job,
    hz: u32,
) -> Queued {
    let sr = f64::from(hz);
    let (mut voice, rate) = {
        let v = shared.voicing.lock().expect("built-in voice settings lock");
        let voice = voices
            .get(v.voice)
            .cloned()
            .unwrap_or_else(|| voices[0].clone());
        (voice, (v.pitch, v.rate))
    };
    voice.pitch *= pitch_factor(rate.0);
    let multiplier = rate_multiplier(rate.1);
    let mut samples = hearken_genny::speak(sentence, &voice, sr, multiplier);
    if samples.is_empty() {
        return Queued::All;
    }
    // The pause genny leaves between sentences of one line.
    let gap = (0.2 / multiplier * sr) as usize;
    samples.extend(std::iter::repeat_n(0.0, gap));
    for chunk in samples.chunks(4096) {
        // Checked under the lock that `cut` and `follow_rate` clear
        // the queue under, so a chunk is never queued after either.
        let Ok(mut queue) = shared.queue.lock() else {
            continue;
        };
        if shared.generation.load(Ordering::Acquire) != job.generation {
            return Queued::Cut;
        }
        if shared.rate.load(Ordering::Acquire) != hz {
            return Queued::Stale;
        }
        queue.extend(chunk);
    }
    Queued::All
}

/// A handle on the shared engine: what `acquire` returns.
pub struct BuiltinVoice {
    engine: Arc<BuiltinEngine>,
}

impl VoiceBackend for BuiltinVoice {
    fn name(&self) -> String {
        BUILTIN_BACKEND.to_string()
    }

    fn features(&self) -> VoiceFeatures {
        VoiceFeatures {
            is_supported_at_runtime: self.engine.usable(),
            ..VoiceFeatures::ADJUSTABLE
        }
    }

    fn output(&mut self, text: &str, interrupt: bool) -> Result<(), SpeechError> {
        self.speak(text, interrupt)
    }

    fn speak(&mut self, text: &str, interrupt: bool) -> Result<(), SpeechError> {
        if self.engine.say(text, interrupt) {
            Ok(())
        } else {
            Err(prismer::Error::SpeakFailure)
        }
    }

    fn braille(&mut self, _text: &str) -> Result<(), SpeechError> {
        Err(prismer::Error::NotImplemented)
    }

    fn stop(&mut self) -> Result<(), SpeechError> {
        self.engine.cut();
        Ok(())
    }

    fn is_speaking(&self) -> Result<bool, SpeechError> {
        Ok(self.engine.speaking())
    }

    fn speaking_report(&self) -> Option<bool> {
        Some(self.engine.speaking())
    }

    fn set_rate(&mut self, rate: f64) -> Result<(), SpeechError> {
        self.engine
            .shared
            .voicing
            .lock()
            .expect("voicing lock")
            .rate = rate;
        Ok(())
    }

    fn set_pitch(&mut self, pitch: f64) -> Result<(), SpeechError> {
        self.engine
            .shared
            .voicing
            .lock()
            .expect("voicing lock")
            .pitch = pitch;
        Ok(())
    }

    fn set_volume(&mut self, volume: f64) -> Result<(), SpeechError> {
        let v = volume.clamp(0.0, 1.0) as f32;
        self.engine
            .shared
            .volume
            .store(v.to_bits(), Ordering::Relaxed);
        Ok(())
    }

    fn voices_count(&self) -> Result<usize, SpeechError> {
        Ok(hearken_genny::VOICE_NAMES.len())
    }

    fn voice_name(&self, index: usize) -> Result<String, SpeechError> {
        hearken_genny::VOICE_NAMES
            .get(index)
            .map(|name| name.to_string())
            .ok_or(prismer::Error::RangeOutOfBounds)
    }

    fn set_voice(&mut self, index: usize) -> Result<(), SpeechError> {
        if index >= hearken_genny::VOICE_NAMES.len() {
            return Err(prismer::Error::RangeOutOfBounds);
        }
        self.engine
            .shared
            .voicing
            .lock()
            .expect("voicing lock")
            .voice = index;
        Ok(())
    }
}

/// A registry with the built-in voice after every backend of `inner` (or
/// alone, when Prism could not start at all).
pub struct WithBuiltin {
    inner: Option<Box<dyn VoiceRegistry>>,
    engine: OnceLock<Arc<BuiltinEngine>>,
    start: fn() -> Arc<BuiltinEngine>,
}

impl WithBuiltin {
    pub fn new(inner: Option<Box<dyn VoiceRegistry>>) -> WithBuiltin {
        WithBuiltin::with_engine(inner, BuiltinEngine::start)
    }

    /// Tests supply an engine of their own.
    pub fn with_engine(
        inner: Option<Box<dyn VoiceRegistry>>,
        start: fn() -> Arc<BuiltinEngine>,
    ) -> WithBuiltin {
        WithBuiltin {
            inner,
            engine: OnceLock::new(),
            start,
        }
    }

    /// The engine, once something acquired the built-in voice.
    pub fn engine(&self) -> Option<Arc<BuiltinEngine>> {
        self.engine.get().cloned()
    }

    fn inner_count(&self) -> usize {
        self.inner.as_ref().map_or(0, |r| r.backend_count())
    }
}

impl VoiceRegistry for WithBuiltin {
    fn backend_count(&self) -> usize {
        self.inner_count() + 1
    }

    fn id_at(&self, index: usize) -> Option<BackendId> {
        let count = self.inner_count();
        if index < count {
            self.inner.as_ref()?.id_at(index)
        } else if index == count {
            Some(BUILTIN_ID)
        } else {
            None
        }
    }

    fn id_by_name(&self, name: &str) -> Option<BackendId> {
        if name.eq_ignore_ascii_case(BUILTIN_BACKEND) {
            return Some(BUILTIN_ID);
        }
        self.inner.as_ref()?.id_by_name(name)
    }

    fn name_of(&self, id: BackendId) -> Option<String> {
        if id == BUILTIN_ID {
            return Some(BUILTIN_BACKEND.to_string());
        }
        self.inner.as_ref()?.name_of(id)
    }

    fn priority_of(&self, id: BackendId) -> i32 {
        if id == BUILTIN_ID {
            return BUILTIN_PRIORITY;
        }
        self.inner.as_ref().map_or(i32::MIN, |r| r.priority_of(id))
    }

    fn acquire(&self, id: BackendId) -> Result<Box<dyn VoiceBackend>, SpeechError> {
        if id == BUILTIN_ID {
            let engine = Arc::clone(self.engine.get_or_init(self.start));
            return Ok(Box::new(BuiltinVoice { engine }));
        }
        match &self.inner {
            Some(inner) => inner.acquire(id),
            None => Err(prismer::Error::BackendNotAvailable),
        }
    }

    fn settle(&self) {
        if let Some(inner) = &self.inner {
            inner.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_middle_is_natural_and_ends_are_wide() {
        assert!((rate_multiplier(0.0) - 0.6).abs() < 1e-9);
        assert!((rate_multiplier(0.5) - 1.2).abs() < 1e-9);
        assert!((rate_multiplier(1.0) - 3.0).abs() < 1e-9);
        assert!((pitch_factor(0.5) - 1.0).abs() < 1e-9);
    }
}
