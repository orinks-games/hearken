//! The pool of positioned sounds: generation-checked handles over a [`Backend`].

use crate::acoustic::state::{bypass, AcousticKey, AcousticMix, AcousticState};
use crate::acoustic::AcousticVoice;
use crate::backend::{Backend, BackendError, Channel, Source};
use crate::clips::{ClipSource, LooseClips};
use crate::feed::Feed;
use crate::silent::SilentBackend;
use crate::spatial::{place, SpatialConfig};
use crate::take::{Recorder, Take, TakeState};
use crate::types::{Bus, Listener, LoopRegion, Mix, Ramps, Start, Vec3};
use crate::voicing::Insert;
use hearken_acoustics::Propagation;
use hearken_synth::{builtin_wav, Params, Recipe, Voice};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// A handle to a sound in the pool. Stale once its slot is reused: lookups
/// compare the slot's generation, so an old handle finds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sound {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl Sound {
    /// A handle that never matches a live sound.
    pub const NONE: Sound = Sound {
        index: u32::MAX,
        generation: 0,
    };
}

/// A snapshot of one live sound, from [`Audio::live`].
#[derive(Clone)]
pub struct LiveSound {
    pub sound: Sound,
    pub key: String,
    pub bus: Bus,
    pub pos: Option<Vec3>,
    pub looping: bool,
    pub paused: bool,
    pub params: Option<Params>,
}

impl std::fmt::Debug for LiveSound {
    // `hearken_synth::Params` does not implement `Debug` (it holds fundsp's
    // `Shared`, which does not either), so this is written by hand instead
    // of derived.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveSound")
            .field("sound", &self.sound)
            .field("key", &self.key)
            .field("bus", &self.bus)
            .field("pos", &self.pos)
            .field("looping", &self.looping)
            .field("paused", &self.paused)
            .field("has_params", &self.params.is_some())
            .finish()
    }
}

/// How long a change ramps before it reaches the backend. Every value is a
/// default a game can change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fades {
    pub bed_ms: u32,
    pub music_ms: u32,
    pub duck_ms: u32,
    pub volume_ms: u32,
    pub move_ms: u32,
}

impl Default for Fades {
    fn default() -> Fades {
        Fades {
            bed_ms: 800,
            music_ms: 500,
            duck_ms: 150,
            volume_ms: 50,
            move_ms: 30,
        }
    }
}

pub(crate) struct Slot {
    pub(crate) generation: u32,
    pub(crate) live: Option<Live>,
}

pub(crate) struct Live {
    pub(crate) key: String,
    pub(crate) channel: Channel,
    pub(crate) bus: Bus,
    pub(crate) pos: Option<Vec3>,
    pub(crate) volume: f32,
    /// The pan of a sound with no position; a positioned sound takes its
    /// pan from where it is instead.
    pub(crate) pan: f32,
    pub(crate) pitch: f32,
    pub(crate) looping: bool,
    /// The region a looping clip repeats, when the game chose one; `None`
    /// repeats the file's own loop points, or the whole file.
    pub(crate) region: Option<LoopRegion>,
    pub(crate) voice: Option<(Recipe, Params)>,
    /// The bytes of a clip the game handed over itself
    /// ([`Audio::play_clip`]), kept so a deferred backend's replay plays the
    /// same clip instead of asking the clip source for it.
    pub(crate) clip: Option<Arc<[u8]>>,
    /// Kept so a deferred backend's replay can hand the new backend the same
    /// feed.
    pub(crate) feed: Option<Arc<dyn Feed>>,
    pub(crate) paused: bool,
    pub(crate) paused_by_all: bool,
    pub(crate) occluded: bool,
    pub(crate) sent: Mix,
    /// The acoustic path's voice, for a positioned sound started while it
    /// was on.
    pub(crate) acoustic: Option<AcousticVoice>,
    /// The mix the acoustic path gives in place of the spatial model's.
    pub(crate) acoustic_mix: Option<AcousticMix>,
    pub(crate) acoustic_key: Option<AcousticKey>,
    /// The last propagation worked out, and the facing it was rendered
    /// for, so a turn re-renders it without a new query.
    pub(crate) acoustic_prop: Option<(Propagation, f64)>,
}

impl Live {
    /// A sound at unity pitch, not yet on a backend: `channel` and `sent` are
    /// filled in once one takes it.
    fn new(key: &str, pos: Option<Vec3>, bus: Bus, looping: bool, volume: f32) -> Live {
        Live {
            key: key.to_string(),
            channel: 0,
            bus,
            pos,
            volume,
            pan: 0.0,
            pitch: 1.0,
            looping,
            region: None,
            voice: None,
            clip: None,
            feed: None,
            paused: false,
            paused_by_all: false,
            occluded: false,
            sent: Mix::UNITY,
            acoustic: None,
            acoustic_mix: None,
            acoustic_key: None,
            acoustic_prop: None,
        }
    }
}

fn slot_ref(slots: &[Slot], sound: Sound) -> Option<&Live> {
    let slot = slots.get(sound.index as usize)?;
    (slot.generation == sound.generation)
        .then_some(slot.live.as_ref())
        .flatten()
}

pub(crate) fn slot_mut(slots: &mut [Slot], sound: Sound) -> Option<&mut Live> {
    let slot = slots.get_mut(sound.index as usize)?;
    if slot.generation != sound.generation {
        return None;
    }
    slot.live.as_mut()
}

/// Every bus's own volume and the duck, folded into one path -- `start`,
/// `resend` and `update` all compute a sound's gain through
/// [`bus_gain_of`], so a positioned sound on a ducked bus never flips
/// between ducked and unducked depending on which of them last touched it.
pub(crate) struct Mixing {
    pub(crate) bus_volumes: HashMap<Bus, f32>,
    /// The insert each sound started on a bus carries.
    pub(crate) inserts: HashMap<Bus, Insert>,
    pub(crate) duck_level: f32,
    pub(crate) duck_buses: HashSet<Bus>,
}

