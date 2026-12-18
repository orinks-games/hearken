use super::*;
use hearken::{rooms::live::FloorStatus, ChatLevel};

impl Harbor {
    pub(super) fn event(&mut self, ctx: &mut Context, event: LiveEvent, lines: &mut Vec<String>) {
        match event {
            LiveEvent::Floor { status, .. } => match status {
                FloorStatus::Granted => {
                    ctx.play_ui(UiSound::Select);
                }
                FloorStatus::Busy => {
                    ctx.play_ui(UiSound::Error);
                    ctx.say("Radio busy. Release and try again.");
                }
                FloorStatus::Expired => {
                    ctx.play_ui(UiSound::Back);
                    ctx.say("Transmission ended. Release and try again.");
                }
            },
            LiveEvent::Welcome {
                handle,
                revision,
                state,
                players,
                channel,
            } => {
                let returning = !self.handle.is_empty();
                self.confirm = None;
                self.handle = handle;
                self.revision = revision;
                self.state = state;
                self.players = players;
                self.pending = None;
                self.channel = (!returning).then_some(channel);
                self.status = "Connected.".into();
                let tip = if returning {
                    "Reconnected. Select a channel again. Home for public."
                } else {
                    "Harbor relay. Space transfers a crate. Right goes east, Left west. F1 for help."
                };
                ctx.say(format!("{tip} {}", self.summary()));
            }
            LiveEvent::Snapshot {
                revision,
                state,
                players,
            } => {
                let moved =
                    self.state["x"] != state["x"] || self.state["loaded"] != state["loaded"];
                let delivered = self.state["delivered"] != state["delivered"];
                let before = self.players.len();
                self.revision = revision;
                self.state = state;
                self.players = players;
                if moved {
                    ctx.play_ui(if delivered {
                        UiSound::Select
                    } else {
                        UiSound::Move
                    });
                    ctx.say(self.location());
                }
                if delivered {
                    ctx.say_queued(format!("Clinic deliveries {}.", self.state["delivered"]));
                }
                if self.players.len() != before {
                    ctx.say_queued(format!("{} in Harbor relay.", self.player_count()));
                }
            }
            LiveEvent::Ack { id, .. } if self.pending.as_ref() == Some(&id) => self.pending = None,
            LiveEvent::Error { code, id } => {
                if id.is_some() && id == self.pending {
                    self.pending = None;
                }
                if id.is_none() && matches!(code.as_str(), "tune-rejected" | "direct-ended") {
                    self.channel = None;
                    self.confirm = None;
                    self.draft.borrow_mut().take();
                }
                ctx.play_ui(UiSound::Error);
                ctx.say(explain(&code));
            }
            LiveEvent::Disconnected { error, retrying } => {
                self.channel = None;
                self.pending = None;
                self.confirm = None;
                self.players.clear();
                self.draft.borrow_mut().take();
                let status = if retrying {
                    format!("{error} Reconnecting. Voice off.")
                } else {
                    format!("{error} Press Escape to return to the menu.")
                };
                if self.status != status {
                    self.status = status;
                    ctx.say(self.status.clone());
                }
            }
            LiveEvent::Tuned { channel } => {
                self.confirm = None;
                if let Some(n) = channel.strip_prefix("radio-").and_then(|n| n.parse().ok()) {
                    self.frequency = n;
                }
                self.channel = Some(channel);
                let extra = if self
                    .channel
                    .as_deref()
                    .is_some_and(|c| c.starts_with("dm-"))
                {
                    " Both players must select each other."
                } else {
                    ""
                };
                ctx.say(format!("{}. Microphone off.{extra}", self.channel_name()));
            }
            LiveEvent::Moderation { entries } => self.entries = entries,
            LiveEvent::Moderated { handle, mode } => {
                let name = self
                    .players
                    .iter()
                    .find(|p| p.handle == handle)
                    .map(|p| p.name.as_str())
                    .or_else(|| {
                        self.entries
                            .iter()
                            .find(|p| p.handle == handle)
                            .map(|p| p.name.as_str())
                    })
                    .unwrap_or("Player");
                let state = match mode.as_str() {
                    "mute" => "muted",
                    "block" => "blocked",
                    _ => "restored",
                };
                ctx.say(format!("{name} {state}."));
            }
            LiveEvent::Chat {
                handle,
                name,
                text,
                channel,
            } => {
                let who = if handle == self.handle {
                    "You"
                } else {
                    name.as_str()
                };
                let label = if channel.starts_with("dm-") {
                    "Private"
                } else {
                    channel.as_str()
                };
                let line = format!("{label}. {who}: {text}");
                self.history.push_front(line.clone());
                self.history.truncate(50);
                self.read_back = 0;
                lines.push(line);
            }
            _ => {}
        }
    }

    pub(super) fn announce_chat(&self, ctx: &mut Context, lines: Vec<String>) {
        if lines.is_empty() || !self.focused {
            return;
        }
        match ctx.settings.online.chat {
            ChatLevel::Spoken if lines.len() > 2 => {
                ctx.say_queued(format!("{} new chat lines. H to read.", lines.len()))
            }
            ChatLevel::Spoken => {
                for line in lines {
                    ctx.say_private(&line, false);
                }
            }
            ChatLevel::Sound => {
                ctx.play_ui(UiSound::Notify);
            }
            ChatLevel::Off => {}
        }
    }
}

fn explain(code: &str) -> &'static str {
    match code {
        "at-dock" => "At the dock. Go east with Right.",
        "at-clinic" => "At the clinic. Go west with Left.",
        "already-loaded" => "Already loaded. Travel east to the clinic.",
        "empty-dock" => "No stock. Another crate arrives every minute.",
        "no-cargo" => "No crate aboard. Travel west to the dock.",
        "between-stops" => "Stop at the dock or clinic to transfer cargo.",
        "stale-revision" => "The world changed. R reads the new status. Try again.",
        "tune-rejected" => "Channel unavailable. Choose another channel. Home for public.",
        "dm-unavailable" => "Message not sent. Both players must select each other.",
        "direct-ended" => "Private conversation ended. Microphone off. Choose a channel again.",
        "talk-disabled" | "screened" => "Communication refused by the host.",
        "bad-chat" => "Message not sent. Use one to two hundred characters.",
        "unknown-player" => "That player is unavailable. Select another player.",
        "list-full" => "The mute list is full. Restore a player before adding another.",
        _ => "The server could not complete that request. R reads the current status.",
    }
}
