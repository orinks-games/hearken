//! A shared dock and clinic. Only confirmed server snapshots move a player.
mod controls;
mod events;

use crate::HelloGame;
use hearken::comms::{LiveSession, TransmitMode};
use hearken::rooms::live::{LiveCommand, LiveEvent, LiveModeration, LivePlayer};
use hearken::{Ctx, InputEvent, Key, State, UiSound};
use serde_json::Value;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Instant};

type Context = Ctx<HelloGame>;

pub fn join(ctx: &mut Context) {
    if !ctx.online.is_connected() || ctx.online.is_guest() {
        ctx.push(hearken::screens::OnlineAccountScreen::for_activity(
            "Harbor relay",
        ));
        return;
    }
    match ctx.online.join_world("harbor") {
        Ok(client) => {
            let mut session = LiveSession::new(client);
            session.set_volume(f32::from(ctx.settings.online.voice_volume()) / 100.);
            let name = ctx.online.player_name().unwrap_or("Driver").to_owned();
            ctx.push(Harbor::new(session, ctx.online.account_generation(), name));
        }
        Err(error) => ctx.say(error.to_string()),
    }
}

enum Draft {
    Chat(String),
    Radio(u8),
}

enum Confirm {
    Block(String),
    Activation(String),
}

struct Harbor {
    session: LiveSession,
    account: u64,
    name: String,
    handle: String,
    state: Value,
    revision: u64,
    pending: Option<String>,
    serial: u64,
    channel: Option<String>,
    frequency: u8,
    players: Vec<LivePlayer>,
    entries: Vec<LiveModeration>,
    selected: Option<String>,
    confirm: Option<(Confirm, Instant)>,
    draft: Rc<RefCell<Option<Draft>>>,
    history: VecDeque<String>,
    read_back: usize,
    status: String,
    focused: bool,
}

impl Harbor {
    fn new(session: LiveSession, account: u64, name: String) -> Self {
        Self {
            session,
            account,
            name,
            handle: String::new(),
            state: Value::Null,
            revision: 0,
            pending: None,
            serial: 0,
            channel: None,
            frequency: 1,
            players: vec![],
            entries: vec![],
            selected: None,
            confirm: None,
            draft: Rc::default(),
            history: VecDeque::new(),
            read_back: 0,
            status: "Connecting to Harbor relay.".into(),
            focused: true,
        }
    }

    fn location(&self) -> String {
        let Some(x) = self.state["x"].as_u64().filter(|v| *v <= 6) else {
            return self.status.clone();
        };
        let place = match x {
            0 => "Dock".into(),
            6 => "Clinic".into(),
            _ => format!(
                "Road. {} steps east to the clinic, {x} west to the dock",
                6 - x
            ),
        };
        let load = if self.state["loaded"] == true {
            "One crate aboard"
        } else {
            "Empty"
        };
        format!("{place}. {load}.")
    }

    fn summary(&self) -> String {
        if self.state.is_null() || !self.session.is_connected() {
            return self.status.clone();
        }
        format!(
            "{}. {} Dock stock {}. Delivered {}. {}. {}. {}.",
            self.name,
            self.location(),
            self.state["dock"],
            self.state["delivered"],
            self.player_count(),
            self.channel_name(),
            self.audio_status()
        )
    }

    fn player_count(&self) -> String {
        match self.players.len() {
            0 => "No other players".into(),
            1 => "1 other player".into(),
            n => format!("{n} other players"),
        }
    }

    fn channel_name(&self) -> String {
        match self.channel.as_deref() {
            Some("public") => "Public channel".into(),
            Some("team") => "Team channel".into(),
            Some("nearby") => "Nearby, within one step".into(),
            Some(s) if s.starts_with("radio-") => format!("Radio channel {}", &s[6..]),
            Some(s) if s.starts_with("dm-") => self
                .players
                .iter()
                .find(|p| p.handle == s[3..])
                .map(|p| format!("Private with {}", p.name))
                .unwrap_or_else(|| "Private channel, player unavailable".into()),
            _ => "Choose a channel before talking".into(),
        }
    }

    fn audio_status(&self) -> String {
        if !self.session.listening() {
            return "Voice off".into();
        }
        let mode = match self.session.mode() {
            TransmitMode::Muted => "Listening, microphone off",
            TransmitMode::PushToTalk => "Push to talk, hold V",
            TransmitMode::VoiceActivation => "Voice activation on",
        };
        let active = if self.session.is_transmitting() {
            "Transmitting. "
        } else {
            ""
        };
        format!(
            "{active}{mode}, volume {:.0} percent",
            self.session.volume() * 100.
        )
    }

