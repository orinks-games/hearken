//! The Prism-backed speech object: a direct [`SpeechSink`] implementation.
//!
//! Main thread only -- see the threading note at the crate root.

use std::time::Duration;

use crate::SpeechEnv;

use super::backend::{
    event_voice_choice, main_backend_options, narrator_running, never_automatic,
    pick_backend_explained, pick_event_backend, preserve_backend_default_pitch, usable,
    EventVoiceChoice, PreferenceMiss, PrismRegistry, VoiceBackend, VoiceFeatures, VoiceRegistry,
};
use super::{PreviewFeature, SpeechSink, VoiceReport, EVENT_BACKEND, REFRESH_INTERVAL_S};

/// How long the first lines wait when the game starts on VoiceOver. VoiceOver
/// reads the newly focused game window aloud as the game opens, and that cuts
/// off any announcement already posted: the opening screen went unheard.
const VOICEOVER_STARTUP_HOLD: Duration = Duration::from_millis(1500);

/// The observer's terminal stream is written at the real speech-sink
/// boundary. That excludes pacing and transcript bookkeeping that never reaches the player.
fn stream_player_speech(stream_transcript_var: &str, text: &str) {
    if std::env::var_os(stream_transcript_var).is_some_and(|value| !value.is_empty()) {
        println!("{text}");
    }
}

/// The player's speech parameters as last pushed, so a backend swap
/// mid-session can re-apply them to the new voice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeechConfig {
    pub rate: Option<f64>,
    pub pitch: Option<f64>,
    pub volume: Option<f64>,
    pub voice: Option<String>,
}

impl SpeechConfig {
    fn is_empty(&self) -> bool {
        self.rate.is_none() && self.pitch.is_none() && self.volume.is_none() && self.voice.is_none()
    }
}

/// Speech output channel for the whole game.
///
/// All game text flows through [`SpeechSink::say`]. `interrupt == true` cuts
/// off the previous utterance, which is what menu navigation wants; pass
/// `false` for queued announcements such as tutorial text.
pub struct Speech {
    // Declaration order is the drop order: both voices are released before
    // the context that produced them, which Prism requires.
    backend: Option<Box<dyn VoiceBackend>>,
    event_backend: Option<Box<dyn VoiceBackend>>,
    ctx: Option<Box<dyn VoiceRegistry>>,
    override_name: Option<String>,
    /// The main voice Settings chose (`select_main_backend`), after the
    /// environment override.
    chosen_main: Option<String>,
    /// The preferred main voice that was last passed over, and why, so a
    /// probe warns when that changes rather than every 3 seconds.
    main_miss: Option<(String, PreferenceMiss)>,
    event_pref: Option<String>,
    /// The event voice last asked for that could not be bound, so its
    /// unavailability is logged once rather than at every probe's retry.
    event_unavailable: Option<String>,
    config: SpeechConfig,
    /// Stereo pan for the driving event voice, `-1.0` (left) to `+1.0` (right).
    event_pan: f64,
    /// Lazy stereo output player for panned `speak_to_memory` utterances.
    panned_player: Option<crate::pan::PannedPlayer>,
    /// Settings > Speech, "Output: braille only". Kept on the object rather
    /// than the backend so it survives a backend swap the way `config` does.
    braille_only: bool,
    refresh_timer: f64,
    /// The Narrator probe `pick_backend` gates the UIA backend on; the real
    /// process scan in the game, swappable so a test can stand Narrator up.
    narrator_probe: fn() -> bool,
    /// The environment variable names this instance reads, so two games on
    /// one machine never share them.
    env: SpeechEnv,
}

impl Default for Speech {
    fn default() -> Self {
        Self::disabled()
    }
}

impl Speech {
    /// Start speech the way a game does: disabled when `env.no_speech` is
    /// set, forced to a backend named by `env.backend`, otherwise the best
    /// voice that is usable right now. Never fails: with no Prism, no
    /// backend, or an error during start-up the game continues silently.
    pub fn new(env: &SpeechEnv) -> Self {
        Self::start(env, false)
    }

