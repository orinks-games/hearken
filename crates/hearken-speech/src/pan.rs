//! Stereo-panned PCM playback for event speech synthesized via
//! `speak_to_memory`.
//!
//! Prism's software TTS backends (SAPI, AVSpeech, OneCore, Android TTS) play
//! centered audio when called through `speak()`, and expose no native stereo
//! pan control. When the player sets a non-zero pan for the driving event
//! voice, [`crate::Speech`] renders the utterance through `speak_to_memory`
//! and hands the PCM frames to [`PannedPlayer`], which resamples them to the
//! output device's rate and plays them with stereo panning on a dedicated
//! `cpal` output stream.
//!
//! The stream is opened lazily on the first panned utterance, so players who
//! leave panning at center never open a second output stream.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// How often the output monitor checks stream health.
const CHECK: Duration = Duration::from_millis(250);

/// Wait before each attempt to reopen a lost output device.
const RETRY: Duration = Duration::from_secs(1);

/// Stall checks with no callback before reopening (2 s at [`CHECK`]).
const STALL_CHECKS: u32 = 8;
const MAX_BACKOFF: u32 = 3;

/// Times the game signalled that system audio resumed.
static WAKES: AtomicU64 = AtomicU64::new(0);

/// Signal that the OS returned audio focus (e.g. after an iOS/Android
/// interruption) so a stalled panned-speech stream reopens on the next check.
pub fn wake_output() {
    WAKES.fetch_add(1, Ordering::Relaxed);
}

/// Normalize a pan setting to `-1.0..=1.0`, snapping non-finite values and
/// near-zero magnitudes to `0.0` (center).
pub fn normalize_pan(pan: f64) -> f64 {
    if !pan.is_finite() {
        return 0.0;
    }
    let clamped = pan.clamp(-1.0, 1.0);
    if clamped.abs() < 1e-6 {
        0.0
    } else {
        clamped
    }
}

/// Compute `(left, right)` linear amplitude gains for `pan` in `-1.0..=1.0`.
///
/// Uses a 0 dB center-preserving constant-power balance curve:
/// - `pan = 0.0` -> `(1.0, 1.0)` (matches direct unpanned playback with no
///   level drop when leaving center),
/// - `pan = -1.0` -> `(1.0, 0.0)` (hard left, silent in right ear),
/// - `pan = +1.0` -> `(0.0, 1.0)` (hard right, silent in left ear),
/// - `pan = -0.5` -> `(1.0, 0.7071)` (-3 dB on right).
///
/// Gains never exceed `1.0`, so peak-normalized TTS waveforms cannot clip.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let p = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let left = (1.0 - p.max(0.0)).sqrt();
    let right = (1.0 + p.min(0.0)).sqrt();
    (left, right)
}

/// Downmix interleaved `samples` (`in_channels` at `in_rate` Hz) to mono,
/// linearly resample to `out_rate` Hz, and apply stereo [`pan_gains`].
pub fn mix_to_stereo_frames(
    samples: &[f32],
    in_channels: u32,
    in_rate: u32,
    out_rate: u32,
    pan: f32,
) -> Vec<[f32; 2]> {
    let ch = in_channels as usize;
    if samples.is_empty() || ch == 0 || in_rate == 0 || out_rate == 0 {
        return Vec::new();
    }
    let in_frames = samples.len() / ch;
    if in_frames == 0 {
        return Vec::new();
    }

    let mono: Vec<f32> = if ch == 1 {
        samples[..in_frames].to_vec()
    } else {
        let inv = 1.0 / (ch as f32);
        samples[..in_frames * ch]
            .chunks_exact(ch)
            .map(|frame| frame.iter().copied().sum::<f32>() * inv)
            .collect()
    };

    let (left, right) = pan_gains(pan);
    if in_rate == out_rate {
        return mono.into_iter().map(|s| [s * left, s * right]).collect();
    }

    let out_frames =
        ((in_frames as u64).saturating_mul(out_rate as u64) / (in_rate as u64)).max(1) as usize;
    let step = (in_rate as f64) / (out_rate as f64);
    let last = in_frames - 1;
    let mut out = Vec::with_capacity(out_frames);
    for i in 0..out_frames {
        let pos = (i as f64) * step;
        let idx = (pos as usize).min(last);
        let frac = (pos - idx as f64) as f32;
        let s0 = mono[idx];
        let s1 = mono[(idx + 1).min(last)];
        let s = s0 + (s1 - s0) * frac;
        out.push([s * left, s * right]);
    }
    out
}