impl Default for Mixing {
    fn default() -> Mixing {
        Mixing {
            bus_volumes: HashMap::new(),
            inserts: HashMap::new(),
            duck_level: 1.0, // 1.0 is no duck
            duck_buses: HashSet::new(),
        }
    }
}

pub(crate) fn bus_gain_of(mixing: &Mixing, bus: Bus) -> f32 {
    let master = *mixing.bus_volumes.get(&Bus::MASTER).unwrap_or(&1.0);
    let mut gain = if bus == Bus::MASTER {
        master
    } else {
        master * *mixing.bus_volumes.get(&bus).unwrap_or(&1.0)
    };
    if mixing.duck_buses.contains(&bus) {
        gain *= mixing.duck_level;
    }
    gain
}

/// Clamps `value` into `min..=max`, or keeps `current` unchanged when
/// `value` is NaN or infinite. A non-finite position or facing already
/// cannot reach a backend (Task 2's `place`); this is the same guarantee for
/// volume, pitch and bus volume, so a bad value from game code cannot poison
/// a sound (or, on `Bus::MASTER`, every sound) and cannot defeat the
/// send-only-on-change check below (`NaN != NaN` always).
pub(crate) fn clamped_or(current: f32, value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        current
    }
}

pub(crate) fn compute_mix(
    listener: &Listener,
    spatial: &SpatialConfig,
    bus_gain: f32,
    live: &Live,
) -> Mix {
    let mut gain = live.volume * bus_gain;
    let (mut pan, mut lowpass_hz, mut relative) = (live.pan, None, None);
    if let Some(pos) = live.pos {
        let p = place(listener, pos, live.occluded, spatial);
        relative = Some(p.relative);
        match live.acoustic_mix {
            Some(a) => {
                gain *= a.gain;
                (pan, lowpass_hz) = (a.pan, a.lowpass_hz);
            }
            None => {
                gain *= p.gain;
                (pan, lowpass_hz) = (p.pan, p.lowpass_hz);
            }
        }
    }
    Mix {
        gain,
        pan,
        pitch: live.pitch,
        lowpass_hz,
        relative,
    }
}

/// Where a [`Start`] begins in its clip: a NaN, infinite or negative offset
/// is the top.
fn offset(start: Start) -> f64 {
    if start.from_s.is_finite() {
        start.from_s.max(0.0)
    } else {
        0.0
    }
}

/// A pool of positioned sounds, buses and live voices over a [`Backend`].
pub struct Audio {
    pub spatial: SpatialConfig,
    pub fades: Fades,
    pub(crate) backend: Box<dyn Backend>,
    clips: Box<dyn ClipSource>,
    pub(crate) slots: Vec<Slot>,
    free: Vec<u32>,
    pub(crate) listener: Listener,
    pub(crate) mixing: Mixing,
    /// The acoustic path, while it is on.
    pub(crate) acoustic: Option<AcousticState>,
    missing: BTreeSet<String>,
    /// Whether a missing or refused clip plays its built-in default.
    fallback: bool,
    pub(crate) bed: Option<(String, Sound)>,
    pub(crate) music: Option<(String, bool, Sound)>,
    pub(crate) opening: Option<Receiver<Result<Box<dyn Backend>, String>>>,
    pub(crate) notice: Option<String>,
    pub(crate) shut_down: bool,
    /// Sounds started, kept only for an agent (`keep_heard`).
    heard: Option<Vec<Heard>>,
    /// Keys whose start is noted for the game (`watch_keys`), and the ones
    /// started since `take_watched`.
    watched: BTreeSet<String>,
    seen: Vec<String>,
    /// A take being recorded (`begin_take`).
    take: Option<Recorder>,
    /// Seconds of frames the app has run, for [`Audio::clock_s`] on a
    /// backend with no clock of its own.
    frame_clock_s: f64,
    /// Fractional frames carried between [`Audio::step_offline`] calls so
    /// lockstep offline rendering never drifts against game time.
    offline_frame_carry: f64,
}

/// A sound that started, as an agent listening to the game hears of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub key: String,
    /// Where it plays, for a positioned sound.
    pub pos: Option<Vec3>,
    pub looping: bool,
}

impl Audio {
    /// A pool over `backend`, loading clips from `clips`.
    pub fn new(backend: Box<dyn Backend>, clips: Box<dyn ClipSource>) -> Audio {
        Audio {
            spatial: SpatialConfig::default(),
            fades: Fades::default(),
            backend,
            clips,
            slots: Vec::new(),
            free: Vec::new(),
            listener: Listener::default(),
            mixing: Mixing::default(),
            acoustic: None,
            missing: BTreeSet::new(),
            fallback: true,
            bed: None,
            music: None,
            opening: None,
            notice: None,
            shut_down: false,
            heard: None,
            watched: BTreeSet::new(),
            seen: Vec::new(),
            take: None,
            frame_clock_s: 0.0,
            offline_frame_carry: 0.0,
        }
    }

    /// A pool that plays nothing and loads no clips.
    pub fn silent() -> Audio {
        Audio::new(
            Box::new(SilentBackend::default()),
            Box::new(LooseClips::none()),
        )
    }

    /// Plays `key` once on `bus`.
    pub fn play(&mut self, key: &str, bus: Bus) -> Sound {
        self.start(key, None, bus, false, None, 1.0)
    }

    /// Plays `key` once on `bus`, positioned at `pos`.
    pub fn play_at(&mut self, key: &str, pos: Vec3, bus: Bus) -> Sound {
        self.start(key, Some(pos), bus, false, None, 1.0)
    }

