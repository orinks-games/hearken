use super::{Frame, TransmitMode, Voice, RATE, SAMPLES};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::Instant,
};

// Odd generations allow capture. A new press can never reuse a partial
// frame or samples queued by a previous press.
type Epoch = Arc<AtomicU32>;
type Block = (u32, Frame);
type Input = (Instant, Block);
type Errors = SyncSender<cpal::Error>;

struct Mic {
    _stream: Stream,
    frames: Consumer<Input>,
    errors: Receiver<cpal::Error>,
}

struct Output {
    _stream: Stream,
    frames: Producer<Block>,
    errors: Receiver<cpal::Error>,
}

/// Default CPAL devices. No device discovery is needed to use [Voice] directly.
/// The input device stays open while focused in either active mode, but
/// PTT discards input in the callback until pressed. Focus loss closes input.
pub struct DesktopVoice {
    voice: Voice,
    mic: Option<Mic>,
    output: Option<Output>,
    capture_epoch: Epoch,
    playback_epoch: Epoch,
}

impl DesktopVoice {
    /// Open only the playback device. Call set_focused with actual window focus.
    pub fn open() -> Result<Self, String> {
        let playback_epoch = Epoch::default();
        let output =
            open_output(playback_epoch.clone()).map_err(|e| format!("Voice output: {e}"))?;
        Ok(Self {
            output: Some(output),
            voice: Voice::default(),
            mic: None,
            capture_epoch: Epoch::default(),
            playback_epoch,
        })
    }

    fn invalidate(&mut self) {
        let old = self.capture_epoch.load(Ordering::Acquire);
        let next = (old & !1).wrapping_add(2) | u32::from(self.voice.enabled());
        self.capture_epoch.store(next, Ordering::Release);
        if let Some(mic) = &mut self.mic {
            while mic.frames.pop().is_ok() {}
        }
    }

    fn sync_input(&mut self) -> Result<(), String> {
        self.invalidate();
        if !self.voice.focused || self.voice.mode == TransmitMode::Muted {
            self.mic = None;
        } else if self.mic.is_none() {
            match open_input(self.capture_epoch.clone()) {
                Ok(mic) => self.mic = Some(mic),
                Err(e) => {
                    self.voice.set_mode(TransmitMode::Muted);
                    self.invalidate();
                    return Err(format!("Voice input: {e}"));
                }
            }
        }
        Ok(())
    }

    /// On device failure the mode reverts to Muted.
    pub fn set_mode(&mut self, mode: TransmitMode) -> Result<(), String> {
        if self.output.is_none() {
            return Err("Voice disconnected".into());
        }
        if self.voice.mode != mode {
            self.voice.set_mode(mode);
            self.sync_input()?;
        }
        Ok(())
    }

    pub fn set_focused(&mut self, focused: bool) {
        if self.output.is_some() && self.voice.focused != focused {
            self.voice.set_focused(focused);
            if let Err(e) = self.sync_input() {
                self.voice.error = Some(e);
            }
        }
    }

    /// Forward key transitions, ignoring auto-repeat.
    pub fn set_ptt(&mut self, down: bool) {
        let before = self.voice.enabled();
        self.voice.set_ptt(down);
        if before != self.voice.enabled() {
            self.invalidate();
        }
    }

    pub fn is_transmitting(&self) -> bool {
        self.voice.is_transmitting()
    }

    /// Linear receive gain (0 to 1), independent of capture and game audio.
    pub fn set_volume(&mut self, gain: f32) {
        self.voice.set_volume(gain);
    }

    pub fn receive(&mut self, speaker: &str, sequence: u32, opus: &[u8]) -> Result<(), String> {
        if self.output.is_none() {
            return Err("Voice disconnected".into());
        }
        self.voice.receive(speaker, sequence, opus)
    }