    /// Start speech for a replacement worker after the previous one wedged:
    /// the same selection as [`Speech::new`], on freshly created backend
    /// instances rather than the cached ones the stuck worker still holds
    /// (see [`PrismRegistry::new_fresh`]).
    pub fn new_after_wedge(env: &SpeechEnv) -> Self {
        Self::start(env, true)
    }

    fn start(env: &SpeechEnv, after_wedge: bool) -> Self {
        let override_name = std::env::var(&env.backend)
            .ok()
            .filter(|name| !name.is_empty());
        if std::env::var_os(&env.no_speech).is_some_and(|value| !value.is_empty()) {
            log::info!("Speech disabled via {}", env.no_speech);
            let mut speech = Self::disabled_with_override(override_name);
            speech.env = env.clone();
            return speech;
        }
        let registry = if after_wedge {
            PrismRegistry::new_fresh()
        } else {
            PrismRegistry::new()
        };
        // The built-in voice joins Prism's backends, and stands alone when
        // Prism could not start.
        #[cfg(feature = "genny-voice")]
        let registry: Result<Box<dyn VoiceRegistry>, prismer::Error> = {
            let inner = match registry {
                Ok(registry) => Some(Box::new(registry) as Box<dyn VoiceRegistry>),
                Err(err) => {
                    log::error!("Screen reader speech unavailable: {err}");
                    None
                }
            };
            Ok(Box::new(crate::builtin::WithBuiltin::new(inner)))
        };
        #[cfg(not(feature = "genny-voice"))]
        let registry = registry.map(|r| Box::new(r) as Box<dyn VoiceRegistry>);
        let mut speech = match registry {
            Ok(registry) => {
                let speech = Self::with_registry(registry, override_name);
                if let Some(ctx) = &speech.ctx {
                    ctx.settle();
                }
                speech
            }
            Err(err) => {
                log::error!("Speech unavailable; continuing silently: {err}");
                Self::disabled_with_override(override_name)
            }
        };
        speech.env = env.clone();
        speech
    }

    /// No context at all: what a disabled environment yields. Every call is
    /// a safe no-op and every query answers "nothing bound".
    pub fn disabled() -> Self {
        Self::disabled_with_override(None)
    }

    fn disabled_with_override(override_name: Option<String>) -> Self {
        Self {
            backend: None,
            event_backend: None,
            ctx: None,
            override_name,
            chosen_main: None,
            main_miss: None,
            event_pref: None,
            event_unavailable: None,
            config: SpeechConfig::default(),
            event_pan: 0.0,
            panned_player: None,
            braille_only: false,
            refresh_timer: 0.0,
            narrator_probe: narrator_running,
            env: SpeechEnv {
                no_speech: String::new(),
                backend: String::new(),
                stream_transcript: String::new(),
            },
        }
    }

    /// Start speech on a registry the caller supplies (the real Prism one or
    /// a fake), running the same backend-selection logic as start-up.
    pub fn with_registry(ctx: Box<dyn VoiceRegistry>, override_name: Option<String>) -> Self {
        let mut speech = Self::disabled_with_override(override_name);
        speech.ctx = Some(ctx);
        speech.backend = speech.pick_main();
        match &speech.backend {
            None => {
                // Keep the context: the player may start their screen reader
                // after the game, and refresh() will connect to it then.
                log::warn!("No usable speech backend yet; will keep checking");
            }
            Some(backend) => {
                log::info!("Speech backend: {}", backend.name());
                speech.select_event_backend(Some(EVENT_BACKEND));
                if speech.event_backend.is_some() {
                    log::info!("Event speech backend: {}", speech.event_backend_name());
                }
            }
        }
        speech
    }

