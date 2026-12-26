//! The pool's side of the acoustic path: which sounds get it, the scene
//! last seen, the room round the listener, and obstacle sense.

use std::sync::Arc;

use hearken_acoustics::{
    estimate_reverb, propagate, Propagation, QueryOptions, ReverbEstimate, Scene, SoundRender,
    BAND_CENTRES_HZ,
};

use super::sense::{ObstacleSense, Sector, FULL_LEVEL, SECTORS};
use super::voice::{speaker_cue, AcousticVoice, Post};
use super::{sense_sectors, to_model, AcousticSettings};
use crate::pool::{Audio, Live, Sound};
use crate::spatial::SpatialConfig;
use crate::types::{Bus, Listener, Vec3};

/// What an acoustic sound's mix carries in place of the plain spatial
/// model's distance gain, pan and low-pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AcousticMix {
    pub gain: f32,
    pub pan: f32,
    pub lowpass_hz: Option<f32>,
}

impl AcousticMix {
    /// For a backend that renders the model itself: the insert does it all.
    const NEUTRAL: AcousticMix = AcousticMix {
        gain: 1.0,
        pan: 0.0,
        lowpass_hz: None,
    };
}

/// What a sound's last query was worked out from, so an unchanged one is
/// not worked out again. The listener's facing is not part of it: a turn
/// only re-renders the last query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AcousticKey {
    pos: Vec3,
    listener: Vec3,
    scene: usize,
    generation: u64,
    /// False when the frame allowance cut the query short, so it runs
    /// again with its full allowance.
    settled: bool,
}

pub(crate) struct AcousticState {
    pub settings: AcousticSettings,
    /// Bumped whenever anything a render depends on changes, beyond the
    /// positions.
    generation: u64,
    scene: Option<Arc<Scene>>,
    room: Option<ReverbEstimate>,
    room_at: Option<(Vec3, usize)>,
    sense: Option<(Arc<ObstacleSense>, Sound)>,
    /// What the obstacle-sense sectors were last worked out from, and
    /// them, so a still listener does not query again.
    sense_at: Option<(Listener, usize, f64)>,
    sectors: [Sector; SECTORS],
    /// The slot the next frame's sound queries start from, so sounds left
    /// over by the frame allowance go first next time.
    cursor: usize,
    /// Shape tests sounds started since the last frame used; they share
    /// the frame allowance with the next frame's queries.
    carry: usize,
    #[cfg(feature = "hrtf")]
    hrtf: HrtfState,
}

#[cfg(feature = "hrtf")]
#[derive(Default)]
struct HrtfState {
    source: super::hrtf::HrtfSource,
    set: Option<super::hrtf::HrtfSet>,
    /// The rate a load failed at, so it is not tried every frame.
    failed_at: Option<u32>,
}

impl AcousticState {
    fn new(settings: AcousticSettings) -> AcousticState {
        AcousticState {
            settings,
            generation: 1,
            scene: None,
            room: None,
            room_at: None,
            sense: None,
            sense_at: None,
            sectors: [Sector::CLEAR; SECTORS],
            cursor: 0,
            carry: 0,
            #[cfg(feature = "hrtf")]
            hrtf: HrtfState::default(),
        }
    }

    pub(crate) fn wants(&self, bus: Bus, pos: Option<Vec3>) -> bool {
        pos.is_some() && self.settings.buses.contains(&bus)
    }

    /// How far the listener moves before the room is estimated again,
    /// checked: a negative or NaN setting would re-estimate every frame or
    /// never.
    fn room_move_m(&self) -> f64 {
        let m = self.settings.room_move_m;
        if m.is_finite() {
            m.clamp(MIN_ROOM_MOVE_M, 1000.0)
        } else {
            AcousticSettings::default().room_move_m
        }
    }

    /// The shape tests one frame's sound queries may make, at least one.
    fn frame_allowance(&self) -> usize {
        self.settings.frame_shape_tests.max(1)
    }

    fn room(&self) -> Option<&ReverbEstimate> {
        if self.settings.room {
            self.room.as_ref()
        } else {
            None
        }
    }