    /// At a channel boundary discard buffered audio in both directions
    /// and require a fresh PTT press. Voice activation stays opted in.
    pub fn reset_receive(&mut self) {
        self.voice.reset_receive();
        self.voice.stop();
        self.invalidate();
        self.playback_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Pump playback and capture every game tick, even while muted.
    /// Send each returned Opus packet and call again until None.
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        let output = self.output.as_mut()?;
        if let Ok(e) = output.errors.try_recv() {
            self.voice.error = Some(format!("Voice output: {e}"));
            if fatal(&e) {
                self.disconnect();
                return None;
            }
        }
        let epoch = self.playback_epoch.load(Ordering::Acquire);
        for _ in 0..output.frames.slots() {
            let _ = output.frames.push((epoch, self.voice.render()));
        }
        let mic = self.mic.as_mut()?;
        if let Ok(e) = mic.errors.try_recv() {
            self.voice.error = Some(format!("Voice input: {e}"));
            if fatal(&e) {
                let _ = self.set_mode(TransmitMode::Muted);
                return None;
            }
        }
        let epoch = self.capture_epoch.load(Ordering::Acquire);
        for _ in 0..mic.frames.slots() {
            let (time, (tag, frame)) = mic.frames.pop().ok()?;
            if tag != epoch || time.elapsed().as_millis() > 120 {
                continue;
            }
            match self.voice.capture(&frame) {
                Ok(Some(packet)) => return Some(packet),
                Ok(None) => {}
                Err(e) => {
                    self.voice.error = Some(e);
                    let _ = self.set_mode(TransmitMode::Muted);
                    return None;
                }
            }
        }
        None
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.voice.take_error()
    }

    /// Terminal. Open a new instance to reconnect.
    pub fn disconnect(&mut self) {
        self.voice.set_mode(TransmitMode::Muted);
        self.voice.set_focused(false);
        self.reset_receive();
        self.mic = None;
        self.output = None;
    }
}

fn fatal(error: &cpal::Error) -> bool {
    !matches!(
        error.kind(),
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
    )
}

macro_rules! build {
    ($device:ident, $config:ident, $builder:ident, $($args:expr),+) => {
        match $config.sample_format() {
            SampleFormat::F32 => $builder::<f32>(&$device, $config.into(), $($args),+),
            SampleFormat::I16 => $builder::<i16>(&$device, $config.into(), $($args),+),
            SampleFormat::U16 => $builder::<u16>(&$device, $config.into(), $($args),+),
            SampleFormat::I32 => $builder::<i32>(&$device, $config.into(), $($args),+),
            SampleFormat::I24 => $builder::<cpal::I24>(&$device, $config.into(), $($args),+),
            other => return Err(format!("Unsupported sample format {other}")),
        }.map_err(|e| e.to_string())?
    }
}

fn open_input(epoch: Epoch) -> Result<Mic, String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No microphone")?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let (tx, frames) = RingBuffer::new(5);
    let (errors_tx, errors) = mpsc::sync_channel(4);
    let stream = build!(device, config, input, epoch, tx, errors_tx);
    stream.play().map_err(|e| e.to_string())?;
    Ok(Mic {
        _stream: stream,
        frames,
        errors,
    })
}

fn open_output(epoch: Epoch) -> Result<Output, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No playback device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let (frames, rx) = RingBuffer::new(2);
    let (errors_tx, errors) = mpsc::sync_channel(4);
    let stream = build!(device, config, output, epoch, rx, errors_tx);
    stream.play().map_err(|e| e.to_string())?;
    Ok(Output {
        _stream: stream,
        frames,
        errors,
    })
}

fn input<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    epoch: Epoch,
    mut tx: Producer<Input>,
    errors: Errors,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate;
    let mut capture = Capture::default();
    device.build_input_stream(
        config,
        move |samples: &[T], _| {
            let tag = epoch.load(Ordering::Acquire);
            if tag & 1 == 0 {
                return;
            }
            for frame in samples.chunks_exact(channels) {
                let mono =
                    frame.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / channels as f32;
                capture.push(tag, mono, rate, &mut tx);
            }
        },
        move |e| {
            let _ = errors.try_send(e);
        },
        None,
    )
}