    /// Assemble a speech object from already-chosen parts, skipping the
    /// start-up selection. Useful for tests that hand it fake backends
    /// directly; nothing in the normal start-up path calls it.
    pub fn from_parts(
        ctx: Option<Box<dyn VoiceRegistry>>,
        backend: Option<Box<dyn VoiceBackend>>,
        event_backend: Option<Box<dyn VoiceBackend>>,
    ) -> Self {
        Self {
            backend,
            event_backend,
            ctx,
            override_name: None,
            chosen_main: None,
            main_miss: None,
            event_pref: None,
            event_unavailable: None,
            config: SpeechConfig::default(),
            event_pan: 0.0,
            panned_player: None,
            braille_only: false,
            refresh_timer: 0.0,
            narrator_probe: narrator_running,
            env: SpeechEnv {
                no_speech: String::new(),
                backend: String::new(),
                stream_transcript: String::new(),
            },
        }
    }

    /// Install a pre-built [`crate::pan::PannedPlayer`] (e.g. an offline
    /// player in unit tests so panned utterances do not open an audio device).
    pub fn set_panned_player(&mut self, player: crate::pan::PannedPlayer) {
        self.panned_player = Some(player);
    }

    /// Access the panned player if one has been created (for tests).
    pub fn panned_player(&self) -> Option<&crate::pan::PannedPlayer> {
        self.panned_player.as_ref()
    }

    /// Replace the Narrator probe (tests only): `|| true` stands Narrator
    /// up so the UIA route can be picked without the real process.
    pub fn set_narrator_probe(&mut self, probe: fn() -> bool) {
        self.narrator_probe = probe;
    }

    /// Replace the main voice outright (a test standing in for "the screen
    /// reader the game happens to hold").
    pub fn set_main_backend(&mut self, backend: Option<Box<dyn VoiceBackend>>) {
        self.backend = backend;
    }

    /// Replace the event voice outright.
    pub fn set_event_backend(&mut self, backend: Option<Box<dyn VoiceBackend>>) {
        self.event_backend = backend;
    }

    /// The backend tried first: the environment's, else the one Settings
    /// chose.
    fn main_preference(&self) -> Option<&str> {
        self.override_name
            .as_deref()
            .or(self.chosen_main.as_deref())
    }

    /// Run the main voice selection, warning when the preferred voice is
    /// passed over or bound again rather than on every probe.
    fn pick_main(&mut self) -> Option<Box<dyn VoiceBackend>> {
        let ctx = self.ctx.as_ref()?;
        let preference = self.main_preference().map(str::to_string);
        let (picked, miss) =
            pick_backend_explained(ctx.as_ref(), preference.as_deref(), self.narrator_probe);
        let preference = preference.filter(|name| !name.is_empty());
        let now = preference.clone().zip(miss);
        if now != self.main_miss {
            match (&now, &self.main_miss, &preference) {
                (Some((name, miss)), _, _) => log::warn!("{}", miss.describe(name)),
                (None, Some((was, _)), Some(name)) if was == name => {
                    log::info!("Requested speech backend {name} is usable again; using it");
                }
                _ => {}
            }
            self.main_miss = now;
        }
        picked
    }

    /// The remembered speech parameters.
    pub fn config(&self) -> &SpeechConfig {
        &self.config
    }

    // -- adjustable parameters -------------------------------------------------
    //
    // Prism exposes rate, pitch, volume (each a 0..1 float) and voice (an index)
    // per backend, gated by feature flags. Running screen readers such as NVDA
    // report no support -- they own those settings themselves -- while software
    // voices like SAPI and OneCore support all of them. A change is pushed to
    // every backend that supports it, so the main voice and the separate event
    // voice stay in sync.

    fn backends(&self) -> impl Iterator<Item = &dyn VoiceBackend> {
        self.backend
            .as_deref()
            .into_iter()
            .chain(self.event_backend.as_deref())
    }

    fn backends_mut(&mut self) -> impl Iterator<Item = &mut Box<dyn VoiceBackend>> {
        self.backend
            .as_mut()
            .into_iter()
            .chain(self.event_backend.as_mut())
    }

    fn any_supports(&self, feature: fn(VoiceFeatures) -> bool) -> bool {
        self.backends().any(|backend| feature(backend.features()))
    }