    #[cfg(feature = "hrtf")]
    fn hrtf_set(&self) -> Option<&super::hrtf::HrtfSet> {
        if self.settings.hrtf {
            self.hrtf.set.as_ref()
        } else {
            None
        }
    }
}

/// Least `room_move_m` used, metres.
const MIN_ROOM_MOVE_M: f64 = 0.05;

fn ptr(scene: &Arc<Scene>) -> usize {
    Arc::as_ptr(scene) as usize
}

/// The nearest plain mix to a render, for a backend that cannot run the
/// insert: the gain over the middle bands, the pan, and a low-pass fitted
/// to how much the highs fell.
fn plain_mix(r: &SoundRender, cfg: &SpatialConfig) -> AcousticMix {
    let g = r
        .gains
        .map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let power: f32 = g[1..6].iter().map(|v| v * v).sum::<f32>() / 5.0;
    let mut gain = power.sqrt();
    let (pan, behind) = speaker_cue(r.direction, cfg);
    // The behind cue's broadband part is its lowest band.
    gain *= behind[0];
    let mut lowpass: Option<f32> = None;
    // A second-order low-pass at fc falls as 1 / sqrt(1 + (f / fc)^4).
    let fit = |lo: f32, hi: f32, f: f32| -> Option<f32> {
        if lo <= 0.0 {
            return None;
        }
        let ratio = (hi / lo).clamp(1e-4, 1.0);
        if ratio > 0.95 {
            return None;
        }
        let x = (1.0 / (ratio * ratio) - 1.0).max(1e-9);
        Some((f / x.powf(0.25)).clamp(100.0, 20_000.0))
    };
    let behind_ratio = behind[5] / behind[0].max(1e-6);
    if let Some(hz) = fit(g[2], g[5], BAND_CENTRES_HZ[5] as f32) {
        lowpass = Some(hz);
    }
    if let Some(hz) = fit(1.0, behind_ratio, BAND_CENTRES_HZ[5] as f32) {
        lowpass = Some(lowpass.map_or(hz, |l| l.min(hz)));
    }
    AcousticMix {
        gain,
        pan,
        lowpass_hz: lowpass,
    }
}

/// What [`refresh`] did.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Refresh {
    /// Nothing it depends on moved.
    Fresh,
    /// Only the facing changed: the last query was rendered again.
    Aimed,
    /// Worked out again, with this many shape tests.
    Ran(usize),
    /// Out of date, but no allowance was left to run it.
    Waiting,
}

/// The listener's facing as the render takes it.
fn facing_of(listener: &Listener) -> f64 {
    if listener.facing.is_finite() {
        f64::from(listener.facing)
    } else {
        0.0
    }
}

/// Renders `prop` for `facing` and posts it to the voice.
#[allow(clippy::too_many_arguments)]
fn show(
    voice: &mut AcousticVoice,
    mix: &mut Option<AcousticMix>,
    prop: &Propagation,
    facing: f64,
    st: &AcousticState,
    renders: bool,
    spatial: &SpatialConfig,
    glide_s: Option<f32>,
) {
    let r = prop.render(facing, st.room());
    #[allow(unused_mut)]
    let mut hrtf = false;
    #[cfg(feature = "hrtf")]
    if let (Some(set), Some(link)) = (st.hrtf_set(), voice.hrtf.as_mut()) {
        link.aim(set, r.direction);
        hrtf = true;
    }
    let s = &st.settings;
    let post = Post {
        doppler: s.doppler,
        delay: s.delay,
        reflections: s.reflections,
        reverb: s.room,
        hrtf,
        ramp_ms: s.ramp_ms,
    };
    voice.post(&r, post, spatial, glide_s);
    *mix = Some(if renders {
        AcousticMix::NEUTRAL
    } else {
        plain_mix(&r, spatial)
    });
}

