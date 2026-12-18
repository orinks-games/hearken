//! 48 kHz mono voice. Call [DesktopVoice::poll] every game tick, including
//! when muted. [Voice] is the device-independent 20 ms interface.
mod codec;
mod desktop;
#[cfg(feature = "live")]
mod session;
use codec::{Decoder, Encoder};
pub use desktop::DesktopVoice;
#[cfg(feature = "live")]
pub use session::LiveSession;
use std::collections::HashMap;

pub const RATE: u32 = 48_000;
pub const SAMPLES: usize = 960;
pub type Frame = [f32; SAMPLES];
const WINDOW: i32 = 12;
const MAX_SPEAKERS: usize = 32;
const ACTIVE_FRAMES: u8 = 13; // Trigger frame and 240 ms of hangover.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransmitMode {
    #[default]
    Muted,
    PushToTalk,
    /// Explicit opt-in. A level gate, not a speech classifier. Use headphones.
    VoiceActivation,
}

struct Speaker {
    decoder: Decoder,
    pending: HashMap<u32, Vec<u8>>,
    next: u32,
    hold: u8,
    missing: u8,
}

impl Speaker {
    fn new(next: u32) -> Result<Self, String> {
        Ok(Self {
            decoder: Decoder::new()?,
            pending: HashMap::new(),
            next,
            hold: 2,
            missing: 0,
        })
    }

    fn insert(&mut self, sequence: u32, packet: &[u8]) -> Result<(), String> {
        let delta = sequence.wrapping_sub(self.next) as i32;
        // PTT silence consumes time but no sequence numbers. A resumed
        // stream may start inside the interval we tentatively concealed.
        // Never rewind into audio that was actually decoded.
        let resumed = self.pending.is_empty() && delta < 0 && delta >= -i32::from(self.missing);
        if resumed || delta >= WINDOW {
            // Drop the backlog after a long gap or producer overrun.
            *self = Self::new(sequence)?;
        } else if delta < 0 {
            if self.hold == 0
                || delta <= -WINDOW
                || self
                    .pending
                    .keys()
                    .any(|s| s.wrapping_sub(sequence) >= WINDOW as u32)
            {
                return Ok(());
            }
            self.next = sequence;
        }
        self.pending
            .entry(sequence)
            .or_insert_with(|| packet.to_vec());
        Ok(())
    }

    fn render(&mut self) -> Result<Option<Frame>, String> {
        if self.hold > 0 {
            self.hold -= 1;
            return Ok(None);
        }
        let packet = self.pending.remove(&self.next);
        if packet.is_some() {
            self.missing = 0;
        } else {
            self.missing += 1;
        }
        self.next = self.next.wrapping_add(1);
        if self.missing > 3 {
            return Ok(None);
        }
        self.decoder.decode(packet.as_deref()).map(Some)
    }
}

/// One channel. Starts muted and unfocused. Drop it on disconnect.
pub struct Voice {
    mode: TransmitMode,
    focused: bool,
    pressed: bool,
    hangover: u8,
    encoder: Option<Encoder>,
    speakers: HashMap<String, Speaker>,
    volume: f32,
    error: Option<String>,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            mode: TransmitMode::Muted,
            focused: false,
            pressed: false,
            hangover: 0,
            encoder: None,
            speakers: HashMap::new(),
            volume: 1.,
            error: None,
        }
    }
}

impl Voice {
    fn stop(&mut self) {
        self.pressed = false;
        self.hangover = 0;
        self.encoder = None;
    }

    pub fn set_mode(&mut self, mode: TransmitMode) {
        if self.mode != mode {
            self.stop();
            self.mode = mode;
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.stop();
        }
    }

    pub fn set_ptt(&mut self, down: bool) {
        if self.focused && self.mode == TransmitMode::PushToTalk {
            self.pressed = down;
            if !down {
                self.stop();
            }
        }
    }

    fn enabled(&self) -> bool {
        self.focused && (self.pressed || self.mode == TransmitMode::VoiceActivation)
    }

    pub fn is_transmitting(&self) -> bool {
        self.enabled() && (self.pressed || self.hangover > 0)
    }

    /// Supply one normalized mono frame. None means send nothing.
    pub fn capture(&mut self, frame: &Frame) -> Result<Option<Vec<u8>>, String> {
        if !self.enabled() {
            return Ok(None);
        }
        if self.mode == TransmitMode::VoiceActivation {
            // About -40 dBFS RMS, with 240 ms release across quiet syllables.
            if frame.iter().map(|x| x * x).sum::<f32>() >= 0.0001 * SAMPLES as f32 {
                self.hangover = ACTIVE_FRAMES;
            } else {
                self.hangover = self.hangover.saturating_sub(1);
            }
            if self.hangover == 0 {
                self.encoder = None;
                return Ok(None);
            }
        }
        if self.encoder.is_none() {
            self.encoder = Some(Encoder::new()?);
        }
        self.encoder.as_mut().unwrap().encode(frame).map(Some)
    }

    /// Sequence numbers increment per speaker per sent packet, wrapping at u32::MAX.
    pub fn receive(&mut self, speaker: &str, sequence: u32, opus: &[u8]) -> Result<(), String> {
        codec::validate(opus)?;
        if speaker.is_empty() || speaker.len() > 256 {
            return Err("Invalid voice speaker".into());
        }
        if self.volume == 0. {
            return Ok(());
        }
        if let Some(source) = self.speakers.get_mut(speaker) {
            return source.insert(sequence, opus);
        }
        if self.speakers.len() >= MAX_SPEAKERS {
            return Err("Too many voice speakers".into());
        }
        let mut source = Speaker::new(sequence)?;
        source.insert(sequence, opus)?;
        self.speakers.insert(speaker.to_owned(), source);
        Ok(())
    }

    /// Render every 20 ms, including ticks without incoming packets.
    pub fn render(&mut self) -> Frame {
        let mut mix = [0.; SAMPLES];
        self.speakers.retain(|_, speaker| {
            match speaker.render() {
                Ok(Some(frame)) => {
                    for (sum, value) in mix.iter_mut().zip(frame) {
                        *sum += value;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    self.error = Some(e);
                    return false;
                }
            }
            speaker.missing <= 3 || !speaker.pending.is_empty()
        });
        for value in &mut mix {
            *value = (*value * self.volume).clamp(-1., 1.);
        }
        mix
    }

    pub fn set_volume(&mut self, gain: f32) {
        self.volume = if gain.is_finite() {
            gain.clamp(0., 1.)
        } else {
            0.
        };
        if self.volume == 0. {
            self.reset_receive();
        }
    }

    pub fn reset_receive(&mut self) {
        self.speakers.clear();
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }
}

#[cfg(test)]
mod tests;