    fn configure_backend(backend: &mut dyn VoiceBackend, config: &SpeechConfig) {
        let features = backend.features();
        let name = backend.name();
        let axes: [(Option<f64>, bool, &str); 3] = [
            (config.rate, features.supports_set_rate, "rate"),
            (config.pitch, features.supports_set_pitch, "pitch"),
            (config.volume, features.supports_set_volume, "volume"),
        ];
        for (value, supported, attr) in axes {
            let Some(value) = value else { continue };
            if !supported {
                continue;
            }
            if attr == "pitch" && preserve_backend_default_pitch(backend, value) {
                continue;
            }
            let result = match attr {
                "rate" => backend.set_rate(value),
                "pitch" => backend.set_pitch(value),
                _ => backend.set_volume(value),
            };
            if let Err(err) = result {
                log::warn!("Could not set speech {attr} on {name}: {err}");
            }
        }
        let Some(voice) = config.voice.as_deref().filter(|voice| !voice.is_empty()) else {
            return;
        };
        if !features.selects_voices() {
            return;
        }
        let result = (|| -> Result<(), prismer::Error> {
            for index in 0..backend.voices_count()? {
                if backend.voice_name(index)? == voice {
                    backend.set_voice(index)?;
                    break;
                }
            }
            Ok(())
        })();
        if let Err(err) = result {
            log::warn!("Could not set speech voice on {name}: {err}");
        }
    }

    /// Deliver `text` the way the player asked for: to the braille display
    /// alone when braille-only is on and this voice has one, otherwise
    /// spoken. A display call that fails is spoken instead -- the game
    /// must never go quiet because a display unplugged -- and logged, so a
    /// session log explains why a braille-only player suddenly heard it.
    fn deliver_with_backend(
        backend: &mut dyn VoiceBackend,
        text: &str,
        interrupt: bool,
        braille_only: bool,
    ) -> bool {
        if braille_only && backend.features().supports_braille {
            match backend.braille(text) {
                Ok(()) => return true,
                Err(err) => log::warn!("Braille output failed; speaking instead: {err}"),
            }
        }
        Self::speak_with_backend(backend, text, interrupt)
    }

    fn speak_with_backend(backend: &mut dyn VoiceBackend, text: &str, interrupt: bool) -> bool {
        let features = backend.features();
        if super::output_suspended() {
            if features.supports_braille {
                let _ = backend.braille(text);
            }
            return true;
        }
        let result = if features.supports_speak && features.supports_braille {
            // Prism's output() for a braille-capable screen reader is speak()
            // then braille(), and it fails the whole call when the braille
            // half fails, after the line was already spoken. ZDSR with no
            // display did that on every line, so each one counted as a dead
            // voice and was spoken twice. Do the two halves here, and let
            // only speech count.
            backend.speak(text, interrupt).map(|()| {
                if let Err(err) = backend.braille(text) {
                    log::debug!("Braille output failed: {err}");
                }
            })
        } else if features.supports_output {
            backend.output(text, interrupt)
        } else if features.supports_speak {
            backend.speak(text, interrupt)
        } else {
            return false;
        };
        match result {
            Ok(()) => true,
            Err(err) => {
                log::warn!("Speech output failed: {err}");
                false
            }
        }
    }

    fn stop_backend(backend: Option<&mut Box<dyn VoiceBackend>>) {
        let Some(backend) = backend else { return };
        if backend.features().supports_stop {
            // A stop that fails is nothing to act on; the next utterance
            // interrupts anyway.
            let _ = backend.stop();
        }
    }