/// Works out `live`'s render again if anything it depends on moved, with
/// at most `budget` shape tests (none when it is 0). A turn alone, or a
/// query that has to wait, re-renders the last query for the new facing.
fn refresh(
    live: &mut Live,
    scene: &Arc<Scene>,
    listener: Listener,
    st: &AcousticState,
    renders: bool,
    spatial: &SpatialConfig,
    budget: usize,
) -> Refresh {
    let Some(pos) = live.pos else {
        return Refresh::Fresh;
    };
    let key = AcousticKey {
        pos,
        listener: listener.pos,
        scene: ptr(scene),
        generation: st.generation,
        settled: true,
    };
    let current = live.acoustic_key == Some(key);
    let Some(voice) = live.acoustic.as_mut() else {
        return Refresh::Fresh;
    };
    let facing = facing_of(&listener);
    if current || budget == 0 {
        let mut aimed = false;
        if let Some((prop, at)) = live.acoustic_prop.as_mut() {
            if *at != facing {
                // Nothing moved for this render, so the delay stays put.
                show(
                    voice,
                    &mut live.acoustic_mix,
                    prop,
                    facing,
                    st,
                    renders,
                    spatial,
                    Some(0.0),
                );
                *at = facing;
                aimed = true;
            }
        }
        return match (current, aimed) {
            (true, false) => Refresh::Fresh,
            (true, true) => Refresh::Aimed,
            (false, _) => Refresh::Waiting,
        };
    }
    // How far the main arrival's delay can move from source and listener
    // motion alone; a bigger change means a new path.
    let glide_s = live.acoustic_key.map(|k| {
        let moved = (pos - k.pos).length() + (listener.pos - k.listener).length();
        moved / scene.speed_of_sound().max(1.0) as f32
    });
    let want = st.settings.query.clamped().max_shape_tests;
    let cap = want.min(budget);
    let query = QueryOptions {
        max_shape_tests: cap,
        ..st.settings.query
    };
    let prop = propagate(scene, to_model(pos), to_model(listener.pos), &query);
    show(
        voice,
        &mut live.acoustic_mix,
        &prop,
        facing,
        st,
        renders,
        spatial,
        glide_s,
    );
    let used = prop.shape_tests;
    live.acoustic_key = Some(AcousticKey {
        settled: cap == want || !prop.truncated,
        ..key
    });
    live.acoustic_prop = Some((prop, facing));
    Refresh::Ran(used)
}

impl Audio {
    /// A stationary listener may already have a room estimate by the time
    /// the device opens. Send it before replaying any live loops.
    pub(crate) fn acoustic_backend_opened(&mut self) {
        if !self.backend.renders_acoustics() {
            return;
        }
        let Some(st) = self.acoustic.as_ref() else {
            return;
        };
        if let (Some(room), Some(scene)) = (st.room(), st.scene.as_ref()) {
            self.backend
                .set_room(Some(&room.render(scene.speed_of_sound())));
        }
        #[cfg(feature = "hrtf")]
        self.load_hrtf(true);
    }

    /// The game stopped supplying a scene. Drop the old geometry and its
    /// ambient voice, retaining the player's settings for the next scene.
    pub(crate) fn leave_acoustic_scene(&mut self) {
        let Some(st) = self.acoustic.as_mut() else {
            return;
        };
        if st.scene.take().is_none() {
            return;
        }
        st.room = None;
        st.room_at = None;
        st.sense_at = None;
        st.cursor = 0;
        st.carry = 0;
        let sense = st.sense.take();
        self.backend.set_room(None);
        if let Some((_, sound)) = sense {
            self.stop(sound, 200);
        }
    }

    /// Turns the acoustic path on with `settings`, or off with `None`.
    ///
    /// On, every positioned sound started from now on a bus in
    /// `settings.buses` carries the acoustic insert, and
    /// [`Audio::update_acoustic`] renders it through the game's scene.
    /// Off, sounds already carrying it go back to the plain spatial model.
    pub fn set_acoustics(&mut self, settings: Option<AcousticSettings>) {
        match settings {
            Some(s) => match &mut self.acoustic {
                Some(st) => {
                    if st.settings != s {
                        st.settings = s;
                        st.generation += 1;
                        st.room_at = None;
                    }
                }
                None => self.acoustic = Some(AcousticState::new(s)),
            },
            None => {
                if let Some(st) = self.acoustic.take() {
                    if let Some((_, sound)) = st.sense {
                        self.stop(sound, 200);
                    }
                }
                self.backend.set_room(None);
                for slot in &mut self.slots {
                    if let Some(live) = slot.live.as_mut() {
                        bypass(live);
                    }
                }
            }
        }
    }

