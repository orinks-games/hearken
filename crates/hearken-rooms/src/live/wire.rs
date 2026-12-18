//! The v1 JSON protocol. Avoid Debug for any type carrying player data.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::LiveError;
use crate::{valid_handle, MAX_CHAT_CHARS, MAX_NAME_CHARS};

pub(super) const MAX_IN: usize = 64 * 1024;
const MAX_OUT: usize = 8 * 1024;
const MAX_OPUS: usize = 1275;

/// A player currently present in the world.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct LivePlayer {
    pub handle: String,
    pub name: String,
}

/// A player the local account has muted or blocked.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct LiveModeration {
    pub handle: String,
    pub name: String,
    pub mode: String,
}

/// An operation in the current session. Neither actions nor communications
/// are resent after a connection loss.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LiveCommand {
    /// Ask for the floor on a numbered CB channel. Match the reply by key.
    Claim {
        key: u32,
    },
    Release {
        key: u32,
    },
    /// Supply a unique id (1–64 letters, digits, underscores or hyphens)
    /// and the revision of the state the action is based on. The action
    /// must be a JSON object of at most 1024 bytes when serialized.
    Act {
        id: String,
        revision: u64,
        action: Value,
    },
    Tune {
        channel: String,
    },
    /// Set the player's mode to mute, block or none.
    Moderate {
        handle: String,
        mode: String,
    },
    Chat {
        text: String,
    },
    /// One encoded Opus packet, up to 1275 bytes. The game supplies the sequence.
    Voice {
        seq: u32,
        #[serde(serialize_with = "encode_opus")]
        opus: Vec<u8>,
    },
}

/// A validated message, or a local disconnect notification.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LiveEvent {
    Floor {
        key: u32,
        status: FloorStatus,
    },
    /// A fresh session, including its initial authoritative state.
    Welcome {
        handle: String,
        revision: u64,
        state: Value,
        players: Vec<LivePlayer>,
        channel: String,
    },
    Snapshot {
        revision: u64,
        state: Value,
        players: Vec<LivePlayer>,
    },
    Ack {
        id: String,
        revision: u64,
    },
    Error {
        code: String,
        id: Option<String>,
    },
    Moderated {
        handle: String,
        mode: String,
    },
    Moderation {
        entries: Vec<LiveModeration>,
    },
    Tuned {
        channel: String,
    },
    Chat {
        handle: String,
        name: String,
        channel: String,
        text: String,
    },
    Voice {
        handle: String,
        channel: String,
        seq: u32,
        #[serde(deserialize_with = "decode_opus")]
        opus: Vec<u8>,
    },
    Pong,
    #[serde(skip)]
    Disconnected {
        error: LiveError,
        retrying: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FloorStatus {
    Granted,
    Busy,
    Expired,
}

fn encode_opus<S: Serializer>(packet: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&STANDARD.encode(packet))
}

fn decode_opus<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(deserializer)?;
    if !text.is_empty() && text.len() <= MAX_OPUS / 3 * 4 {
        if let Ok(packet) = STANDARD.decode(text) {
            return Ok(packet);
        }
    }
    Err(serde::de::Error::custom("invalid voice packet"))
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn valid_channel(channel: &str) -> bool {
    if let Some(number) = channel.strip_prefix("radio-") {
        return !number.starts_with('0')
            && number.bytes().all(|b| b.is_ascii_digit())
            && matches!(number.parse::<u8>(), Ok(1..=40));
    }
    matches!(channel, "public" | "nearby" | "team")
        || channel.strip_prefix("dm-").is_some_and(valid_handle)
}

fn valid_mode(mode: &str) -> bool {
    matches!(mode, "none" | "mute" | "block")
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control)
}

fn valid_chat(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().take(MAX_CHAT_CHARS + 1).count() <= MAX_CHAT_CHARS
        && !text.chars().any(char::is_control)
}

impl LiveCommand {
    pub(super) fn encode(&self) -> Result<String, LiveError> {
        let valid = match self {
            Self::Claim { .. } | Self::Release { .. } => true,
            Self::Act {
                id,
                revision,
                action,
            } => {
                if !action.is_object() || *revision > 9_007_199_254_740_991 {
                    return Err(LiveError::InvalidCommand);
                }
                if serde_json::to_writer(&mut [0; 1024][..], action).is_err() {
                    return Err(LiveError::TooLarge);
                }
                valid_id(id)
            }
            Self::Moderate { handle, mode } => valid_handle(handle) && valid_mode(mode),
            Self::Tune { channel } => valid_channel(channel),
            Self::Chat { text } => valid_chat(text),
            Self::Voice { opus, .. } => (1..=MAX_OPUS).contains(&opus.len()),
        };
        if !valid {
            return Err(LiveError::InvalidCommand);
        }
        // Stop serialization at the wire limit, even for a very large game action.
        let mut bytes = [0; MAX_OUT];
        let mut buffer = &mut bytes[..];
        serde_json::to_writer(&mut buffer, self).map_err(|_| LiveError::TooLarge)?;
        let len = MAX_OUT - buffer.len();
        String::from_utf8(bytes[..len].to_vec()).map_err(|_| LiveError::InvalidCommand)
    }
}

impl LiveEvent {
    pub(super) fn parse(text: &str) -> Result<Self, LiveError> {
        let event: Self = serde_json::from_str(text).map_err(|_| LiveError::Protocol)?;
        let valid_players = |players: &[LivePlayer]| {
            players
                .iter()
                .all(|p| valid_handle(&p.handle) && valid_name(&p.name))
        };
        let valid = match &event {
            Self::Floor { .. } => true,
            Self::Welcome {
                handle,
                channel,
                players,
                ..
            } => valid_handle(handle) && valid_channel(channel) && valid_players(players),
            Self::Snapshot { players, .. } => valid_players(players),
            Self::Ack { id, .. } => valid_id(id),
            Self::Error { code, id } => valid_id(code) && id.as_deref().is_none_or(valid_id),
            Self::Moderated { handle, mode } => valid_handle(handle) && valid_mode(mode),
            Self::Moderation { entries } => entries.iter().all(|entry| {
                valid_handle(&entry.handle) && valid_name(&entry.name) && valid_mode(&entry.mode)
            }),
            Self::Tuned { channel } => valid_channel(channel),
            Self::Chat {
                handle,
                name,
                channel,
                text,
            } => {
                valid_handle(handle)
                    && valid_name(name)
                    && valid_channel(channel)
                    && valid_chat(text)
            }
            Self::Voice {
                handle, channel, ..
            } => valid_handle(handle) && valid_channel(channel),
            Self::Pong => true,
            Self::Disconnected { .. } => false,
        };
        if valid {
            Ok(event)
        } else {
            Err(LiveError::Protocol)
        }
    }
}