    /// Starts `key` looping on `bus`, optionally positioned.
    pub fn start_loop(&mut self, key: &str, pos: Option<Vec3>, bus: Bus) -> Sound {
        self.start(key, pos, bus, true, None, 1.0)
    }

    /// Starts `key` looping only `region` of its clip: the clip plays from its
    /// start, repeats the region until [`Audio::release`] or
    /// [`Audio::stop`], and on release plays on through the rest of the
    /// file. Overrides any loop points the file carries; an invalid region
    /// is ignored and the clip loops as [`Audio::start_loop`] would.
    pub fn start_loop_region(
        &mut self,
        key: &str,
        region: LoopRegion,
        pos: Option<Vec3>,
        bus: Bus,
    ) -> Sound {
        let sound = self.start(key, pos, bus, true, None, 1.0);
        self.apply_region(sound, region);
        sound
    }

    /// Sets the region a looping `sound` repeats; an invalid one is ignored
    /// with a warning.
    fn apply_region(&mut self, sound: Sound, region: LoopRegion) {
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        if !region.is_valid() {
            log::warn!("sound {}: ignoring loop region {region:?}", live.key);
            return;
        }
        live.region = Some(region);
        let channel = live.channel;
        self.backend.set_loop_region(channel, region);
        if let Some(take) = self.take.as_mut() {
            take.region_set(sound, region);
        }
    }