    /// The acoustic settings in force, if the path is on.
    pub fn acoustics(&self) -> Option<&AcousticSettings> {
        self.acoustic.as_ref().map(|st| &st.settings)
    }

    /// The HRTF set headphone rendering uses (the bundled MIT KEMAR one by
    /// default, or a SOFA file from the game). It loads at the backend's
    /// rate the next time it is needed; a file that will not load leaves
    /// sounds panned, with a warning in the log. Sounds already playing keep
    /// what they started with.
    #[cfg(feature = "hrtf")]
    pub fn set_hrtf(&mut self, source: super::hrtf::HrtfSource) {
        let st = self
            .acoustic
            .get_or_insert_with(|| AcousticState::new(AcousticSettings::default()));
        st.hrtf = HrtfState {
            source,
            set: None,
            failed_at: None,
        };
        st.generation += 1;
    }

    /// A voice for a sound about to start, rendered at once when a scene
    /// has been seen.
    pub(crate) fn prepare_acoustic(&mut self, live: &mut Live) {
        let Some(st) = &self.acoustic else {
            return;
        };
        if !st.wants(live.bus, live.pos) {
            return;
        }
        live.acoustic = Some(AcousticVoice::new(st.settings.max_delay_s));
    }

    /// Renders a just-started sound, now that its voice has its processor.
    /// It shares the frame allowance with the other sounds started since
    /// the last frame and with that frame's queries. Once that is spent it
    /// starts on the plain spatial model and is worked out by a later
    /// [`Audio::update_acoustic`].
    pub(crate) fn first_render(&mut self, live: &mut Live) {
        let renders = self.backend.renders_acoustics();
        let (listener, spatial) = (self.listener, self.spatial);
        if let Some(st) = self.acoustic.as_mut() {
            if let Some(scene) = st.scene.clone() {
                let budget = st.frame_allowance().saturating_sub(st.carry);
                if let Refresh::Ran(n) =
                    refresh(live, &scene, listener, st, renders, &spatial, budget)
                {
                    st.carry = st.carry.saturating_add(n);
                }
            }
        }
    }

    /// Renders a sound's last query again, for a voice whose HRTF link
    /// has just been made.
    #[cfg(feature = "hrtf")]
    pub(crate) fn reaim_acoustic(&mut self, live: &mut Live) {
        let renders = self.backend.renders_acoustics();
        let (listener, spatial) = (self.listener, self.spatial);
        let Some(st) = self.acoustic.as_ref() else {
            return;
        };
        if let (Some(voice), Some((prop, at))) =
            (live.acoustic.as_mut(), live.acoustic_prop.as_mut())
        {
            let facing = facing_of(&listener);
            show(
                voice,
                &mut live.acoustic_mix,
                prop,
                facing,
                st,
                renders,
                &spatial,
                Some(0.0),
            );
            *at = facing;
        }
    }

    /// A processor for `voice`, with an HRTF renderer when headphone
    /// rendering is on and loaded.
    pub(crate) fn acoustic_processor(&self, voice: &mut AcousticVoice) -> super::AcousticDsp {
        #[allow(unused_mut)]
        let mut dsp = voice.processor();
        #[cfg(feature = "hrtf")]
        {
            voice.hrtf = None;
            if let Some(set) = self.acoustic.as_ref().and_then(|st| st.hrtf_set()) {
                match set.voice() {
                    Ok((link, h)) => {
                        voice.hrtf = Some(link);
                        dsp.hrtf = Some(h);
                    }
                    Err(e) => log::warn!("audio: no HRTF for a sound ({e})"),
                }
            }
        }
        dsp
    }

