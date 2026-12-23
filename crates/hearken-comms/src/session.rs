//! One live connection and its optional audio devices. This does not require
//! hearken-app. Games with their own windows can forward the same transitions.
use crate::{DesktopVoice, TransmitMode};
use hearken_rooms::live::{LiveClient, LiveCommand, LiveError, LiveEvent};
mod floor;
use floor::Floor;

/// A radio starts off. Losing focus, covering a screen or disconnecting
/// closes both devices. A channel change always requires fresh consent to
/// transmit. Forward focus events even while no key is held.
pub struct LiveSession {
    client: LiveClient,
    voice: Option<DesktopVoice>,
    volume: f32,
    seq: u32,
    gate: Gate,
    floor: Floor,
    error: Option<String>,
}

#[derive(Default)]
struct Gate {
    focused: bool,
    welcomed: bool,
    tuned: bool,
    numbered: bool,
    mode: TransmitMode,
}

impl Gate {
    fn transition(&mut self, event: &LiveEvent) -> bool {
        match event {
            LiveEvent::Welcome { .. } => {
                self.tuned = !self.welcomed;
                self.welcomed = true;
            }
            LiveEvent::Disconnected { .. } => self.tuned = false,
            LiveEvent::Tuned { channel } => {
                self.numbered = channel.starts_with("radio-");
                self.tuned = true;
            }
            LiveEvent::Error { code, id: None }
                if matches!(code.as_str(), "tune-rejected" | "direct-ended") =>
            {
                self.tuned = false;
            }
            _ => return false,
        }
        self.mode = TransmitMode::Muted;
        true
    }

    fn ready(&self) -> bool {
        self.focused && self.tuned
    }
}