struct Shared {
    queue: Mutex<VecDeque<[f32; 2]>>,
    rate: AtomicU32,
    output_ok: AtomicBool,
    quit: AtomicBool,
}

impl Shared {
    fn new(rate: u32, output_ok: bool) -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            rate: AtomicU32::new(rate),
            output_ok: AtomicBool::new(output_ok),
            quit: AtomicBool::new(false),
        }
    }

    fn follow_rate(&self, hz: u32) {
        let queue = self.queue.lock();
        if self.rate.swap(hz, Ordering::AcqRel) != hz {
            if let Ok(mut queue) = queue {
                queue.clear();
            }
        }
    }
}

/// Stereo output player for panned event speech.
pub struct PannedPlayer {
    shared: Arc<Shared>,
    started: bool,
    offline: bool,
}

impl Default for PannedPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl PannedPlayer {
    /// Create a player whose audio device opens lazily on the first panned
    /// utterance.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::new(0, false)),
            started: false,
            offline: false,
        }
    }

    /// Create an offline player at `sample_rate` Hz that stores stereo frames
    /// in its queue without opening a sound device (for tests).
    pub fn offline(sample_rate: u32) -> Self {
        Self {
            shared: Arc::new(Shared::new(sample_rate, true)),
            started: true,
            offline: true,
        }
    }

    /// Ensure the audio device is open, opening it lazily on first use.
    fn ensure_open(&mut self) -> bool {
        if !self.started {
            self.started = true;
            if !self.offline {
                open_output(Arc::clone(&self.shared));
            }
        }
        self.shared.output_ok.load(Ordering::Acquire)
    }

    /// Resample, pan, and enqueue PCM samples for playback.
    ///
    /// Returns `false` if no output device is available so the caller can
    /// fall back to direct unpanned backend playback.
    pub fn enqueue(
        &mut self,
        samples: &[f32],
        in_channels: u32,
        in_rate: u32,
        pan: f32,
        interrupt: bool,
    ) -> bool {
        if !self.ensure_open() {
            return false;
        }
        let out_rate = self.shared.rate.load(Ordering::Acquire);
        if out_rate == 0 {
            return false;
        }
        let frames = mix_to_stereo_frames(samples, in_channels, in_rate, out_rate, pan);
        if let Ok(mut queue) = self.shared.queue.lock() {
            if interrupt {
                queue.clear();
            }
            queue.extend(frames);
            true
        } else {
            false
        }
    }

    /// Immediately discard all queued panned audio.
    pub fn stop(&self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.clear();
        }
    }

    /// Whether panned audio is still queued to play.
    pub fn is_speaking(&self) -> bool {
        self.shared.queue.lock().is_ok_and(|q| !q.is_empty())
    }

    /// Drain all queued frames (for tests using [`Self::offline`]).
    pub fn take_frames(&self) -> Vec<[f32; 2]> {
        self.shared
            .queue
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    /// Signal the output thread to exit and discard queued audio.
    pub fn shutdown(&self) {
        self.shared.quit.store(true, Ordering::Release);
        self.stop();
    }
}

impl Drop for PannedPlayer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Output {
    _stream: cpal::Stream,
    device_id: Option<String>,
    rate: u32,
    lost: Arc<AtomicBool>,
    suspect: Arc<AtomicBool>,
    beats: Arc<AtomicU64>,
}

fn open_output(shared: Arc<Shared>) -> bool {
    let (tx, rx) = mpsc::channel::<bool>();
    let spawned = std::thread::Builder::new()
        .name("speech-pan-output".into())
        .spawn(move || {
            let out = match build(&shared) {
                Ok(out) => {
                    keep(&shared, &out, true);
                    let _ = tx.send(true);
                    out
                }
                Err(err) => {
                    log::warn!(
                        "Panned speech: could not open the sound device, will keep trying ({err})"
                    );
                    let _ = tx.send(false);
                    let Some(out) = reopen(&shared, true) else {
                        return;
                    };
                    out
                }
            };
            run(&shared, out);
        });
    if spawned.is_err() {
        return false;
    }
    rx.recv_timeout(Duration::from_secs(5)).unwrap_or(false)
}