    /// Runs one frame through the acoustic model: as [`Audio::update`], but
    /// every positioned sound on an acoustic bus is rendered through
    /// `scene` (its delay, per-band gains, reflections and reverb send),
    /// and other positioned sounds are muffled when `scene` blocks their
    /// line of sight. Turns the path on with default settings if
    /// [`Audio::set_acoustics`] has not.
    ///
    /// Pass the same `Arc` while the scene is unchanged: a sound whose
    /// position, listener position and scene are all as they were is not
    /// worked out again (a turn on the spot only re-renders it). To change the scene, make a new `Arc` (`Arc::make_mut` does,
    /// since the pool holds a clone). The sounds worked out in one frame
    /// share [`AcousticSettings::frame_shape_tests`]; those left over keep
    /// their last render and go first next frame.
    pub fn update_acoustic(&mut self, scene: &Arc<Scene>) {
        self.poll_open();
        self.backend.update();
        if self.acoustic.is_none() {
            self.acoustic = Some(AcousticState::new(AcousticSettings::default()));
        }
        let renders = self.backend.renders_acoustics();
        let listener = self.listener;
        self.update_room(scene, renders);
        #[cfg(feature = "hrtf")]
        self.load_hrtf(renders);

        let spatial = self.spatial;
        let Some(st) = self.acoustic.as_ref() else {
            return;
        };
        let mut freed = Vec::new();
        let mut sends = Vec::new();
        let lis = to_model(listener.pos);
        let mut left = st.frame_allowance().saturating_sub(st.carry);
        let mut waiting = None;
        let n = self.slots.len();
        let start = if st.cursor < n { st.cursor } else { 0 };
        for k in 0..n {
            let i = (start + k) % n;
            let Some(live) = self.slots[i].live.as_mut() else {
                continue;
            };
            if !live.paused && !self.backend.is_playing(live.channel) {
                freed.push(i as u32);
                continue;
            }
            let Some(pos) = live.pos else {
                continue;
            };
            if live.acoustic.is_some() {
                match refresh(live, scene, listener, st, renders, &spatial, left) {
                    Refresh::Ran(used) => left = left.saturating_sub(used),
                    Refresh::Waiting => {
                        waiting.get_or_insert(i);
                    }
                    Refresh::Fresh | Refresh::Aimed => {}
                }
            } else {
                live.acoustic_mix = None;
                live.occluded = !scene.line_of_sight(lis, to_model(pos));
            }
            let gain = crate::pool::bus_gain_of(&self.mixing, live.bus);
            let mix = crate::pool::compute_mix(&listener, &spatial, gain, live);
            if mix != live.sent {
                live.sent = mix;
                sends.push((live.channel, mix));
            }
        }
        for index in freed {
            self.free_slot(index);
        }
        let move_ms = self.fades.move_ms;
        for (channel, mix) in sends {
            self.backend.set_mix(channel, mix, move_ms);
        }
        self.update_sense(scene);
        if let Some(st) = self.acoustic.as_mut() {
            st.scene = Some(scene.clone());
            st.cursor = waiting.unwrap_or(0);
            st.carry = 0;
        }
    }

    /// Estimates the room again when the listener moved far enough or the
    /// scene changed, and hands it to the backend's reverb.
    fn update_room(&mut self, scene: &Arc<Scene>, renders: bool) {
        let pos = self.listener.pos;
        let Some(st) = self.acoustic.as_mut() else {
            return;
        };
        if !st.settings.room {
            if st.room.take().is_some() || st.room_at.take().is_some() {
                st.generation += 1;
                self.backend.set_room(None);
            }
            return;
        }
        let stale = match st.room_at {
            Some((at, p)) => p != ptr(scene) || f64::from((at - pos).length()) > st.room_move_m(),
            None => true,
        };
        if !stale {
            return;
        }
        let room = estimate_reverb(scene, to_model(pos), &st.settings.reverb);
        st.room = Some(room);
        st.room_at = Some((pos, ptr(scene)));
        st.generation += 1;
        if renders {
            self.backend
                .set_room(Some(&room.render(scene.speed_of_sound())));
        }
    }

