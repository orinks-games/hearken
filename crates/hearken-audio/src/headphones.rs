//! Horizontal, listener-relative headphone rendering for a mono source.
//!
//! The filters come from Bill Gardner and Keith Martin's KEMAR measurements,
//! MIT Media Lab, 1994. See headphones/README.md for provenance and method.
//! Separate timing from coloration so moving a source never blends two
//! delayed copies of the same signal.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

const BYPASS: u32 = u32::MAX;
const TAPS: usize = 48;
const RECORD: usize = 2 * (1 + 2 * TAPS);
const KEMAR: &[u8; 37 * RECORD] = include_bytes!("headphones/kemar.bin");
const RATE: f32 = 44_100.0;
const MAX_RATE: f32 = 192_000.0;
// Fits 48 taps at 192 kHz and the largest measured delay plus interpolation.
const HISTORY: usize = 256;
const MASK: usize = HISTORY - 1;

/// The direction of one mono emitter relative to a listener facing forward.
///
/// Put an [insert](crate::Insert::Headphones) on a dedicated bus per moving
/// source, with ordinary pan centered. Cloning this control shares its
/// position. A fresh control bypasses the effect. Music, speech and sounds
/// already recorded in stereo usually belong on their own untouched buses.
#[derive(Clone, Debug)]
pub struct HeadphoneSource(Arc<AtomicU32>);

impl Default for HeadphoneSource {
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(BYPASS)))
    }
}

impl HeadphoneSource {
    /// Degrees clockwise from forward. Right is 90, behind is 180, and
    /// left is -90. Changes glide over 10 ms. Non-finite input bypasses.
    pub fn set_azimuth(&self, degrees: f32) {
        let word = if degrees.is_finite() {
            let angle = degrees.rem_euclid(360.0);
            let signed = if angle > 180.0 { angle - 360.0 } else { angle };
            signed.to_bits()
        } else {
            BYPASS
        };
        self.0.store(word, Ordering::Relaxed);
    }

    /// Return to the original stereo signal without restarting the sound.
    pub fn bypass(&self) {
        self.0.store(BYPASS, Ordering::Relaxed);
    }

    /// The requested azimuth, or none when bypassed.
    pub fn azimuth(&self) -> Option<f32> {
        let word = self.0.load(Ordering::Relaxed);
        (word != BYPASS).then(|| f32::from_bits(word))
    }

    /// Independent processing history for one sound on this bus.
    pub fn processor(&self) -> HeadphoneDsp {
        HeadphoneDsp::new(self.clone())
    }
}

#[derive(Clone)]
struct Response {
    taps: [[f32; 2]; HISTORY],
    // Positive when the left ear is farther away.
    delay: f32,
}

impl Response {
    const ZERO: Self = Self {
        taps: [[0.0; 2]; HISTORY],
        delay: 0.0,
    };

    fn at(degrees: f32, rate: f32) -> Self {
        let position = degrees.abs() / 5.0;
        let index = (position as usize).min(35);
        let fraction = position - index as f32;
        let word = |offset| {
            let read = |row: usize| {
                let i = row * RECORD + 2 * offset;
                i16::from_le_bytes([KEMAR[i], KEMAR[i + 1]]) as f32
            };
            let a = read(index);
            a + (read(index + 1) - a) * fraction
        };
        let mut out = Self::ZERO;
        let flip = usize::from(degrees < 0.0);
        out.delay = (word(0) * 1e-7 * rate).copysign(degrees);
        for i in 0..TAPS {
            // Scatter each tap across its two nearest device samples.
            // This preserves its time and DC gain at non-native rates.
            let t = i as f32 * (rate / RATE);
            let sample = t as usize;
            let part = t - sample as f32;
            for ear in 0..2 {
                let gain = word(1 + i * 2 + (ear ^ flip)) / 16384.0;
                out.taps[sample][ear] += gain * (1.0 - part);
                out.taps[sample + 1][ear] += gain * part;
            }
        }
        out
    }

    fn step_towards(&mut self, target: &Self, scale: f32, count: usize) {
        for (current, next) in self.taps[..count].iter_mut().zip(&target.taps) {
            for ear in 0..2 {
                current[ear] += (next[ear] - current[ear]) * scale;
            }
        }
        self.delay += (target.delay - self.delay) * scale;
    }
}