impl LiveSession {
    pub fn new(client: LiveClient) -> Self {
        Self {
            client,
            voice: None,
            volume: 0.8,
            seq: 0,
            gate: Gate::default(),
            floor: Floor::default(),
            error: None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.gate.focused = focused;
        if !focused {
            self.stop_audio();
        }
    }

    /// Open playback only. No capture device is opened by this method.
    pub fn listen(&mut self) -> Result<(), String> {
        if !self.gate.ready() || !self.is_connected() {
            return Err("Join a channel in the foreground first.".into());
        }
        if self.voice.is_none() {
            let mut device = DesktopVoice::open()?;
            device.set_volume(self.volume);
            device.set_focused(true);
            self.voice = Some(device);
        }
        Ok(())
    }

    pub fn listening(&self) -> bool {
        self.voice.is_some()
    }

    fn release(&mut self) {
        if let Some(command) = self.floor.release() {
            // The server also expires a lost release after 1.5 s.
            let _ = self.client.send(command);
        }
    }

    pub fn stop_audio(&mut self) {
        self.release();
        self.gate.mode = TransmitMode::Muted;
        if let Some(mut device) = self.voice.take() {
            device.disconnect();
        }
    }

    pub fn set_mode(&mut self, mode: TransmitMode) -> Result<(), String> {
        self.release();
        if mode != TransmitMode::Muted {
            self.listen()?;
        }
        self.gate.mode = TransmitMode::Muted;
        if let Some(device) = &mut self.voice {
            device.set_mode(mode)?;
            self.gate.mode = mode;
        }
        Ok(())
    }

    pub fn mode(&self) -> TransmitMode {
        self.gate.mode
    }

    pub fn set_ptt(&mut self, down: bool) {
        if !down && self.mode() == TransmitMode::PushToTalk {
            self.release();
        }
        if let Some(device) = &mut self.voice {
            device.set_ptt(down && self.gate.ready());
        }
    }

    pub fn is_transmitting(&self) -> bool {
        (!self.gate.numbered || self.floor.holding())
            && self
                .voice
                .as_ref()
                .is_some_and(DesktopVoice::is_transmitting)
    }

    pub fn set_volume(&mut self, volume: f32) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
            if let Some(device) = &mut self.voice {
                device.set_volume(self.volume);
            }
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    fn silence(&mut self) {
        if let Err(error) = self.set_mode(TransmitMode::Muted) {
            self.stop_audio();
            self.error = Some(error);
        }
        if let Some(device) = &mut self.voice {
            device.reset_receive();
        }
    }

    /// Voice packets are sent only by pump_audio. Use LiveClient directly
    /// for custom audio backends.
    pub fn send(&mut self, command: LiveCommand) -> Result<(), LiveError> {
        if matches!(
            command,
            LiveCommand::Voice { .. } | LiveCommand::Claim { .. } | LiveCommand::Release { .. }
        ) {
            return Err(LiveError::InvalidCommand);
        }
        let tuning = matches!(command, LiveCommand::Tune { .. });
        self.client.send(command)?;
        if tuning {
            self.gate.tuned = false;
            self.silence();
        }
        Ok(())
    }

    /// Drain each tick before pump_audio. Received voice is already routed
    /// to the device when enabled. No microphone is enabled by a server event.
    pub fn poll(&mut self) -> Option<LiveEvent> {
        let event = loop {
            let event = self.client.poll()?;
            if let LiveEvent::Floor { key, status } = &event {
                if !self.floor.reply(*key, *status) {
                    continue;
                }
            }
            break event;
        };
        if self.gate.transition(&event) {
            if matches!(event, LiveEvent::Disconnected { .. }) {
                self.stop_audio();
            } else {
                self.silence();
            }
        }
        match &event {
            LiveEvent::Voice {
                handle, seq, opus, ..
            } if self.gate.ready() => {
                if let Some(device) = &mut self.voice {
                    if let Err(error) = device.receive(handle, *seq, opus) {
                        self.error.get_or_insert(error);
                    }
                }
            }
            LiveEvent::Moderated { .. } => {
                self.release();
                if let Some(device) = &mut self.voice {
                    device.reset_receive();
                }
            }
            _ => {}
        }
        Some(event)
    }

    /// Call once per game frame, even in listen-only mode. Congestion drops
    /// voice packets rather than replaying them later.
    pub fn pump_audio(&mut self) {
        if !self.is_connected() {
            self.stop_audio();
            return;
        }
        if self.voice.is_none() {
            return;
        }
        while let Some(opus) = self.voice.as_mut().and_then(DesktopVoice::poll) {
            if !self.gate.ready() || self.gate.mode == TransmitMode::Muted {
                continue;
            }
            let result = if self.gate.numbered {
                self.floor.capture(opus, |cmd| self.client.send(cmd))
            } else {
                self.send_voice(opus)
            };
            if let Err(e) = result {
                self.error = Some(e.to_string());
                self.stop_audio();
                return;
            }
        }
        if let Some(e) = self.voice.as_mut().and_then(DesktopVoice::take_error) {
            self.error = Some(e);
            self.stop_audio();
            return;
        }
        if !self
            .voice
            .as_ref()
            .is_some_and(DesktopVoice::is_transmitting)
        {
            self.release();
        }
        while let Some(opus) = self.floor.next() {
            if let Err(e) = self.send_voice(opus) {
                self.error = Some(e.to_string());
                self.stop_audio();
                break;
            }
        }
    }

    fn send_voice(&mut self, opus: Vec<u8>) -> Result<(), LiveError> {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        match self.client.send(LiveCommand::Voice { seq, opus }) {
            Err(LiveError::QueueFull) => Ok(()),
            result => result,
        }
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn disconnect(&mut self) {
        self.stop_audio();
        self.client.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ending_a_private_conversation_drops_the_microphone_and_requires_a_new_channel() {
        let mut gate = Gate {
            focused: true,
            welcomed: true,
            tuned: true,
            mode: TransmitMode::VoiceActivation,
            ..Default::default()
        };
        assert!(gate.transition(&LiveEvent::Error {
            code: "direct-ended".into(),
            id: None,
        }));
        assert!(!gate.ready());
        assert_eq!(gate.mode, TransmitMode::Muted);
        gate.transition(&LiveEvent::Tuned {
            channel: "public".into(),
        });
        assert!(gate.ready());
        assert_eq!(gate.mode, TransmitMode::Muted);
    }

    #[test]
    fn reconnect_and_failed_tunes_require_a_new_selection_and_microphone_consent() {
        let mut gate = Gate {
            focused: true,
            ..Default::default()
        };
        let welcome = LiveEvent::Welcome {
            handle: "a".repeat(16),
            players: vec![],
            revision: 0,
            state: Default::default(),
            channel: "public".into(),
        };
        assert!(!gate.ready());
        assert!(gate.transition(&welcome));
        assert!(gate.ready());
        gate.mode = TransmitMode::VoiceActivation;
        gate.transition(&LiveEvent::Disconnected {
            error: LiveError::Network,
            retrying: true,
        });
        assert_eq!(gate.mode, TransmitMode::Muted);
        gate.transition(&welcome);
        assert!(!gate.ready());
        gate.transition(&LiveEvent::Tuned {
            channel: "team".into(),
        });
        assert!(gate.ready());
        assert_eq!(gate.mode, TransmitMode::Muted);
        gate.mode = TransmitMode::PushToTalk;
        gate.transition(&LiveEvent::Error {
            code: "tune-rejected".into(),
            id: None,
        });
        assert!(!gate.ready());
        assert_eq!(gate.mode, TransmitMode::Muted);
    }
}