    fn suspend(&mut self) {
        self.focused = false;
        self.confirm = None;
        self.session.set_focused(false);
    }

    fn foreground(&mut self) {
        self.focused = true;
        self.session.set_focused(true);
    }

    fn leave_if_changed(&mut self, ctx: &mut Context) -> bool {
        if self.account != ctx.online.account_generation() {
            self.session.disconnect();
            ctx.pop_with("Account changed. Left Harbor relay.");
            return true;
        }
        false
    }
}

impl State<HelloGame> for Harbor {
    fn name(&self) -> &'static str {
        "harbor"
    }

    fn enter(&mut self, ctx: &mut Context) {
        self.foreground();
        ctx.say("Connecting to Harbor relay. Voice is off. F1 for controls. Escape leaves.");
    }

    fn exit(&mut self, _ctx: &mut Context) {
        self.session.disconnect();
    }
    fn cover(&mut self, _ctx: &mut Context) {
        self.suspend();
    }
    fn app_paused(&mut self, _ctx: &mut Context) {
        self.suspend();
    }
    fn app_resumed(&mut self, ctx: &mut Context) {
        self.resume(ctx);
    }

    fn resume(&mut self, ctx: &mut Context) {
        self.foreground();
        ctx.say(self.summary());
    }

    fn resume_quiet(&mut self, _ctx: &mut Context) {
        self.foreground();
    }

    fn handle_input(&mut self, ctx: &mut Context, event: &InputEvent) {
        match event {
            InputEvent::WindowFocusLost => {
                self.suspend();
                return;
            }
            InputEvent::WindowFocusGained => {
                if !self.focused {
                    self.foreground();
                    ctx.say("Harbor relay. Voice off. R for status.");
                }
                return;
            }
            InputEvent::KeyUp { key: Key::V, .. } => {
                if self.session.is_transmitting() && self.session.mode() == TransmitMode::PushToTalk
                {
                    ctx.play_ui(UiSound::Back);
                }
                self.session.set_ptt(false);
                return;
            }
            _ => {}
        }
        if !self.focused || event.is_repeat() {
            return;
        }
        if let Some(key) = event.pressed() {
            if key == Key::Escape {
                self.session.disconnect();
                ctx.pop_with("Left Harbor relay.");
            } else if !self.leave_if_changed(ctx) {
                self.control(ctx, key, event);
            }
        }
    }

    fn update(&mut self, ctx: &mut Context, _dt: f64) {
        if self.leave_if_changed(ctx) {
            return;
        }
        // Always drain before sending a draft: never carry typed text across
        // a reconnect, even if it happened while the edit screen was open.
        let mut lines = Vec::new();
        for _ in 0..128 {
            let Some(event) = self.session.poll() else {
                break;
            };
            self.event(ctx, event, &mut lines);
        }
        self.announce_chat(ctx, lines);
        let draft = self.draft.borrow_mut().take();
        match draft {
            Some(Draft::Chat(text)) if self.channel.is_some() => {
                self.send(ctx, LiveCommand::Chat { text });
            }
            Some(Draft::Radio(n)) => self.tune(ctx, format!("radio-{n}")),
            Some(_) => ctx.say("Message cancelled. Choose a channel first."),
            None => {}
        }
        self.session.pump_audio();
        if let Some(e) = self.session.take_error() {
            ctx.say(format!("Voice problem. {e}"));
        }
    }

    fn lines(&self, _ctx: &Context) -> Vec<String> {
        let mut lines = vec![
            "Harbor relay".into(),
            self.summary(),
            "Left and Right travel. Space transfers cargo. F1 reads controls. Escape leaves."
                .into(),
        ];
        if let Some((_, name)) = self.selection() {
            lines.push(format!("Selected player: {name}"));
        }
        lines.extend(self.history.iter().take(4).cloned());
        lines
    }

    fn help(&self, _ctx: &Context) -> String {
        "Deliver crates from the dock to the clinic. Space or Enter loads or unloads. Right travels east, Left west. R reads status. \
         Home selects public chat, N nearby, Y team. C enters a radio channel from 1 to 40. Page Up and Page Down change channels. \
         T types a message. H reads recent chat, newest first. Up and Down select a player, including anyone you blocked. \
         D selects a direct channel. Both players must select each other. M toggles mute. B twice blocks, B unblocks. \
         L toggles listening. P enables push to talk or silences the microphone. Hold V to speak. A twice enables voice activation. \
         Minus and equals adjust voice volume. Changing channels turns the microphone off. Typing or leaving the window turns voice off. Escape leaves.".into()
    }
}