/// One headphone insert. Processing uses fixed buffers, without allocation
/// or locks on the audio thread. The source control is read once per block.
pub struct HeadphoneDsp {
    source: HeadphoneSource,
    direction: Option<f32>,
    rate: f32,
    current: Response,
    target: Response,
    remaining: u32,
    wet: f32,
    count: usize,
    cursor: usize,
    // Mirroring the input makes the filter's inner loop contiguous.
    mono: [f32; HISTORY * 2],
    delayed: [[f32; 2]; HISTORY],
}

impl HeadphoneDsp {
    fn new(source: HeadphoneSource) -> Self {
        Self {
            source,
            direction: None,
            rate: 0.0,
            current: Response::ZERO,
            target: Response::ZERO,
            remaining: 0,
            wet: 0.0,
            count: 0,
            cursor: 0,
            mono: [0.0; HISTORY * 2],
            delayed: [[0.0; 2]; HISTORY],
        }
    }

    /// Process a block at the device rate. Unsupported rates pass through.
    pub fn process(&mut self, frames: &mut [[f32; 2]], sample_rate: f32) {
        if self.begin(sample_rate) {
            for frame in frames {
                *frame = self.frame(*frame);
            }
        }
    }

    pub(crate) fn begin(&mut self, rate: f32) -> bool {
        if !(8_000.0..=MAX_RATE).contains(&rate) {
            self.rate = 0.0;
            return false;
        }
        let direction = self.source.azimuth();
        if rate != self.rate {
            self.rate = rate;
            self.count = ((TAPS - 1) as f32 * (rate / RATE)) as usize + 2;
            self.clear_history();
            self.remaining = 0;
            self.direction = direction;
            self.wet = if direction.is_some() { 1.0 } else { 0.0 };
            if let Some(angle) = direction {
                self.current = Response::at(angle, rate);
                self.target = self.current.clone();
            }
        } else if direction != self.direction {
            if let Some(angle) = direction {
                self.target = Response::at(angle, rate);
                if self.wet == 0.0 {
                    self.clear_history();
                    self.current = self.target.clone();
                }
            }
            self.direction = direction;
            self.remaining = (rate * 0.010).round() as u32;
        }
        self.direction.is_some() || self.remaining != 0
    }

    fn clear_history(&mut self) {
        self.mono.fill(0.0);
        self.delayed.fill([0.0; 2]);
    }

    pub(crate) fn frame(&mut self, dry: [f32; 2]) -> [f32; 2] {
        if self.remaining > 0 {
            let step = 1.0 / self.remaining as f32;
            let amount = if self.direction.is_some() { 1.0 } else { 0.0 };
            self.wet += (amount - self.wet) * step;
            self.current.step_towards(&self.target, step, self.count);
            self.remaining -= 1;
        }
        if self.wet == 0.0 {
            return dry;
        }

        self.cursor = self.cursor.wrapping_sub(1) & MASK;
        let pos = self.cursor;
        let mono = 0.5 * dry[0] + 0.5 * dry[1];
        self.mono[pos] = mono;
        self.mono[pos + HISTORY] = mono;
        let mut filtered = [0.0; 2];
        for (x, taps) in self.mono[pos..pos + self.count]
            .iter()
            .zip(&self.current.taps)
        {
            filtered[0] += x * taps[0];
            filtered[1] += x * taps[1];
        }
        self.delayed[pos] = filtered;

        // Both ears have one sample of latency, enough for the four
        // interpolation points on the far side to stay in the past.
        let mut out = self.delayed[(pos + 1) & MASK];
        let far = usize::from(self.current.delay < 0.0);
        let delay = self.current.delay.abs();
        let whole = delay as usize;
        let frac = delay - whole as f32;
        let at = |n: usize| self.delayed[(pos + whole + n) & MASK][far];
        // At an exact sample, especially straight ahead or behind, leave
        // the two identical responses bit-for-bit aligned.
        out[far] = if frac == 0.0 {
            at(1)
        } else {
            cubic(at(0), at(1), at(2), at(3), frac)
        };
        for ear in 0..2 {
            out[ear] = (1.0 - self.wet) * dry[ear] + self.wet * out[ear];
        }
        out
    }
}

// Third-order Lagrange interpolation from b to c.
fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let ab = (t - 1.0) * (t - 2.0);
    let cd = t * (t + 1.0);
    (-a * t * ab + 3.0 * b * (t + 1.0) * ab - 3.0 * c * cd * (t - 2.0) + d * cd * (t - 1.0)) / 6.0
}