    #[cfg(feature = "hrtf")]
    fn load_hrtf(&mut self, renders: bool) {
        let rate = self.backend.sample_rate();
        let Some(st) = self.acoustic.as_mut() else {
            return;
        };
        let (true, true, Some(rate)) = (st.settings.hrtf, renders, rate) else {
            return;
        };
        if st
            .hrtf
            .set
            .as_ref()
            .is_some_and(|s| s.sample_rate() == rate)
            || st.hrtf.failed_at == Some(rate)
        {
            return;
        }
        match super::hrtf::HrtfSet::load(&st.hrtf.source, rate) {
            Ok(set) => {
                log::info!("audio: HRTF set loaded at {rate} Hz");
                st.hrtf.set = Some(set);
                st.hrtf.failed_at = None;
            }
            Err(e) => {
                log::warn!("audio: HRTF set not loaded ({e}); sounds stay panned");
                st.hrtf.set = None;
                st.hrtf.failed_at = Some(rate);
            }
        }
        st.generation += 1;
    }

    /// Starts, re-aims or stops the obstacle-sense floor.
    fn update_sense(&mut self, scene: &Arc<Scene>) {
        let listener = self.listener;
        let Some(st) = self.acoustic.as_mut() else {
            return;
        };
        let strength = if st.settings.obstacle_sense.is_finite() {
            st.settings.obstacle_sense.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let radius = st.settings.sense_radius_m;
        let current = st.sense.take();
        if strength == 0.0 {
            st.sense_at = None;
            if let Some((_, sound)) = current {
                self.stop(sound, 200);
            }
            return;
        }
        let sense = match current {
            Some((sense, sound)) if self.is_playing(sound) => {
                self.set_sense(sense.clone(), sound);
                sense
            }
            _ => {
                let sense = ObstacleSense::new();
                let feed: Arc<dyn crate::feed::Feed> = sense.clone();
                let sound = self.start_feed(feed, None, Bus::AMBIENCE);
                self.set_sense(sense.clone(), sound);
                sense
            }
        };
        let Some(st) = self.acoustic.as_mut() else {
            return;
        };
        // Worked out again only when the listener or scene changed.
        let at = (listener, ptr(scene), radius);
        if st.sense_at != Some(at) {
            st.sectors = sense_sectors(scene, listener.pos, listener.facing, radius);
            st.sense_at = Some(at);
        }
        sense.set(&st.sectors, FULL_LEVEL * strength);
    }

    fn set_sense(&mut self, sense: Arc<ObstacleSense>, sound: Sound) {
        if let Some(st) = self.acoustic.as_mut() {
            st.sense = Some((sense, sound));
        }
    }
}

/// Takes `live` off the model: its voice passes the sound through and its
/// mix goes back to the plain spatial model.
pub(crate) fn bypass(live: &mut Live) {
    if let Some(voice) = live.acoustic.as_mut() {
        voice.bypass();
    }
    live.acoustic_mix = None;
    live.acoustic_key = None;
    live.acoustic_prop = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    use hearken_acoustics::BAND_COUNT;

    #[test]
    fn plain_mix_fits_a_lowpass_to_lost_highs() {
        let cfg = SpatialConfig::default();
        let mut r = SoundRender {
            direction: [1.0, 0.0, 0.0],
            ..SoundRender::default()
        };
        r.gains = [0.5; BAND_COUNT];
        let m = plain_mix(&r, &cfg);
        assert!((m.gain - 0.5).abs() < 1e-6);
        assert!((m.pan - 1.0).abs() < 1e-6);
        assert_eq!(m.lowpass_hz, None);
        r.gains = [0.5, 0.5, 0.5, 0.3, 0.1, 0.05, 0.02];
        let m = plain_mix(&r, &cfg);
        let hz = m.lowpass_hz.unwrap();
        assert!((500.0..4000.0).contains(&hz), "{hz}");
        r.gains = [f32::NAN; BAND_COUNT];
        let m = plain_mix(&r, &cfg);
        assert_eq!(m.gain, 0.0);
    }
}
