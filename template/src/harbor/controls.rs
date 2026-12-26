use super::*;
use hearken::screens::TextEntryScreen;
use serde_json::json;
use std::time::Duration;

impl Harbor {
    pub(super) fn send(&mut self, ctx: &mut Context, command: LiveCommand) -> bool {
        if let Err(e) = self.session.send(command) {
            ctx.play_ui(UiSound::Error);
            ctx.say(e.to_string());
            return false;
        }
        true
    }

    fn act(&mut self, ctx: &mut Context, kind: &str) {
        if self.pending.is_some() {
            ctx.say("Waiting for the last action.");
            return;
        }
        self.serial += 1;
        // One accepted action per revision. Never replay a command on a new connection.
        let id = format!("{}-{}", self.revision, self.serial);
        if self.send(
            ctx,
            LiveCommand::Act {
                id: id.clone(),
                revision: self.revision,
                action: json!({"kind": kind}),
            },
        ) {
            self.pending = Some(id);
        }
    }

    pub(super) fn tune(&mut self, ctx: &mut Context, channel: String) {
        if self.send(ctx, LiveCommand::Tune { channel }) {
            self.confirm = None;
            self.channel = None;
        }
    }

    fn edit(&mut self, ctx: &mut Context, radio: bool) {
        if !radio && self.channel.is_none() {
            ctx.say("Choose a channel first. Home for public.");
            return;
        }
        let draft = self.draft.clone();
        let label = if radio {
            "Radio channel, 1 to 40".to_string()
        } else {
            self.channel_name()
        };
        let heading = if radio {
            "Tune radio"
        } else {
            "Send a message"
        };
        let field = TextEntryScreen::new(heading, &label, move |ctx: &mut Context, raw| {
            let text = raw.trim();
            let value = if radio {
                let Some(n) = text.parse::<u8>().ok().filter(|n| (1..=40).contains(n)) else {
                    ctx.say("Enter a channel from 1 to 40.");
                    return;
                };
                Draft::Radio(n)
            } else {
                if text.is_empty() {
                    ctx.say("Type a message or press Escape to cancel.");
                    return;
                }
                Draft::Chat(text.to_string())
            };
            *draft.borrow_mut() = Some(value);
            ctx.pop_quiet();
        })
        .max_len(if radio { 2 } else { 200 })
        .without_transcript();
        ctx.push(field);
    }

    fn roster(&self) -> Vec<(&str, &str)> {
        let mut roster: Vec<_> = self
            .players
            .iter()
            .map(|p| (p.handle.as_str(), p.name.as_str()))
            .collect();
        for entry in &self.entries {
            if !self.players.iter().any(|p| p.handle == entry.handle) {
                roster.push((&entry.handle, &entry.name));
            }
        }
        roster
    }

    pub(super) fn selection(&self) -> Option<(&str, &str)> {
        let key = self.selected.as_deref()?;
        self.roster().into_iter().find(|(handle, _)| *handle == key)
    }

    fn select(&mut self, ctx: &mut Context, forward: bool) {
        let roster = self.roster();
        if roster.is_empty() {
            ctx.say("No other players or saved mutes.");
            return;
        }
        let count = roster.len();
        let current = roster
            .iter()
            .position(|(handle, _)| Some(*handle) == self.selected.as_deref());
        let index = if forward {
            current.map_or(0, |n| (n + 1) % count)
        } else {
            current.map_or(count - 1, |n| (n + count - 1) % count)
        };
        let (handle, name) = roster[index];
        let mode = self
            .entries
            .iter()
            .find(|e| e.handle == handle)
            .map(|e| e.mode.as_str());
        let relation = match mode {
            Some("block") => "Blocked. B to unblock.",
            Some("mute") => "Muted. M to unmute.",
            _ => "M to mute, B to block, D for direct.",
        };
        let nearby = self.state["nearby"]
            .as_array()
            .is_some_and(|list| list.iter().any(|h| h == handle));
        let place = if nearby { " Nearby." } else { "" };
        ctx.say(format!(
            "{name}, {} of {count}.{place} {relation}",
            index + 1
        ));
        self.selected = Some(handle.into());
    }