    fn speak_panned(
        backend: &mut dyn VoiceBackend,
        player: &mut Option<crate::pan::PannedPlayer>,
        pan: f64,
        text: &str,
        interrupt: bool,
    ) -> bool {
        if super::output_suspended() {
            return true;
        }
        if interrupt {
            if let Some(p) = player.as_ref() {
                p.stop();
            }
            if backend.features().supports_stop {
                let _ = backend.stop();
            }
        }
        let mut pcm: Vec<f32> = Vec::new();
        let mut channels = 0u32;
        let mut sample_rate = 0u32;
        let res = backend.speak_to_memory(text, &mut |samples, ch, rate| {
            if channels == 0 {
                channels = ch;
                sample_rate = rate;
            }
            if ch == channels && rate == sample_rate {
                pcm.extend_from_slice(samples);
            }
        });
        if let Err(err) = res {
            log::warn!("Panned speech synthesis failed; falling back to direct output: {err}");
            return false;
        }
        if pcm.is_empty() || channels == 0 || sample_rate == 0 {
            return false;
        }
        let p = player.get_or_insert_with(crate::pan::PannedPlayer::new);
        if !p.enqueue(&pcm, channels, sample_rate, pan as f32, interrupt) {
            log::warn!("Panned speech output unavailable; falling back to direct output");
            return false;
        }
        true
    }

    fn reapply_config(&mut self) {
        let config = self.config.clone();
        for backend in self.backends_mut() {
            Self::configure_backend(backend.as_mut(), &config);
        }
    }
}

impl SpeechSink for Speech {
    fn available(&self) -> bool {
        self.backend.is_some()
    }

    fn startup_hold(&self) -> Duration {
        match &self.backend {
            Some(backend) if backend.name().starts_with("VoiceOver") => VOICEOVER_STARTUP_HOLD,
            _ => Duration::ZERO,
        }
    }

    fn backend_name(&self) -> String {
        match &self.backend {
            None => "none".to_string(),
            Some(backend) => backend.name(),
        }
    }

    fn has_separate_event_voice(&self) -> bool {
        self.event_backend.is_some()
    }

    fn event_backend_name(&self) -> String {
        match &self.event_backend {
            None => "none".to_string(),
            Some(backend) => backend.name(),
        }
    }

    fn supports_rate(&self) -> bool {
        self.any_supports(|features| features.supports_set_rate)
    }

    fn event_supports_rate(&self) -> bool {
        self.event_backend
            .as_ref()
            .is_some_and(|backend| backend.features().supports_set_rate)
    }

    fn event_supports_pan(&self) -> bool {
        self.event_backend
            .as_ref()
            .or(self.backend.as_ref())
            .is_some_and(|backend| backend.features().supports_speak_to_memory)
    }

    fn set_event_pan(&mut self, pan: f64) {
        self.event_pan = crate::pan::normalize_pan(pan);
    }

    fn supports_pitch(&self) -> bool {
        self.any_supports(|features| features.supports_set_pitch)
    }

    fn supports_volume(&self) -> bool {
        self.any_supports(|features| features.supports_set_volume)
    }

    fn event_backend_options(&self) -> Vec<String> {
        // Usable backends that can serve as a separate event voice: the
        // controllable software voices (SAPI, OneCore, ...) other than the
        // main voice -- screen readers are excluded because they cannot be
        // driven independently. Clipboard and No Speech take rate and voice
        // calls but say nothing, so they are left out. In registry order.
        let (Some(ctx), Some(main)) = (&self.ctx, &self.backend) else {
            return Vec::new();
        };
        let main_name = main.name();
        let ids: Vec<_> = (0..ctx.backend_count())
            .filter_map(|index| ctx.id_at(index))
            .collect();
        let mut options = Vec::new();
        for backend_id in ids {
            let Ok(backend) = ctx.acquire(backend_id) else {
                continue;
            };
            // Registry names, like the main voice options: the name a
            // saved choice is looked up by.
            let name = ctx.name_of(backend_id).unwrap_or_else(|| backend.name());
            if name == main_name
                || backend.name() == main_name
                || never_automatic(&name)
                || !usable(backend.as_ref())
            {
                continue;
            }
            let features = backend.features();
            if features.supports_set_voice || features.supports_set_rate {
                options.push(name);
            }
        }
        options
    }

    fn main_backend_options(&self) -> Vec<String> {
        match &self.ctx {
            Some(ctx) => main_backend_options(ctx.as_ref(), self.narrator_probe),
            None => Vec::new(),
        }
    }