    /// Starts a live synth voice from `recipe`, looping until stopped.
    pub fn start_voice(
        &mut self,
        recipe: Recipe,
        params: &[(&'static str, f32)],
        pos: Option<Vec3>,
        bus: Bus,
    ) -> Sound {
        self.start(
            "voice",
            pos,
            bus,
            true,
            Some((recipe, Params::new(params))),
            1.0,
        )
    }

    /// Starts a feed -- audio the backend pulls, such as a radio stream --
    /// looping until stopped, as an ordinary sound: bus volume, the duck,
    /// pause, fades, position and occlusion all apply.
    pub fn start_feed(&mut self, feed: Arc<dyn Feed>, pos: Option<Vec3>, bus: Bus) -> Sound {
        self.start_feed_at_volume(feed, pos, bus, 1.0)
    }

    /// [`start_feed`](Self::start_feed) at a starting `volume` (0..1)
    /// instead of `1.0`: a station that should fade in from silence starts
    /// silent, rather than being turned down after it has started.
    pub fn start_feed_at_volume(
        &mut self,
        feed: Arc<dyn Feed>,
        pos: Option<Vec3>,
        bus: Bus,
        volume: f32,
    ) -> Sound {
        let live = Live {
            feed: Some(feed.clone()),
            ..Live::new("feed", pos, bus, true, volume.clamp(0.0, 1.0))
        };
        self.launch(Source::Feed(feed), live, Start::default())
    }

    /// Starts `key` on `bus` at a given starting `volume`, instead of the
    /// usual `1.0` -- for a bed that should fade in from silence.
    pub(crate) fn start_at_volume(
        &mut self,
        key: &str,
        bus: Bus,
        looping: bool,
        volume: f32,
    ) -> Sound {
        self.start(key, None, bus, looping, None, volume)
    }

    /// Whether `key` has a clip of its own, without playing it or noting it
    /// missing: so a game can play a recording when one is there and fall
    /// back to a live synth voice of its own, not the category default, when
    /// it is not.
    pub fn has_clip(&mut self, key: &str) -> bool {
        self.clips.load(key).is_some()
    }

    /// Whether a clip that is missing, or that the backend refuses (it
    /// will not decode), plays the key's built-in default instead (`true`,
    /// the default). Off, such a sound plays nothing: it is logged the first
    /// time, listed in [`Audio::missing_clips`], and -- unlike with the
    /// default on -- not remembered, so the clip source is asked again next
    /// time and a clip that turns up later (a sound the game generates and
    /// registers as it runs) is heard.
    pub fn set_default_fallback(&mut self, on: bool) {
        self.fallback = on;
    }

    /// `key`'s clip bytes, falling back to its built-in default (and noting
    /// it missing) the same way `start` does -- so a sound replayed on a
    /// newly opened backend gets the same clip it would if started fresh.
    /// `None` when the clip is missing and the fallback is off.
    pub(crate) fn clip_or_default(&mut self, key: &str) -> Option<Arc<[u8]>> {
        // Already known bad (missing, or rejected by the backend last time):
        // go straight to the default without asking the clip source again.
        if self.fallback && self.missing.contains(key) {
            return Some(builtin_wav(key));
        }
        match self.clips.load(key) {
            Some(bytes) => Some(bytes),
            None => {
                self.note_missing(key);
                self.fallback.then(|| builtin_wav(key))
            }
        }
    }

    /// Plays `source` on the backend, falling back to `key`'s built-in
    /// default clip (and noting `key` missing) if the backend refuses it --
    /// unless `source` is already a live voice, which has no clip to fall
    /// back to: retrying would start an unrequested, unstoppable loop
    /// (nobody holds a handle to stop it) named after a key that was never
    /// missing. A feed is the same: it has no clip either. Shared by
    /// `launch` and, for the replay after a deferred backend opens, `open`'s
    /// `swap_backend`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn play_with_fallback(
        &mut self,
        key: &str,
        source: Source,
        looping: bool,
        mix: Mix,
        from_s: f64,
        bus: Bus,
        mut acoustic: Option<&mut AcousticVoice>,
        at_s: Option<f64>,
    ) -> Option<Channel> {
        let is_live = matches!(source, Source::Voice(_) | Source::Feed(_));
        match self.play_on_backend(
            key,
            source,
            looping,
            mix,
            from_s,
            bus,
            acoustic.as_deref_mut(),
            at_s,
        ) {
            Ok(channel) => Some(channel),
            Err(err) => {
                if is_live {
                    log::error!("backend failed to play live source {key:?}: {err}");
                    return None;
                }
                if self.note_missing(key) {
                    log::error!("backend failed to play {key:?}: {err}");
                }
                if !self.fallback {
                    return None;
                }
                match self.play_on_backend(
                    key,
                    Source::Clip(builtin_wav(key)),
                    looping,
                    mix,
                    0.0,
                    bus,
                    acoustic,
                    at_s,
                ) {
                    Ok(channel) => Some(channel),
                    Err(err) => {
                        log::error!("backend failed to play {key:?}'s default too: {err}");
                        None
                    }
                }
            }
        }
    }

    /// A sound with an acoustic voice goes through
    /// [`Backend::play_acoustic`]; one on a bus with an insert through
    /// [`Backend::play_inserted`]; otherwise `from_s` past the top goes
    /// through [`Backend::play_from`], and from the top through
    /// [`Backend::play`], as it always has. A start at a time on the audio
    /// clock goes through [`Backend::play_scheduled`].
    #[allow(clippy::too_many_arguments)]
    fn play_on_backend(
        &mut self,
        key: &str,
        source: Source,
        looping: bool,
        mix: Mix,
        from_s: f64,
        bus: Bus,
        acoustic: Option<&mut AcousticVoice>,
        at_s: Option<f64>,
    ) -> Result<Channel, BackendError> {
        if let Some(voice) = acoustic {
            let dsp = self.acoustic_processor(voice);
            let insert = self.mixing.inserts.get(&bus);
            return self.backend.play_acoustic(
                key,
                source,
                looping,
                mix,
                from_s.max(0.0),
                insert,
                dsp,
                at_s,
            );
        }
        if let Some(at_s) = at_s {
            let insert = self.mixing.inserts.get(&bus);
            return self.backend.play_scheduled(
                key,
                source,
                looping,
                mix,
                from_s.max(0.0),
                insert,
                at_s,
            );
        }
        if let Some(insert) = self.mixing.inserts.get(&bus) {
            self.backend
                .play_inserted(key, source, looping, mix, from_s.max(0.0), insert)
        } else if from_s > 0.0 {
            self.backend.play_from(key, source, looping, mix, from_s)
        } else {
            self.backend.play(key, source, looping, mix)
        }
    }

    fn start(
        &mut self,
        key: &str,
        pos: Option<Vec3>,
        bus: Bus,
        looping: bool,
        voice: Option<(Recipe, Params)>,
        volume: f32,
    ) -> Sound {
        let source = match &voice {
            Some((recipe, params)) => Source::Voice(Voice::with_params(*recipe, params.clone())),
            None => match self.clip_or_default(key) {
                Some(bytes) => Source::Clip(bytes),
                None => return Sound::NONE,
            },
        };

        let live = Live {
            voice,
            ..Live::new(key, pos, bus, looping, volume)
        };
        self.launch(source, live, Start::default())
    }

    /// Starts `key` on `bus` as `start` says: its own volume, pan and pitch
    /// from the first sample, looping or not, a loop region, and an offset
    /// into the clip. The clip comes from the pool's clip source, the same
    /// as [`Audio::play`].
    pub fn start_with(&mut self, key: &str, bus: Bus, start: Start) -> Sound {
        self.start_at_with(key, None, bus, start)
    }

    /// [`Audio::start_with`], positioned at `pos` when given: the pan in
    /// `start` is then ignored and the sound takes its place from where it
    /// is, as [`Audio::play_at`] does.
    pub fn start_at_with(&mut self, key: &str, pos: Option<Vec3>, bus: Bus, start: Start) -> Sound {
        let Some(bytes) = self.clip_or_default(key) else {
            return Sound::NONE;
        };
        self.start_clip(key, bytes, false, pos, bus, start)
    }

    /// Starts each `(key, bus, start)` as [`Audio::start_with`] would, all
    /// on the same sample: layers recorded to play in time (a piece's
    /// stems) stay in time however long each one takes to get ready. The
    /// handles come back in the order given; a key that will not play is
    /// [`Sound::NONE`], as with `start_with`.
    pub fn start_together(&mut self, starts: &[(&str, Bus, Start)]) -> Vec<Sound> {
        self.backend.hold(true);
        let sounds = starts
            .iter()
            .map(|&(key, bus, start)| self.start_with(key, bus, start))
            .collect();
        self.backend.hold(false);
        sounds
    }

    /// Plays clip `bytes` the game found itself (its own packs, a file),
    /// named `key` for logs and [`Audio::live`], as `start` says. The clip
    /// source is not asked. A clip the backend refuses falls back the way a
    /// refused clip from the source does (see
    /// [`Audio::set_default_fallback`]).
    pub fn play_clip(&mut self, key: &str, bytes: Arc<[u8]>, bus: Bus, start: Start) -> Sound {
        self.start_clip(key, bytes, true, None, bus, start)
    }

    /// [`Audio::play_clip`], but a clip the backend refuses (one that will
    /// not decode) is an error, never a default and never silence the
    /// caller cannot see: for a player's own music file, which a playlist
    /// skips when it cannot play.
    pub fn try_play_clip(
        &mut self,
        key: &str,
        bytes: Arc<[u8]>,
        bus: Bus,
        start: Start,
    ) -> Result<Sound, BackendError> {
        let live = self.live_for(key, Some(bytes.clone()), bus, start);
        let mix = self.mix_of(&live);
        let from_s = offset(start);
        let at_s = self.scheduled(start);
        match self.play_on_backend(
            key,
            Source::Clip(bytes),
            live.looping,
            mix,
            from_s,
            bus,
            None,
            at_s,
        ) {
            Ok(channel) => Ok(self.adopt(live, channel, mix, start)),
            Err(err) => {
                if self.note_missing(key) {
                    log::error!("backend failed to play {key:?}: {err}");
                }
                Err(err)
            }
        }
    }

    /// Reads the file at `path` and plays it as [`Audio::try_play_clip`]
    /// does, keyed by its path.
    pub fn try_play_file(
        &mut self,
        path: &std::path::Path,
        bus: Bus,
        start: Start,
    ) -> Result<Sound, PlayError> {
        let bytes: Arc<[u8]> = std::fs::read(path).map_err(PlayError::Read)?.into();
        let key = path.to_string_lossy().into_owned();
        self.try_play_clip(&key, bytes, bus, start)
            .map_err(PlayError::Refused)
    }

    /// The slot-to-be for a clip started as `start` says.
    fn live_for(&self, key: &str, clip: Option<Arc<[u8]>>, bus: Bus, start: Start) -> Live {
        let mut live = Live::new(
            key,
            None,
            bus,
            start.looping,
            clamped_or(1.0, start.volume, 0.0, 1.0),
        );
        live.pan = clamped_or(0.0, start.pan, -1.0, 1.0);
        live.pitch = clamped_or(1.0, start.pitch, 0.05, 4.0);
        live.clip = clip;
        live
    }

    /// Gives a clip the backend took its slot, and its loop region.
    fn adopt(&mut self, mut live: Live, channel: Channel, mix: Mix, start: Start) -> Sound {
        #[cfg(feature = "hrtf")]
        if live.acoustic.as_ref().is_some_and(|v| v.hrtf.is_some()) {
            self.reaim_acoustic(&mut live);
        }
        live.channel = channel;
        live.sent = mix;
        let sound = self.alloc(live);
        let delay_s = self.scheduled(start).map_or(0.0, |at| at - self.clock_s());
        self.note_started(sound, offset(start), delay_s);
        if let (true, Some(region)) = (start.looping, start.region) {
            self.apply_region(sound, region);
        }
        sound
    }

    fn start_clip(
        &mut self,
        key: &str,
        bytes: Arc<[u8]>,
        keep: bool,
        pos: Option<Vec3>,
        bus: Bus,
        start: Start,
    ) -> Sound {
        let mut live = self.live_for(key, keep.then(|| bytes.clone()), bus, start);
        live.pos = pos.filter(|p| p.is_finite());
        self.launch(Source::Clip(bytes), live, start)
    }

    fn launch(&mut self, source: Source, mut live: Live, start: Start) -> Sound {
        // Apply propagation before playback so the first block has the right mix.
        self.prepare_acoustic(&mut live);
        self.first_render(&mut live);
        let mix = self.mix_of(&live);
        let at_s = self.scheduled(start);
        match self.play_with_fallback(
            &live.key,
            source,
            live.looping,
            mix,
            offset(start),
            live.bus,
            live.acoustic.as_mut(),
            at_s,
        ) {
            Some(channel) => self.adopt(live, channel, mix, start),
            None => Sound::NONE,
        }
    }

    /// Stops `sound`, fading over `fade_ms`; the handle is freed at once
    /// since the backend owns the fade.
    pub fn stop(&mut self, sound: Sound, fade_ms: u32) {
        let Some(channel) = slot_ref(&self.slots, sound).map(|live| live.channel) else {
            return;
        };
        if let Some(take) = self.take.as_mut() {
            take.stopped(sound, fade_ms);
        }
        self.backend.stop(channel, fade_ms);
        self.free_slot(sound.index);
    }

    /// Lets a looping `sound` go: a clip leaves its loop and plays on to the
    /// end of its file -- the release a horn or a bell recorded after its
    /// loop region, or after the loop points the file carries -- then ends
    /// by itself; the handle stays valid until it does. A live voice or a
    /// feed, which has no tail, stops over `fade_ms`, as does a clip on a
    /// backend that cannot play one out. A one-shot is left alone.
    pub fn release(&mut self, sound: Sound, fade_ms: u32) {
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        if !live.looping {
            return;
        }
        live.looping = false;
        let channel = live.channel;
        self.backend.release(channel, fade_ms);
        if let Some(take) = self.take.as_mut() {
            take.released(sound, fade_ms);
        }
    }

    /// Pauses `sound`. Clears `paused_by_all`: an explicit pause is the
    /// game's own doing, not `pause_all`'s, so a later `resume_all` must not
    /// touch it. `pause_all` itself restores the flag right after calling
    /// this.
    pub fn pause(&mut self, sound: Sound) {
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        live.paused = true;
        live.paused_by_all = false;
        let channel = live.channel;
        self.backend.pause(channel, true);
        if let Some(take) = self.take.as_mut() {
            take.paused(sound, true);
        }
    }

    /// Resumes a paused `sound`, and clears `paused_by_all` the same way
    /// `pause` does.
    pub fn resume(&mut self, sound: Sound) {
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        live.paused = false;
        live.paused_by_all = false;
        let channel = live.channel;
        self.backend.pause(channel, false);
        if let Some(take) = self.take.as_mut() {
            take.paused(sound, false);
        }
    }

    /// Sets `sound`'s volume, clamped to `0..=1`.
    pub fn set_volume(&mut self, sound: Sound, volume: f32) {
        self.set_volume_over(sound, volume, self.fades.move_ms);
    }

    /// Sets `sound`'s pitch, clamped to `0.05..=4`.
    pub fn set_pitch(&mut self, sound: Sound, pitch: f32) {
        self.set_pitch_over(sound, pitch, self.fades.move_ms);
    }

    /// Sets `sound`'s volume, clamped to `0..=1`, ramping over `ramp_ms`
    /// (`0` is at once). Anything else about the sound that was due to
    /// change moves over the usual `fades.move_ms`.
    pub fn set_volume_over(&mut self, sound: Sound, volume: f32, ramp_ms: u32) {
        if let Some(live) = slot_mut(&mut self.slots, sound) {
            live.volume = clamped_or(live.volume, volume, 0.0, 1.0);
            let value = live.volume;
            if let Some(take) = self.take.as_mut() {
                take.volume(sound, value, ramp_ms);
            }
        }
        let ramps = Ramps {
            gain_ms: ramp_ms,
            ..Ramps::all(self.fades.move_ms)
        };
        self.resend_ramped(sound, ramps);
    }

    /// Sets `sound`'s pitch, clamped to `0.05..=4`, sliding over `ramp_ms`
    /// (`0` is at once).
    pub fn set_pitch_over(&mut self, sound: Sound, pitch: f32, ramp_ms: u32) {
        if let Some(live) = slot_mut(&mut self.slots, sound) {
            live.pitch = clamped_or(live.pitch, pitch, 0.05, 4.0);
            let value = live.pitch;
            if let Some(take) = self.take.as_mut() {
                take.pitch(sound, value, ramp_ms);
            }
        }
        let ramps = Ramps {
            pitch_ms: ramp_ms,
            ..Ramps::all(self.fades.move_ms)
        };
        self.resend_ramped(sound, ramps);
    }

    /// Sets the pan of a `sound` with no position, clamped to `-1..=1`,
    /// over `fades.move_ms`. A positioned sound keeps the pan its position
    /// gives it; this applies if its position is dropped.
    pub fn set_pan(&mut self, sound: Sound, pan: f32) {
        self.set_pan_over(sound, pan, self.fades.move_ms);
    }

    /// [`Audio::set_pan`] over `ramp_ms` (`0` is at once).
    pub fn set_pan_over(&mut self, sound: Sound, pan: f32, ramp_ms: u32) {
        if let Some(live) = slot_mut(&mut self.slots, sound) {
            live.pan = clamped_or(live.pan, pan, -1.0, 1.0);
            let value = live.pan;
            if let Some(take) = self.take.as_mut() {
                take.pan(sound, value, ramp_ms);
            }
        }
        let ramps = Ramps {
            pan_ms: ramp_ms,
            ..Ramps::all(self.fades.move_ms)
        };
        self.resend_ramped(sound, ramps);
    }

    /// How long `sound`'s clip runs, in seconds, when the backend can tell.
    pub fn length_s(&mut self, sound: Sound) -> Option<f64> {
        let channel = slot_ref(&self.slots, sound)?.channel;
        self.backend.length_s(channel)
    }

    /// Moves `sound`, or drops its position entirely.
    pub fn set_position(&mut self, sound: Sound, pos: Option<Vec3>) {
        if let Some(live) = slot_mut(&mut self.slots, sound) {
            live.pos = pos;
            if let Some(take) = self.take.as_mut() {
                take.moved(sound, pos);
            }
        }
        self.resend(sound, self.fades.move_ms);
    }

    /// Sets a named parameter on `sound`'s live voice; `false` if `sound`
    /// has no voice or the name is unknown.
    pub fn set_voice_param(&mut self, sound: Sound, name: &str, value: f32) -> bool {
        slot_ref(&self.slots, sound)
            .and_then(|live| live.voice.as_ref())
            .is_some_and(|(_, params)| params.set(name, value))
    }

    /// Whether `sound` is still alive in the pool.
    pub fn is_playing(&self, sound: Sound) -> bool {
        slot_ref(&self.slots, sound).is_some()
    }

    /// Moves the listener.
    pub fn set_listener(&mut self, pos: Vec3, facing: f32) {
        self.listener = Listener { pos, facing };
        if let Some(take) = self.take.as_mut() {
            take.listener_moved(pos, facing);
        }
    }

    /// The listener's current position and facing.
    pub fn listener(&self) -> Listener {
        self.listener
    }

    /// Sets a bus's volume, clamped to `0..=1`; `Bus::MASTER` scales every
    /// bus.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        let volume = clamped_or(self.bus_volume(bus), volume, 0.0, 1.0);
        self.mixing.bus_volumes.insert(bus, volume);
        let affected = self.live_sounds(|live| bus == Bus::MASTER || live.bus == bus);
        for sound in affected {
            self.resend(sound, self.fades.volume_ms);
        }
    }