struct Capture {
    block: Block,
    index: usize,
    phase: u32,
    last: f32,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            block: (0, [0.; SAMPLES]),
            index: 0,
            phase: 0,
            last: 0.,
        }
    }
}

impl Capture {
    fn push(&mut self, tag: u32, value: f32, rate: u32, tx: &mut Producer<Input>) {
        if self.block.0 != tag {
            self.block.0 = tag;
            self.index = 0;
            self.phase = 0;
            self.last = value;
        }
        self.phase += RATE;
        while self.phase >= rate {
            self.phase -= rate;
            self.block.1[self.index] =
                value + (self.last - value) * self.phase as f32 / RATE as f32;
            self.index += 1;
            if self.index == SAMPLES {
                let _ = tx.push((Instant::now(), self.block));
                self.index = 0;
            }
        }
        self.last = value;
    }
}

fn output<T: SizedSample + FromSample<f32> + 'static>(
    device: &Device,
    config: StreamConfig,
    epoch: Epoch,
    rx: Consumer<Block>,
    errors: Errors,
) -> Result<Stream, cpal::Error> {
    let mut render = playback(epoch, rx, config.channels as usize, config.sample_rate);
    device.build_output_stream(
        config,
        move |data: &mut [T], _| render(data),
        move |e| {
            let _ = errors.try_send(e);
        },
        None,
    )
}

fn playback<T: SizedSample + FromSample<f32>>(
    epoch: Epoch,
    mut rx: Consumer<Block>,
    channels: usize,
    rate: u32,
) -> impl FnMut(&mut [T]) {
    let mut block = (0, [0.; SAMPLES]);
    let mut index = SAMPLES;
    let mut phase = 0;
    let mut last = 0.;
    let mut current = 0.;
    move |data: &mut [T]| {
        let tag = epoch.load(Ordering::Acquire);
        if block.0 != tag {
            last = 0.;
            current = 0.;
            index = SAMPLES;
        }
        for frame in data.chunks_exact_mut(channels) {
            phase += RATE;
            while phase >= rate {
                phase -= rate;
                last = current;
                current = 0.;
                while index == SAMPLES {
                    let Ok(next) = rx.pop() else { break };
                    if next.0 == tag {
                        block = next;
                        index = 0;
                    }
                }
                if index < SAMPLES {
                    current = block.1[index];
                    index += 1;
                }
            }
            let value = last + (current - last) * phase as f32 / rate as f32;
            frame.fill(T::from_sample(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_channels_discards_partial_and_queued_playback() {
        let (mut tx, rx) = RingBuffer::new(2);
        let epoch = Epoch::default();
        let mut render = playback(epoch.clone(), rx, 2, 44100);
        tx.push((0, [0.5; SAMPLES])).unwrap();
        tx.push((0, [0.5; SAMPLES])).unwrap();
        let mut stereo = [0f32; 200];
        render(&mut stereo);
        assert_eq!(stereo[2..], [0.5; 198]);
        epoch.store(1, Ordering::Release);
        render(&mut stereo);
        assert_eq!(stereo, [0.; 200]);
        tx.push((1, [-0.5; SAMPLES])).unwrap();
        render(&mut stereo);
        assert_eq!(stereo[2..], [-0.5; 198]);
    }

    #[test]
    fn partial_capture_never_crosses_a_press_and_queue_stays_bounded() {
        let (mut tx, mut rx) = RingBuffer::new(2);
        let mut input = Capture::default();
        for _ in 0..441 {
            input.push(1, -0.5, 44100, &mut tx);
        }
        for _ in 0..881 {
            input.push(3, 0.25, 44100, &mut tx);
        }
        assert!(rx.pop().is_err());
        input.push(3, 0.25, 44100, &mut tx);
        assert_eq!(rx.pop().unwrap().1, (3, [0.25; SAMPLES]));
        for _ in 0..4410 {
            input.push(3, 0.25, 44100, &mut tx);
        }
        assert_eq!(rx.slots(), 2);
    }
}