    fn select_main_backend(&mut self, name: Option<&str>) {
        let name = name.filter(|name| !name.is_empty()).map(str::to_string);
        if self.chosen_main == name {
            return;
        }
        log::info!(
            "Main speech voice chosen: {}",
            name.as_deref().unwrap_or("automatic")
        );
        self.chosen_main = name;
        self.refresh();
    }

    fn select_event_backend(&mut self, name: Option<&str>) {
        // Remember the preference even when it cannot be honored right now:
        // refresh() re-runs the selection after a backend swap or when a
        // screen reader appears mid-session.
        let name = name.filter(|name| !name.is_empty());
        self.event_pref = name.map(str::to_string);
        if self.ctx.is_none() || self.backend.is_none() {
            return;
        }
        let main_name = self.backend_name();
        // Enumerating acquires every backend, so skip it when the answer
        // cannot need it: no preference, or the main voice's own name.
        let options = match name {
            Some(name) if name != main_name => self.event_backend_options(),
            _ => Vec::new(),
        };
        let EventVoiceChoice::Separate(name) = event_voice_choice(name, &main_name, &options)
        else {
            self.event_backend = None;
            self.event_unavailable = None;
            return;
        };
        let (Some(ctx), Some(main)) = (&self.ctx, &self.backend) else {
            return;
        };
        self.event_backend = pick_event_backend(ctx.as_ref(), Some(main.as_ref()), &name);
        if self.event_backend.is_some() {
            self.event_unavailable = None;
        } else if self.event_unavailable.as_deref() != Some(name.as_str()) {
            // Once per voice, not once per probe or settings change.
            log::info!("Event speech backend {name} not available; events use the main voice");
            self.event_unavailable = Some(name);
        }
    }

    fn voice_names(&self) -> Vec<String> {
        // Installed voice names from the first backend that lets us pick one.
        // Empty when no backend supports voice selection (for example when the
        // only voice is a running screen reader).
        for backend in self.backends() {
            if !backend.features().selects_voices() {
                continue;
            }
            let names = (|| -> Result<Vec<String>, prismer::Error> {
                (0..backend.voices_count()?)
                    .map(|index| backend.voice_name(index))
                    .collect()
            })();
            if let Ok(names) = names {
                return names;
            }
        }
        Vec::new()
    }

    fn configure(
        &mut self,
        rate: Option<f64>,
        pitch: Option<f64>,
        volume: Option<f64>,
        voice: Option<&str>,
    ) {
        // Unsupported parameters (and backends) are skipped silently, and any
        // backend failure is logged without disturbing the others or the
        // game. The values are remembered so a backend swap mid-session (see
        // `refresh`) can re-apply the player's settings to the new voice.
        if rate.is_some() {
            self.config.rate = rate;
        }
        if pitch.is_some() {
            self.config.pitch = pitch;
        }
        if volume.is_some() {
            self.config.volume = volume;
        }
        if let Some(voice) = voice {
            self.config.voice = Some(voice.to_string());
        }
        let request = SpeechConfig {
            rate,
            pitch,
            volume,
            voice: voice.map(str::to_string),
        };
        for backend in self.backends_mut() {
            Self::configure_backend(backend.as_mut(), &request);
        }
    }