    /// Every live sound whose [`Live`] satisfies `pred`, snapshotted as
    /// handles before the caller mutates the pool through them.
    pub(crate) fn live_sounds(&self, pred: impl Fn(&Live) -> bool) -> Vec<Sound> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                let live = slot.live.as_ref()?;
                pred(live).then_some(Sound {
                    index: i as u32,
                    generation: slot.generation,
                })
            })
            .collect()
    }

    /// Gives every sound started on `bus` from now on `insert` (a radio's
    /// cab speakers, say), run on its own track before its mix; `None`
    /// takes it off. Sounds already playing keep what they started with,
    /// so a game sets this before it starts them. The insert is a shared
    /// handle: changing it (its amount, a window) reaches every sound that
    /// carries it at once. A backend that cannot run inserts plays the
    /// sounds as they are.
    pub fn set_bus_insert(&mut self, bus: Bus, insert: Option<Insert>) {
        match insert {
            Some(insert) => self.mixing.inserts.insert(bus, insert),
            None => self.mixing.inserts.remove(&bus),
        };
    }

    /// The insert sounds started on `bus` carry, if any.
    pub fn bus_insert(&self, bus: Bus) -> Option<&Insert> {
        self.mixing.inserts.get(&bus)
    }

    /// A bus's volume; `1.0` until set.
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        *self.mixing.bus_volumes.get(&bus).unwrap_or(&1.0)
    }

    /// Runs one frame: checks whether a deferred backend has opened, reaps
    /// ended channels and re-mixes positioned sounds against the listener
    /// and `occluded`.
    pub fn update(&mut self, occluded: &dyn Fn(Vec3) -> bool) {
        self.leave_acoustic_scene();
        self.poll_open();
        self.backend.update();
        let listener = self.listener;
        let spatial = self.spatial;
        let mixing = &self.mixing;
        let backend = &mut self.backend;
        let mut freed = Vec::new();
        let mut sends: Vec<(Channel, Mix)> = Vec::new();

        for (i, slot) in self.slots.iter_mut().enumerate() {
            let Some(live) = slot.live.as_mut() else {
                continue;
            };
            if !live.paused && !backend.is_playing(live.channel) {
                freed.push(i as u32);
                continue;
            }
            if let Some(pos) = live.pos {
                bypass(live);
                live.occluded = occluded(pos);
                let gain = bus_gain_of(mixing, live.bus);
                let mix = compute_mix(&listener, &spatial, gain, live);
                if mix != live.sent {
                    live.sent = mix;
                    sends.push((live.channel, mix));
                }
            }
        }

        for index in freed {
            self.free_slot(index);
        }
        let move_ms = self.fades.move_ms;
        for (channel, mix) in sends {
            self.backend.set_mix(channel, mix, move_ms);
        }
    }

    /// Every key that has fallen back to its default at least once (or, with
    /// the fallback off, played nothing), sorted.
    pub fn missing_clips(&self) -> Vec<String> {
        self.missing.iter().cloned().collect()
    }

    /// A snapshot of every live sound.
    pub fn live(&self) -> Vec<LiveSound> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                let live = slot.live.as_ref()?;
                Some(LiveSound {
                    sound: Sound {
                        index: i as u32,
                        generation: slot.generation,
                    },
                    key: live.key.clone(),
                    bus: live.bus,
                    pos: live.pos,
                    looping: live.looping,
                    paused: live.paused,
                    params: live.voice.as_ref().map(|(_, params)| params.clone()),
                })
            })
            .collect()
    }

    /// The backend's name.
    pub fn backend_name(&self) -> String {
        self.backend.name()
    }

    fn mix_of(&self, live: &Live) -> Mix {
        compute_mix(&self.listener, &self.spatial, self.bus_gain(live.bus), live)
    }

    fn bus_gain(&self, bus: Bus) -> f32 {
        bus_gain_of(&self.mixing, bus)
    }

    pub(crate) fn resend(&mut self, sound: Sound, ramp_ms: u32) {
        let Some(bus) = slot_ref(&self.slots, sound).map(|live| live.bus) else {
            return;
        };
        let gain = self.bus_gain(bus);
        let listener = self.listener;
        let spatial = self.spatial;
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        let mix = compute_mix(&listener, &spatial, gain, live);
        if mix == live.sent {
            return;
        }
        live.sent = mix;
        let channel = live.channel;
        self.backend.set_mix(channel, mix, ramp_ms);
    }

    /// [`Audio::resend`] with a ramp of its own for each part of the mix.
    fn resend_ramped(&mut self, sound: Sound, ramps: Ramps) {
        let Some(bus) = slot_ref(&self.slots, sound).map(|live| live.bus) else {
            return;
        };
        let gain = self.bus_gain(bus);
        let listener = self.listener;
        let spatial = self.spatial;
        let Some(live) = slot_mut(&mut self.slots, sound) else {
            return;
        };
        let mix = compute_mix(&listener, &spatial, gain, live);
        if mix == live.sent {
            return;
        }
        live.sent = mix;
        let channel = live.channel;
        self.backend.set_mix_ramped(channel, mix, ramps);
    }

    /// Records `key` as missing; returns whether this is the first time.
    fn note_missing(&mut self, key: &str) -> bool {
        let newly_missing = self.missing.insert(key.to_string());
        if newly_missing {
            if self.fallback {
                log::warn!("sound {key} is missing; playing its default");
            } else {
                log::warn!("sound {key} is missing or will not play; playing nothing");
            }
        }
        newly_missing
    }

    /// Starts keeping the key of every sound that starts, for an agent
    /// listening to the game (`take_heard`). Off until asked, so a player's
    /// game keeps nothing.
    pub fn keep_heard(&mut self) {
        self.heard.get_or_insert_with(Vec::new);
    }

    /// The sounds started since the last call. Empty unless `keep_heard`
    /// was called.
    pub fn take_heard(&mut self) -> Vec<Heard> {
        self.heard.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Mixes the next `frames` frames of everything playing, on a backend
    /// with no device ([`crate::KiraBackend::offline`]). `None` on one that
    /// plays to a device.
    pub fn render(&mut self, frames: usize) -> Option<Vec<[f32; 2]>> {
        self.backend.render(frames)
    }

    /// Whether this pool mixes offline ([`Audio::render`]), so time passes
    /// only as frames are rendered, not on the wall clock.
    pub fn is_offline(&self) -> bool {
        self.backend.is_offline()
    }

    /// Advances an offline mixer by `dt` seconds of game time, feeding any
    /// active WAV capture tap while draining the collector buffer. No-op on a
    /// real-time device backend or when `dt <= 0`.
    pub fn step_offline(&mut self, dt: f64) {
        if !self.is_offline() || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let rate = self.backend.sample_rate().unwrap_or(48_000).max(8_000) as f64;
        self.offline_frame_carry += dt * rate;
        let wanted = self.offline_frame_carry.floor() as usize;
        if wanted == 0 {
            return;
        }
        if let Some(rendered) = self.backend.render(wanted) {
            self.offline_frame_carry = (self.offline_frame_carry - rendered.len() as f64).max(0.0);
        }
    }

    /// Notes when any of `keys` starts playing, until the next call
    /// replaces the set: [`Audio::take_watched`] then lists the ones that
    /// started. For a game that unlocks something the first time the
    /// player hears it, such as a soundtrack. An empty set watches nothing.
    pub fn watch_keys(&mut self, keys: impl IntoIterator<Item = String>) {
        self.watched = keys.into_iter().collect();
        self.seen.retain(|k| self.watched.contains(k));
    }

    /// The watched keys that started since the last call, each once.
    pub fn take_watched(&mut self) -> Vec<String> {
        std::mem::take(&mut self.seen)
    }

    /// The music slot's sound ([`Audio::music`]), while it is still
    /// playing: for a screen that holds the game's music where it is
    /// ([`Audio::pause`]) and lets it go on after.
    pub fn music_sound(&self) -> Option<Sound> {
        self.music
            .as_ref()
            .map(|(_, _, sound)| *sound)
            .filter(|sound| self.is_playing(*sound))
    }

    /// Whether `sound` is alive and paused.
    pub fn is_paused(&self, sound: Sound) -> bool {
        slot_ref(&self.slots, sound).is_some_and(|live| live.paused)
    }

    /// Starts writing what the player hears, the final mix, to a WAV file
    /// at `path`, when the backend can record.
    pub fn start_capture(&mut self, path: &std::path::Path) -> Result<(), BackendError> {
        self.backend.start_capture(path)
    }

    /// Stops a recording: its finished file, or why it failed. `None` when
    /// nothing was recording.
    pub fn stop_capture(&mut self) -> Option<Result<std::path::PathBuf, BackendError>> {
        self.backend.stop_capture()
    }

    /// Starts recording a take of every clip started on `buses` from now on
    /// (see [`crate::take`]). A take already recording is dropped.
    pub fn begin_take(&mut self, buses: &[Bus]) {
        self.take = Some(Recorder::new(
            buses,
            self.listener.pos,
            self.listener.facing,
        ));
    }

    /// Holds the take (its clock stops and new sounds go unfollowed) or
    /// lets it run again. Nothing without a take.
    pub fn hold_take(&mut self, held: bool) {
        if let Some(take) = self.take.as_mut() {
            take.hold(held);
        }
    }

    /// Moves the take's clock on by `dt` seconds of play. The app calls it
    /// once a frame; a pool with no take ignores it.
    pub fn advance_take(&mut self, dt: f64) {
        if dt.is_finite() && dt > 0.0 {
            self.frame_clock_s += dt;
        }
        if let Some(take) = self.take.as_mut() {
            take.advance(dt);
        }
    }

    /// Seconds on the audio clock: how much sound the backend has mixed
    /// since it opened, read to the sample, for [`Start::at_s`]. A game
    /// that wants notes on the beat reads it, adds where each note falls,
    /// and hands the notes over a little ahead. A backend with no clock of
    /// its own (the silent one, a test double) counts the frames the app
    /// has run instead ([`Audio::advance_take`]), and starts a scheduled
    /// sound at once.
    pub fn clock_s(&self) -> f64 {
        self.backend.clock_s().unwrap_or(self.frame_clock_s)
    }

    /// `start`'s time on the audio clock, when it is ahead of now; a time
    /// already past (or not a number) starts at once.
    fn scheduled(&self, start: Start) -> Option<f64> {
        let at = start.at_s.filter(|t| t.is_finite())?;
        (at > self.clock_s()).then_some(at)
    }

    /// Ends the take and hands it back, or `None` when nothing was
    /// recording.
    pub fn end_take(&mut self) -> Option<Take> {
        self.take.take().map(|mut take| take.end())
    }

    /// Where the recorder is: [`TakeState::Idle`] with no take.
    pub fn take_state(&self) -> TakeState {
        self.take.as_ref().map_or(TakeState::Idle, |t| t.state())
    }

    /// Recorded seconds so far, 0 with no take.
    pub fn take_seconds(&self) -> f64 {
        self.take.as_ref().map_or(0.0, |t| t.seconds())
    }

    /// Events recorded so far, 0 with no take.
    pub fn take_events(&self) -> usize {
        self.take.as_ref().map_or(0, |t| t.len())
    }

    /// Tells the take about a clip that just took `sound`'s slot. A live
    /// voice or a feed has no clip to perform again, so it is not followed.
    fn note_started(&mut self, sound: Sound, from_s: f64, delay_s: f64) {
        let Some(take) = self.take.as_mut() else {
            return;
        };
        let Some(live) = slot_ref(&self.slots, sound) else {
            return;
        };
        if live.voice.is_some() || live.feed.is_some() {
            return;
        }
        take.started(
            sound,
            live.bus,
            &live.key,
            live.volume,
            live.pan,
            live.pitch,
            live.looping,
            live.region,
            from_s,
            live.pos,
            delay_s,
        );
    }

    fn alloc(&mut self, live: Live) -> Sound {
        if self.watched.contains(&live.key) && !self.seen.contains(&live.key) {
            self.seen.push(live.key.clone());
        }
        if let Some(heard) = &mut self.heard {
            // ponytail: unbounded until taken; an agent drains it every call.
            heard.push(Heard {
                key: live.key.clone(),
                pos: live.pos,
                looping: live.looping,
            });
        }
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.live = Some(live);
            Sound {
                index,
                generation: slot.generation,
            }
        } else {
            let index = self.slots.len() as u32;
            self.slots.push(Slot {
                generation: 0,
                live: Some(live),
            });
            Sound {
                index,
                generation: 0,
            }
        }
    }

    pub(crate) fn free_slot(&mut self, index: u32) {
        let slot = &mut self.slots[index as usize];
        if let Some(take) = self.take.as_mut() {
            take.freed(Sound {
                index,
                generation: slot.generation,
            });
        }
        slot.live = None;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(index);
    }
}

/// Why [`Audio::try_play_file`] played nothing.
#[derive(Debug)]
pub enum PlayError {
    /// The file could not be read.
    Read(std::io::Error),
    /// The backend would not play it: it is not audio it can decode.
    Refused(BackendError),
}

impl std::fmt::Display for PlayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlayError::Read(err) => write!(f, "could not read it ({err})"),
            PlayError::Refused(err) => write!(f, "could not play it ({err})"),
        }
    }
}

impl std::error::Error for PlayError {}
