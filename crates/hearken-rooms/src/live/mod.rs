//! A live connection to one shared world. Poll on the game thread.
//!
//! The worker owns the socket and opens a new command queue for each
//! authenticated session. A disconnect discards unsent commands, including
//! voice packets. After reconnecting, explicitly tune before speaking again.
//! No game thread runs a network operation or waits for the worker to stop.

mod wire;
mod worker;

use std::{fmt, thread};

use tokio::sync::mpsc::{self, error::TryRecvError, error::TrySendError};

pub use wire::{FloorStatus, LiveCommand, LiveEvent, LiveModeration, LivePlayer};

const EVENT_CAPACITY: usize = 128;
const COMMAND_CAPACITY: usize = 32;

/// Errors never include an endpoint, token, remote close reason or payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveError {
    InvalidEndpoint,
    InvalidToken,
    Unauthorized,
    Superseded,
    Busy,
    NotConnected,
    TuneRequired,
    TunePending,
    QueueFull,
    InvalidCommand,
    TooLarge,
    Protocol,
    Timeout,
    Network,
    Worker,
}

impl fmt::Display for LiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEndpoint => "Invalid live world address.",
            Self::InvalidToken => "Invalid sign-in token.",
            Self::Unauthorized => "Sign in again to join.",
            Self::Superseded => "This account joined from another connection.",
            Self::Busy => "The live world is busy or full.",
            Self::NotConnected => "No active live session.",
            Self::TuneRequired => "Choose a channel before transmitting.",
            Self::TunePending => "Waiting for the channel change.",
            Self::QueueFull => "Too many pending live messages.",
            Self::InvalidCommand => "Invalid live command.",
            Self::TooLarge => "Live message exceeds the size limit.",
            Self::Protocol => "Invalid live server message.",
            Self::Timeout => "The live server timed out.",
            Self::Network => "Live connection lost.",
            Self::Worker => "The connection worker stopped.",
        })
    }
}

impl std::error::Error for LiveError {}

struct Delivery {
    event: LiveEvent,
    // Only a Welcome carries a new sender. When the socket dies this sender
    // becomes unusable even if the game has a backlog of unpolled events.
    commands: Option<mpsc::Sender<String>>,
}

impl From<LiveEvent> for Delivery {
    fn from(event: LiveEvent) -> Self {
        Self {
            event,
            commands: None,
        }
    }
}

enum Tuning {
    Ready,
    Required,
    Pending(String),
}

/// A nonblocking game-loop client for one live world.
pub struct LiveClient {
    events: Option<mpsc::Receiver<Delivery>>,
    commands: Option<mpsc::Sender<String>>,
    tuning: Tuning,
    welcomed: bool,
}

impl LiveClient {
    /// Start a worker using a complete wss URL (ws only on loopback).
    /// Provide the token alone, without the Bearer prefix. Wait for
    /// [LiveEvent::Welcome] before issuing commands.
    pub fn connect(url: &str, token: &str) -> Result<Self, LiveError> {
        let request = worker::request(url, token)?;
        let (tx, rx) = mpsc::channel(EVENT_CAPACITY);
        thread::Builder::new()
            .name("hearken-live".into())
            .spawn(move || worker::run(request, tx))
            .map_err(|_| LiveError::Worker)?;
        Ok(Self {
            events: Some(rx),
            commands: None,
            tuning: Tuning::Required,
            welcomed: false,
        })
    }

    /// True after polling Welcome and while the same socket is alive.
    pub fn is_connected(&self) -> bool {
        self.commands.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    /// Queue a command once. Success confirms local admission only. Use the
    /// server's Ack or Error to determine what happened to an action.
    pub fn send(&mut self, command: LiveCommand) -> Result<(), LiveError> {
        let tx = self
            .commands
            .as_ref()
            .filter(|tx| !tx.is_closed())
            .ok_or(LiveError::NotConnected)?;
        match (&command, &self.tuning) {
            (
                LiveCommand::Tune { .. }
                | LiveCommand::Chat { .. }
                | LiveCommand::Voice { .. }
                | LiveCommand::Claim { .. },
                Tuning::Pending(_),
            ) => return Err(LiveError::TunePending),
            (
                LiveCommand::Chat { .. } | LiveCommand::Voice { .. } | LiveCommand::Claim { .. },
                Tuning::Required,
            ) => return Err(LiveError::TuneRequired),
            _ => {}
        }
        tx.try_send(command.encode()?).map_err(|err| match err {
            TrySendError::Closed(_) => LiveError::NotConnected,
            TrySendError::Full(_) => LiveError::QueueFull,
        })?;
        if let LiveCommand::Tune { channel } = command {
            self.tuning = Tuning::Pending(channel);
        }
        Ok(())
    }

    /// Take the next event without waiting. Drain regularly. Under load,
    /// voice may be dropped. If a reliable event cannot fit, the worker
    /// disconnects and reconnects for a fresh authoritative snapshot.
    pub fn poll(&mut self) -> Option<LiveEvent> {
        let Delivery { event, commands } = match self.events.as_mut()?.try_recv() {
            Ok(delivery) => delivery,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.disconnect();
                return Some(LiveEvent::Disconnected {
                    error: LiveError::Worker,
                    retrying: false,
                });
            }
        };
        match &event {
            LiveEvent::Welcome { .. } => {
                self.commands = commands;
                self.tuning = if self.welcomed {
                    Tuning::Required
                } else {
                    Tuning::Ready
                };
                self.welcomed = true;
            }
            LiveEvent::Disconnected { retrying, .. } => {
                self.commands = None;
                self.tuning = Tuning::Required;
                if !retrying {
                    self.disconnect();
                }
            }
            LiveEvent::Tuned { channel } => {
                if !matches!(&self.tuning, Tuning::Pending(expected) if expected == channel) {
                    self.disconnect();
                    return Some(LiveEvent::Disconnected {
                        error: LiveError::Protocol,
                        retrying: false,
                    });
                }
                self.tuning = Tuning::Ready;
            }
            LiveEvent::Error { code, id: None } if code == "tune-rejected" => {
                self.tuning = Tuning::Required;
            }
            LiveEvent::Error { code, id: None }
                if code == "direct-ended" && !matches!(self.tuning, Tuning::Pending(_)) =>
            {
                self.tuning = Tuning::Required;
            }
            _ => {}
        }
        Some(event)
    }

    /// Stop this client permanently and discard pending messages. Dropping
    /// the client also closes the event receiver and signals the worker.
    pub fn disconnect(&mut self) {
        self.events = None;
        self.commands = None;
        self.tuning = Tuning::Required;
    }
}