    fn player_action(&mut self, ctx: &mut Context, key: Key, confirm: Option<Confirm>) {
        let Some((handle, name)) = self.selection() else {
            ctx.say("Select a player first with Up or Down.");
            return;
        };
        let mode = self
            .entries
            .iter()
            .find(|e| e.handle == handle)
            .map(|e| e.mode.as_str());
        let desired = match (key, mode) {
            (Key::B, Some("block")) | (Key::M, Some("mute")) => "none",
            (_, Some("block")) => {
                ctx.say("Player blocked. B to unblock.");
                return;
            }
            (Key::B, _) => {
                if !matches!(confirm, Some(Confirm::Block(h)) if h == handle) {
                    ctx.say(format!(
                        "Block {name} in this world? Press B again within ten seconds to confirm."
                    ));
                    self.confirm = Some((Confirm::Block(handle.to_string()), Instant::now()));
                    return;
                }
                "block"
            }
            (Key::M, _) => "mute",
            (Key::D, Some("mute")) => {
                ctx.say("Player muted. M to unmute.");
                return;
            }
            _ => {
                self.tune(ctx, format!("dm-{handle}"));
                return;
            }
        };
        self.send(
            ctx,
            LiveCommand::Moderate {
                handle: handle.to_string(),
                mode: desired.into(),
            },
        );
    }

    fn audio(&mut self, ctx: &mut Context, key: Key, confirm: Option<Confirm>) {
        let result = match key {
            Key::L if self.session.listening() => {
                self.session.stop_audio();
                Ok(())
            }
            Key::L => self.session.listen(),
            Key::P | Key::A if self.session.mode() != TransmitMode::Muted => {
                self.session.set_mode(TransmitMode::Muted)
            }
            Key::P => self.session.set_mode(TransmitMode::PushToTalk),
            Key::A => {
                let Some(channel) = self
                    .channel
                    .as_ref()
                    .filter(|_| self.session.is_connected())
                else {
                    ctx.say("Wait for a confirmed channel before enabling voice activation.");
                    return;
                };
                if !matches!(confirm, Some(Confirm::Activation(ref target)) if target == channel) {
                    ctx.say(format!("{}. Voice activation sends microphone sound automatically, including background speech. Use headphones. Press A again within ten seconds to enable.", self.channel_name()));
                    self.confirm = Some((Confirm::Activation(channel.clone()), Instant::now()));
                    return;
                }
                self.session.set_mode(TransmitMode::VoiceActivation)
            }
            Key::V => {
                if self.session.mode() == TransmitMode::PushToTalk {
                    self.session.set_ptt(true);
                } else {
                    ctx.say("Press P to enable push to talk first.");
                }
                return;
            }
            _ => {
                let step = if matches!(key, Key::Minus | Key::KpMinus) {
                    -0.1
                } else {
                    0.1
                };
                self.session.set_volume(self.session.volume() + step);
                ctx.settings.online.live_volume =
                    Some((self.session.volume() * 100.).round() as u8);
                ctx.save_settings();
                ctx.say(format!(
                    "Voice volume {:.0} percent.",
                    self.session.volume() * 100.
                ));
                return;
            }
        };
        match result {
            Ok(()) => ctx.say(format!("{}. {}.", self.channel_name(), self.audio_status())),
            Err(e) => ctx.say(e),
        }
    }

    pub(super) fn control(&mut self, ctx: &mut Context, key: Key, event: &InputEvent) {
        let confirm = self
            .confirm
            .take()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(10))
            .map(|(action, _)| action);
        if let InputEvent::KeyDown { mods, .. } = event {
            if mods.ctrl || mods.alt {
                return;
            }
        }
        match key {
            Key::R => ctx.say(self.summary()),
            Key::Left => self.act(ctx, "west"),
            Key::Right => self.act(ctx, "east"),
            Key::Return | Key::Space => self.act(ctx, "transfer"),
            Key::Up | Key::Down => self.select(ctx, key == Key::Down),
            Key::B | Key::M | Key::D => self.player_action(ctx, key, confirm),
            Key::N => self.tune(ctx, "nearby".into()),
            Key::Home => self.tune(ctx, "public".into()),
            Key::Y => self.tune(ctx, "team".into()),
            Key::PageUp | Key::PageDown => {
                let number = if key == Key::PageUp {
                    self.frequency % 40 + 1
                } else {
                    (self.frequency + 38) % 40 + 1
                };
                self.tune(ctx, format!("radio-{number}"));
            }
            Key::C => self.edit(ctx, true),
            Key::T if matches!(event, InputEvent::KeyDown { mods, .. } if mods.shift) => {
                self.read_chat(ctx)
            }
            Key::T => self.edit(ctx, false),
            Key::H => self.read_chat(ctx),
            Key::P
            | Key::V
            | Key::A
            | Key::L
            | Key::Equals
            | Key::Plus
            | Key::Minus
            | Key::KpPlus
            | Key::KpMinus => self.audio(ctx, key, confirm),
            _ => {}
        }
    }

    fn read_chat(&mut self, ctx: &mut Context) {
        if let Some(line) = self.history.get(self.read_back) {
            ctx.say_private(line, true);
            self.read_back = (self.read_back + 1) % self.history.len();
        } else {
            ctx.say("No chat yet.");
        }
    }
}