fn run(shared: &Arc<Shared>, mut out: Output) {
    let mut stall = Stall::default();
    let mut wakes = WAKES.load(Ordering::Relaxed);
    while !shared.quit.load(Ordering::Acquire) {
        std::thread::park_timeout(CHECK);
        if crate::output_suspended() {
            continue;
        }
        let lost = out.lost.load(Ordering::Acquire);
        let default_changed = !cfg!(target_os = "macos")
            && out
                .device_id
                .as_deref()
                .zip(default_device_key())
                .is_some_and(|(current, default)| current != default);
        let verdict = stall.next(Event::Check {
            beats: out.beats.load(Ordering::Relaxed),
        });
        if out.suspect.swap(false, Ordering::AcqRel) {
            stall.next(Event::Suspect);
        }
        let woken = WAKES.load(Ordering::Relaxed);
        if woken != wakes {
            wakes = woken;
            stall.next(Event::Woken);
        }
        match verdict {
            Verdict::Keep if !lost && !default_changed => continue,
            Verdict::Resumed => {
                log::info!("Panned speech: sound is playing again");
                if !lost && !default_changed {
                    continue;
                }
            }
            Verdict::Reopen if stall.stalls() == 1 => {
                log::warn!("Panned speech: the sound device stopped taking sound; reopening it");
            }
            Verdict::Keep | Verdict::Reopen => {}
        }
        if default_changed && !lost {
            log::info!("Panned speech: the default sound device changed");
        }
        drop(out);
        shared.output_ok.store(false, Ordering::Release);
        let Some(again) = reopen(shared, stall.stalls() == 0) else {
            return;
        };
        stall.next(Event::Opened);
        out = again;
    }
}

fn reopen(shared: &Arc<Shared>, announce: bool) -> Option<Output> {
    let mut failed = false;
    loop {
        if shared.quit.load(Ordering::Acquire) {
            return None;
        }
        std::thread::sleep(RETRY);
        if crate::output_suspended() {
            continue;
        }
        match build(shared) {
            Ok(out) => {
                if failed {
                    log::info!("Panned speech: sound device reopened");
                }
                keep(shared, &out, announce);
                return Some(out);
            }
            Err(err) => {
                if !failed {
                    log::warn!(
                        "Panned speech: could not open the sound device, will keep trying ({err})"
                    );
                }
                failed = true;
            }
        }
    }
}

fn keep(shared: &Shared, out: &Output, announce: bool) {
    shared.follow_rate(out.rate);
    shared.output_ok.store(true, Ordering::Release);
    if announce {
        log::info!("Panned speech output ready ({} Hz)", out.rate);
    }
}

fn default_output_device() -> Option<cpal::Device> {
    #[cfg(target_os = "macos")]
    crate::detach_coreaudio_run_loop();
    let host = cpal::default_host();
    let default = host.default_output_device()?;
    #[cfg(target_os = "windows")]
    if let Ok(devices) = host.output_devices() {
        if let Ok(default_desc) = default.description() {
            let default_name = default_desc.name();
            let mut matches: Vec<cpal::Device> = devices
                .filter(|device| {
                    device
                        .description()
                        .ok()
                        .is_some_and(|desc| desc.name() == default_name)
                })
                .collect();
            if matches.len() == 1 {
                return matches.pop();
            }
            if matches.len() > 1 {
                if let Ok(default_id) = default.id() {
                    if let Some(found) = matches
                        .into_iter()
                        .find(|device| device.id().ok().as_ref() == Some(&default_id))
                    {
                        return Some(found);
                    }
                }
            }
        }
    }
    Some(default)
}

fn device_key(device: &cpal::Device) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        device
            .description()
            .ok()
            .map(|desc| desc.name().to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        device.id().ok().map(|id| id.to_string())
    }
}

fn default_device_key() -> Option<String> {
    #[cfg(target_os = "macos")]
    crate::detach_coreaudio_run_loop();
    let device = cpal::default_host().default_output_device()?;
    device_key(&device)
}

