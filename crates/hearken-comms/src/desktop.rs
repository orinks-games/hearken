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
    time::{Duration, Instant},
};

// Odd generations allow capture. A new press can never reuse a partial
// frame or samples queued by a previous press.
type Epoch = Arc<AtomicU32>;
type Block = (u32, Frame);
type Input = (Instant, Block);
type Errors = SyncSender<cpal::Error>;

struct Mic {
    _stream: Option<Stream>,
    frames: Consumer<Input>,
    errors: Receiver<cpal::Error>,
}

struct Output {
    _stream: Option<Stream>,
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
    last_activation: Option<Instant>,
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
            last_activation: None,
        })
    }

    fn invalidate(&mut self) {
        self.last_activation = None;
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
        let was_audible = self.voice.volume != 0.;
        self.voice.set_volume(gain);
        if was_audible && self.voice.volume == 0. {
            self.playback_epoch.fetch_add(1, Ordering::AcqRel);
        }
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
        self.poll_at(Instant::now())
    }

    fn poll_at(&mut self, now: Instant) -> Option<Vec<u8>> {
        let output = self.output.as_mut()?;
        if let Some(e) = stream_failure(&output.errors) {
            self.voice.error = Some(format!("Voice output: {e}"));
            self.disconnect();
            return None;
        }
        let epoch = self.playback_epoch.load(Ordering::Acquire);
        for _ in 0..output.frames.slots() {
            let _ = output.frames.push((epoch, self.voice.render()));
        }
        let mic = self.mic.as_mut()?;
        if let Some(e) = stream_failure(&mic.errors) {
            self.voice.error = Some(format!("Voice input: {e}"));
            let _ = self.set_mode(TransmitMode::Muted);
            return None;
        }
        // The level gate releases after 240 ms even when the device
        // stops delivering frames. Do not resume on a stale open gate.
        if self
            .last_activation
            .is_some_and(|last| now.saturating_duration_since(last) > Duration::from_millis(240))
        {
            self.voice.stop();
            self.last_activation = None;
        }
        let epoch = self.capture_epoch.load(Ordering::Acquire);
        for _ in 0..mic.frames.slots() {
            let (time, (tag, frame)) = mic.frames.pop().ok()?;
            if tag != epoch || now.saturating_duration_since(time) > Duration::from_millis(120) {
                continue;
            }
            match self.voice.capture(&frame) {
                Ok(Some(packet)) => {
                    if self.voice.mode == TransmitMode::VoiceActivation
                        && self.voice.hangover == super::ACTIVE_FRAMES
                    {
                        self.last_activation = Some(time);
                    }
                    return Some(packet);
                }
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

// LiveSession stops audio on any reported error. CPAL also sends nonfatal
// warnings, so keep those off the failure channel entirely.
fn stream_failure(errors: &Receiver<cpal::Error>) -> Option<cpal::Error> {
    match errors.try_recv() {
        Ok(error) => Some(error),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => {
            Some(cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable))
        }
    }
}

fn report_failure(errors: &Errors, error: cpal::Error) {
    if fatal(&error) {
        let _ = errors.try_send(error);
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
        _stream: Some(stream),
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
        _stream: Some(stream),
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
            capture.begin_callback(Instant::now());
            for frame in samples.chunks_exact(channels) {
                let mono =
                    frame.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / channels as f32;
                capture.push(tag, mono, rate, &mut tx);
            }
        },
        move |e| {
            report_failure(&errors, e);
        },
        None,
    )
}

struct Capture {
    previous: Option<Instant>,
    block: Block,
    index: usize,
    phase: u32,
    last: f32,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            previous: None,
            block: (0, [0.; SAMPLES]),
            index: 0,
            phase: 0,
            last: 0.,
        }
    }
}

impl Capture {
    fn begin_callback(&mut self, now: Instant) {
        if self
            .previous
            .is_some_and(|last| now.saturating_duration_since(last) > Duration::from_millis(120))
        {
            *self = Self::default();
        }
        self.previous = Some(now);
    }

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
            report_failure(&errors, e);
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
    #[test]
    fn callback_stall_drops_partial_frame() {
        let (mut tx, mut rx) = RingBuffer::new(2);
        let mut capture = Capture::default();
        let now = Instant::now();
        capture.begin_callback(now);
        for _ in 0..480 {
            capture.push(1, 0.8, RATE, &mut tx);
        }
        capture.begin_callback(now + Duration::from_secs(1));
        for _ in 0..960 {
            capture.push(1, -0.2, RATE, &mut tx);
        }
        assert_eq!(rx.pop().unwrap().1 .1, [-0.2; SAMPLES]);
    }