    fn say(&mut self, text: &str, interrupt: bool) {
        if text.is_empty() {
            return;
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let braille_only = self.braille_only;
        let mut spoken =
            Self::deliver_with_backend(backend.as_mut(), text, interrupt, braille_only);
        if !spoken {
            // The utterance failed: the screen reader probably just quit or was
            // switched. Re-detect immediately and retry once so this line is not
            // lost; if nothing can speak right now, poll() keeps looking.
            self.backend = None;
            if self.refresh() {
                if let Some(backend) = self.backend.as_mut() {
                    spoken =
                        Self::deliver_with_backend(backend.as_mut(), text, interrupt, braille_only);
                    if !spoken {
                        self.backend = None;
                    }
                }
            }
        }
        if spoken {
            stream_player_speech(&self.env.stream_transcript, text);
        }
    }

    fn say_event(&mut self, text: &str, interrupt: bool) {
        if text.is_empty() {
            return;
        }
        if self.braille_only && self.supports_braille() {
            // The display is the one place the player reads, so the event
            // voice has nothing to add: the line goes where the menus go.
            // No stop_main: there is no speech in progress to cut, and a
            // display shows one line at a time regardless.
            self.say(text, interrupt);
            return;
        }
        let Some(backend) = self.event_backend.as_mut() else {
            if self.event_pan != 0.0
                && self
                    .backend
                    .as_ref()
                    .is_some_and(|b| b.features().supports_speak_to_memory)
            {
                if let Some(main_backend) = self.backend.as_mut() {
                    if Self::speak_panned(
                        main_backend.as_mut(),
                        &mut self.panned_player,
                        self.event_pan,
                        text,
                        interrupt,
                    ) {
                        stream_player_speech(&self.env.stream_transcript, text);
                        return;
                    }
                }
            }
            if interrupt {
                if let Some(player) = self.panned_player.as_ref() {
                    player.stop();
                }
                self.stop_main();
            }
            self.say(text, false);
            return;
        };
        if self.event_pan != 0.0 && backend.features().supports_speak_to_memory {
            if Self::speak_panned(
                backend.as_mut(),
                &mut self.panned_player,
                self.event_pan,
                text,
                interrupt,
            ) {
                stream_player_speech(&self.env.stream_transcript, text);
                return;
            }
        } else if interrupt {
            if let Some(player) = self.panned_player.as_ref() {
                player.stop();
            }
        }
        // Let the backend perform the interruption as part of the new output
        // call. Calling stop() immediately before output(..., interrupt=True)
        // is redundant and could crash inside Prism's Windows SAPI stop path
        // when urgent events arrived back to back.
        if Self::speak_with_backend(backend.as_mut(), text, interrupt) {
            stream_player_speech(&self.env.stream_transcript, text);
        } else {
            self.event_backend = None;
            if interrupt {
                self.stop_main();
            }
            self.say(text, false);
        }
    }

    // -- runtime re-detection ----------------------------------------------------
    //
    // The backend chosen at startup can die at any time: players switch screen
    // readers mid-session (NVDA to Narrator and back), restart them, or start
    // them after the game. These hooks notice within a few seconds and rebind
    // speech to whatever is running instead of leaving the game mute.

    fn refresh(&mut self) -> bool {
        // Runs the same selection as startup: the environment override first,
        // then the highest-priority backend that is usable right now. When
        // the choice changes, the event voice is re-selected and the player's
        // speech settings are re-applied to the new voice. Returns true when
        // the main voice changed.
        if self.ctx.is_none() {
            return false;
        }
        let old_name = self.backend.as_ref().map(|backend| backend.name());
        let Some(backend) = self.pick_main() else {
            let Some(old_name) = old_name else {
                return false;
            };
            log::warn!("Speech backend {old_name} went away and nothing else can speak");
            self.backend = None;
            self.event_backend = None;
            return true;
        };
        let new_name = backend.name();
        if old_name.as_deref() == Some(new_name.as_str()) {
            // Same main voice as before; just make sure the event voice is
            // alive too (it can die independently, e.g. a SAPI hiccup).
            // A preference naming the main voice shares it on purpose, so
            // there is nothing to re-select on every probe. An event voice
            // that could not be bound is retried each probe: a built-in
            // voice whose device is still opening, or a SAPI hiccup, comes
            // back within one probe.
            let shares_main = self.event_pref.as_deref() == Some(new_name.as_str());
            if self.event_pref.is_some() && self.event_backend.is_none() && !shares_main {
                let pref = self.event_pref.clone();
                self.select_event_backend(pref.as_deref());
                if self.event_backend.is_some() && !self.config.is_empty() {
                    self.reapply_config();
                }
            }
            return false;
        }
        self.backend = Some(backend);
        log::info!(
            "Speech backend switched: {} -> {new_name}",
            old_name.as_deref().unwrap_or("none")
        );
        let pref = self.event_pref.clone();
        self.select_event_backend(pref.as_deref());
        if !self.config.is_empty() {
            self.reapply_config();
        }
        true
    }

    fn poll(&mut self, dt: f64) {
        if self.ctx.is_none() {
            return;
        }
        self.refresh_timer += dt;
        if self.refresh_timer < REFRESH_INTERVAL_S {
            return;
        }
        self.refresh_timer = 0.0;
        self.refresh();
    }

    fn request_refresh(&mut self) {
        // Called when the game window regains focus: switching screen readers
        // happens outside the game, so that is the moment a change most
        // likely just occurred.
        self.refresh_timer = REFRESH_INTERVAL_S;
    }

    fn set_braille_only(&mut self, on: bool) {
        if self.braille_only != on {
            log::info!("Braille-only output {}", if on { "on" } else { "off" });
        }
        self.braille_only = on;
    }

    fn supports_braille(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|backend| backend.features().supports_braille)
    }