fn build(shared: &Arc<Shared>) -> Result<Output, String> {
    let device = default_output_device().ok_or_else(|| "no sound device".to_string())?;
    let device_id = device_key(&device);
    let config = device
        .default_output_config()
        .map_err(|err| format!("no output format: {err}"))?
        .config();
    let channels = usize::from(config.channels.max(1));
    let rate = config.sample_rate;
    let lost = Arc::new(AtomicBool::new(false));
    let suspect = Arc::new(AtomicBool::new(false));
    let beats = Arc::new(AtomicU64::new(0));
    let callback_shared = Arc::clone(shared);
    let callback_beats = Arc::clone(&beats);
    let error_lost = Arc::clone(&lost);
    let error_suspect = Arc::clone(&suspect);
    let warned = AtomicBool::new(false);
    let built = device.build_output_stream(
        config,
        move |data: &mut [f32], _| {
            callback_beats.fetch_add(1, Ordering::Relaxed);
            let mut queue = callback_shared.queue.lock().ok();
            for frame in data.chunks_mut(channels) {
                let [l, r] = queue
                    .as_mut()
                    .and_then(|q| q.pop_front())
                    .unwrap_or([0.0, 0.0]);
                if channels == 1 {
                    frame[0] = 0.5 * (l + r);
                } else {
                    frame[0] = l;
                    frame[1] = r;
                    for extra in &mut frame[2..] {
                        *extra = 0.0;
                    }
                }
            }
            if crate::output_suspended() {
                data.fill(0.0);
            }
        },
        move |err| match err.kind() {
            cpal::ErrorKind::Xrun
            | cpal::ErrorKind::RealtimeDenied
            | cpal::ErrorKind::DeviceChanged => {
                log::debug!("Panned speech: stream error ({err})");
            }
            cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
                error_lost.store(true, Ordering::Release);
                if !warned.swap(true, Ordering::AcqRel) {
                    log::warn!("Panned speech: the sound device went away ({err})");
                }
            }
            _ => {
                error_suspect.store(true, Ordering::Release);
                if !warned.swap(true, Ordering::AcqRel) {
                    log::warn!("Panned speech: the sound device reported an error ({err})");
                }
            }
        },
        None,
    );
    let stream = built
        .and_then(|stream| stream.play().map(|()| stream))
        .map_err(|err| err.to_string())?;
    Ok(Output {
        _stream: stream,
        device_id,
        rate,
        lost,
        suspect,
        beats,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Stall {
    last_beats: u64,
    quiet_checks: u32,
    suspect: bool,
    stalls: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Opened,
    Check { beats: u64 },
    Suspect,
    Woken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Keep,
    Resumed,
    Reopen,
}

impl Stall {
    fn stalls(&self) -> u32 {
        self.stalls
    }

    fn threshold(&self) -> u32 {
        STALL_CHECKS << self.stalls.min(MAX_BACKOFF)
    }

    fn next(&mut self, event: Event) -> Verdict {
        match event {
            Event::Opened => {
                self.last_beats = 0;
                self.quiet_checks = 0;
                self.suspect = false;
                Verdict::Keep
            }
            Event::Suspect => {
                self.suspect = true;
                Verdict::Keep
            }
            Event::Woken => {
                self.stalls = 0;
                self.quiet_checks = STALL_CHECKS.saturating_sub(1);
                Verdict::Keep
            }
            Event::Check { beats } => {
                if beats != self.last_beats {
                    let resumed = self.stalls > 0;
                    self.last_beats = beats;
                    self.quiet_checks = 0;
                    self.suspect = false;
                    self.stalls = 0;
                    return if resumed {
                        Verdict::Resumed
                    } else {
                        Verdict::Keep
                    };
                }
                self.quiet_checks = self.quiet_checks.saturating_add(1);
                let overdue = self.quiet_checks >= self.threshold();
                let confirmed = self.suspect && self.stalls == 0;
                if overdue || confirmed {
                    self.quiet_checks = 0;
                    self.suspect = false;
                    self.stalls = self.stalls.saturating_add(1);
                    Verdict::Reopen
                } else {
                    Verdict::Keep
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_gains_center_left_right_and_midpoint() {
        let (l, r) = pan_gains(0.0);
        assert!((l - 1.0).abs() < 1e-6);
        assert!((r - 1.0).abs() < 1e-6);

        let (l, r) = pan_gains(-1.0);
        assert!((l - 1.0).abs() < 1e-6);
        assert!(r.abs() < 1e-6);

        let (l, r) = pan_gains(1.0);
        assert!(l.abs() < 1e-6);
        assert!((r - 1.0).abs() < 1e-6);

        let (l, r) = pan_gains(-0.5);
        assert!((l - 1.0).abs() < 1e-6);
        assert!((r - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);

        let (l, r) = pan_gains(0.5);
        assert!((l - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((r - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pan_gains_clamps_and_handles_non_finite() {
        assert_eq!(pan_gains(-2.5), pan_gains(-1.0));
        assert_eq!(pan_gains(2.5), pan_gains(1.0));
        assert_eq!(pan_gains(f32::NAN), (1.0, 1.0));
        assert_eq!(pan_gains(f32::INFINITY), (1.0, 1.0));
    }

    #[test]
    fn normalize_pan_clamps_and_snaps_near_zero() {
        assert_eq!(normalize_pan(0.0), 0.0);
        assert_eq!(normalize_pan(-0.0), 0.0);
        assert_eq!(normalize_pan(1e-9), 0.0);
        assert_eq!(normalize_pan(f64::NAN), 0.0);
        assert_eq!(normalize_pan(-1.5), -1.0);
        assert_eq!(normalize_pan(1.5), 1.0);
        assert!((normalize_pan(-0.4) - -0.4).abs() < 1e-12);
    }

    #[test]
    fn mix_to_stereo_frames_pans_mono_and_resamples() {
        let mono = vec![0.5_f32; 100];
        let left = mix_to_stereo_frames(&mono, 1, 22_050, 44_100, -1.0);
        assert_eq!(left.len(), 200);
        assert!(left
            .iter()
            .all(|[l, r]| (*l - 0.5).abs() < 1e-5 && r.abs() < 1e-5));

        let right = mix_to_stereo_frames(&mono, 1, 22_050, 22_050, 1.0);
        assert_eq!(right.len(), 100);
        assert!(right
            .iter()
            .all(|[l, r]| l.abs() < 1e-5 && (*r - 0.5).abs() < 1e-5));
    }

    #[test]
    fn mix_to_stereo_frames_downmixes_stereo_input() {
        // Left = 1.0, Right = 0.0 -> mono average 0.5, then panned hard right -> [0.0, 0.5]
        let stereo = vec![1.0_f32, 0.0, 1.0, 0.0];
        let out = mix_to_stereo_frames(&stereo, 2, 16_000, 16_000, 1.0);
        assert_eq!(out.len(), 2);
        assert!(out
            .iter()
            .all(|[l, r]| l.abs() < 1e-5 && (*r - 0.5).abs() < 1e-5));
    }

    #[test]
    fn mix_to_stereo_frames_handles_empty_or_invalid_format() {
        assert!(mix_to_stereo_frames(&[], 1, 16_000, 48_000, 0.5).is_empty());
        assert!(mix_to_stereo_frames(&[0.5], 0, 16_000, 48_000, 0.5).is_empty());
        assert!(mix_to_stereo_frames(&[0.5], 1, 0, 48_000, 0.5).is_empty());
        assert!(mix_to_stereo_frames(&[0.5], 1, 16_000, 0, 0.5).is_empty());
    }

    #[test]
    fn offline_player_queues_interrupts_and_stops() {
        let mut player = PannedPlayer::offline(16_000);
        assert!(!player.is_speaking());

        assert!(player.enqueue(&[0.5, 0.5], 1, 16_000, -1.0, false));
        assert!(player.is_speaking());

        // Non-interrupt appends
        assert!(player.enqueue(&[0.25, 0.25], 1, 16_000, 1.0, false));
        assert_eq!(player.take_frames().len(), 4);
        assert!(!player.is_speaking());

        // Interrupt replaces
        assert!(player.enqueue(&[0.5, 0.5, 0.5], 1, 16_000, -1.0, false));
        assert!(player.enqueue(&[0.25], 1, 16_000, 1.0, true));
        let frames = player.take_frames();
        assert_eq!(frames.len(), 1);
        assert!(frames[0][0].abs() < 1e-5);
        assert!((frames[0][1] - 0.25).abs() < 1e-5);

        // Stop clears
        assert!(player.enqueue(&[0.5, 0.5], 1, 16_000, -0.5, false));
        player.stop();
        assert!(!player.is_speaking());
    }
}