    #[test]
    fn queued_input_and_playback_obey_privacy_and_device_failures() {
        let (mut input, frames) = RingBuffer::new(5);
        let (_input_errors, errors) = mpsc::sync_channel(4);
        let mic = Mic {
            _stream: None,
            frames,
            errors,
        };
        let (frames, output) = RingBuffer::new(2);
        let (output_errors, errors) = mpsc::sync_channel(4);
        let mut desktop = DesktopVoice {
            voice: Voice::default(),
            mic: Some(mic),
            output: Some(Output {
                _stream: None,
                frames,
                errors,
            }),
            capture_epoch: Epoch::default(),
            playback_epoch: Epoch::default(),
            last_activation: None,
        };
        desktop.voice.set_focused(true);
        desktop.voice.set_mode(TransmitMode::PushToTalk);
        desktop.set_ptt(true);
        let now = Instant::now();
        let old = desktop.capture_epoch.load(Ordering::Acquire);
        input.push((now, (old, [0.4; SAMPLES]))).unwrap();
        desktop.set_ptt(false);
        desktop.set_ptt(true);
        let current = desktop.capture_epoch.load(Ordering::Acquire);
        input.push((now, (old, [0.4; SAMPLES]))).unwrap();
        input.push((now, (current, [0.4; SAMPLES]))).unwrap();
        let later = now + Duration::from_millis(121);
        assert!(desktop.poll_at(later).is_none());
        input.push((later, (old, [0.4; SAMPLES]))).unwrap();
        assert!(desktop.poll_at(later).is_none());
        input.push((later, (current, [0.4; SAMPLES]))).unwrap();
        report_failure(&output_errors, cpal::Error::new(cpal::ErrorKind::Xrun));
        report_failure(
            &output_errors,
            cpal::Error::new(cpal::ErrorKind::RealtimeDenied),
        );
        assert!(desktop.poll_at(later).is_some());
        assert!(desktop.take_error().is_none());

        let mut render = playback(desktop.playback_epoch.clone(), output, 1, RATE);
        render(&mut [0f32; SAMPLES * 2]);
        let tag = desktop.playback_epoch.load(Ordering::Acquire);
        desktop
            .output
            .as_mut()
            .unwrap()
            .frames
            .push((tag, [0.3; SAMPLES]))
            .unwrap();
        desktop.set_volume(0.);
        desktop.set_volume(1.);
        let mut samples = [0f32; SAMPLES];
        render(&mut samples);
        assert!(samples.iter().all(|x| *x == 0.));
        assert!(desktop.is_transmitting());
        input.push((later, (current, [0.4; SAMPLES]))).unwrap();
        desktop.set_mode(TransmitMode::VoiceActivation).unwrap();
        let active = desktop.capture_epoch.load(Ordering::Acquire);
        input.push((later, (active, [0.4; SAMPLES]))).unwrap();
        assert!(desktop.poll_at(later).is_some());
        let after_stall = later + Duration::from_secs(1);
        input.push((after_stall, (active, [0.; SAMPLES]))).unwrap();
        assert!(desktop.poll_at(after_stall).is_none());
        assert!(!desktop.is_transmitting());
        input.push((after_stall, (active, [0.4; SAMPLES]))).unwrap();
        desktop.set_mode(TransmitMode::Muted).unwrap();
        assert!(desktop.mic.is_none());
        assert!(desktop.poll_at(later).is_none());
        assert!(!desktop.is_transmitting());

        report_failure(
            &output_errors,
            cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable),
        );
        assert!(desktop.poll_at(later).is_none());
        assert!(desktop.take_error().unwrap().contains("Voice output"));
        assert!(desktop.output.is_none());
        assert!(desktop.set_mode(TransmitMode::PushToTalk).is_err());
    }
}