    fn say_adjustment_preview(&mut self, setting: &str, text: &str, interrupt: bool) -> bool {
        // If the main screen reader cannot be configured but a separate SAPI
        // or OneCore voice can, preview changes through that configurable
        // voice.
        let Some(feature) = PreviewFeature::for_setting(setting) else {
            return false;
        };
        if text.is_empty() {
            return false;
        }
        if feature == PreviewFeature::EventPan {
            let voice = self.event_backend.as_mut().or(self.backend.as_mut());
            let Some(backend) = voice else {
                return false;
            };
            if !backend.features().supports_speak_to_memory {
                return false;
            }
            if self.event_pan != 0.0
                && Self::speak_panned(
                    backend.as_mut(),
                    &mut self.panned_player,
                    self.event_pan,
                    text,
                    interrupt,
                )
            {
                return true;
            }
            if interrupt {
                if let Some(player) = self.panned_player.as_ref() {
                    player.stop();
                }
            }
            return Self::speak_with_backend(backend.as_mut(), text, interrupt);
        }
        for backend in self.backends_mut() {
            if feature.supported_by(backend.features()) {
                return Self::speak_with_backend(backend.as_mut(), text, interrupt);
            }
        }
        false
    }

    fn stop_main(&mut self) {
        Self::stop_backend(self.backend.as_mut());
    }

    fn stop_event(&mut self) {
        if let Some(player) = self.panned_player.as_ref() {
            player.stop();
        }
        Self::stop_backend(self.event_backend.as_mut());
    }

    fn stop(&mut self) {
        if let Some(player) = self.panned_player.as_ref() {
            player.stop();
        }
        Self::stop_backend(self.backend.as_mut());
        Self::stop_backend(self.event_backend.as_mut());
    }

    fn is_speaking(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|backend| backend.is_speaking().unwrap_or(false))
    }

    fn event_voice_report(&mut self) -> Option<VoiceReport> {
        if self.braille_only && self.supports_braille() {
            // Nothing is spoken; the pacer's estimate paces the display.
            return None;
        }
        if self
            .panned_player
            .as_ref()
            .is_some_and(|player| player.is_speaking())
        {
            return Some(VoiceReport {
                speaking: true,
                age: std::time::Duration::ZERO,
            });
        }
        let voice = self.event_backend.as_ref().or(self.backend.as_ref())?;
        let speaking = voice.speaking_report()?;
        Some(VoiceReport {
            speaking,
            age: std::time::Duration::ZERO,
        })
    }

    fn main_voice_report(&mut self) -> Option<VoiceReport> {
        if self.braille_only && self.supports_braille() {
            return None;
        }
        let speaking = self.backend.as_ref()?.speaking_report()?;
        Some(VoiceReport {
            speaking,
            age: std::time::Duration::ZERO,
        })
    }

    fn shutdown(&mut self) {
        if let Some(player) = self.panned_player.take() {
            player.shutdown();
        }
        self.stop();
        self.backend = None;
        self.event_backend = None;
        self.ctx = None;
    }
}
