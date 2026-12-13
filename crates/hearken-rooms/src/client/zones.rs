//! Client state for one presence lease in a game's shared world.
//!
//! Drive replies with [`Rooms::update`], then take the result for the
//! returned ticket. A game can call look periodically while a player is
//! idle to refresh their surroundings and keep their presence alive.

use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::{json, Value};

use super::{Method, Request, Rooms, Ticket, MAX_KEPT_ANSWERS};
use crate::{Reply, RoomsError};

/// One adjacent step on the world's grid. East increases x and south increases y.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneDirection {
    North,
    East,
    South,
    West,
}

impl ZoneDirection {
    fn offset(self) -> (i8, i8) {
        match self {
            Self::North => (0, -1),
            Self::East => (1, 0),
            Self::South => (0, 1),
            Self::West => (-1, 0),
        }
    }
}

/// Another player the server includes in this snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ZonePlayer {
    pub handle: String,
    pub name: String,
    pub x: u32,
    pub y: u32,
}

/// The last location and surroundings confirmed by the server.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ZoneSnapshot {
    /// The last accepted movement sequence in this session. Starts at zero.
    pub seq: u32,
    pub zone: String,
    pub x: u32,
    pub y: u32,
    pub nearby: Vec<ZonePlayer>,
    /// The server's nearby-player list was truncated.
    pub more: bool,
}

/// A completed zone action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZoneAnswer {
    Snapshot(ZoneSnapshot),
    Left,
}

/// Why an action in the shared world could not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZoneError {
    /// An error shared with the rest of the Rooms client.
    Rooms(RoomsError),
    /// Enter the world before sending a look, move, or leave.
    NotInZone,
    /// The server rejected the session. Enter again to restore the saved position.
    StaleSession,
    /// The server rejected the sequence. Look before moving again.
    StaleSequence,
    /// The server rejected the request body.
    BadRequest,
    /// Complete a look or enter to synchronize before moving.
    LookRequired,
    /// The previous move may have reached the server. Retry the same step,
    /// or complete a look or enter before changing direction.
    UnconfirmedMove,
    /// The sequence cannot be incremented. Enter to begin a new session.
    SequenceExhausted,
    /// The server refused the step because the path is blocked.
    Blocked,
    /// The destination zone has reached its capacity.
    ZoneFull,
}

impl ZoneError {
    pub fn code(&self) -> &str {
        match self {
            Self::Rooms(error) => error.code(),
            Self::NotInZone => "not-in-zone",
            Self::StaleSession => "stale-session",
            Self::StaleSequence => "stale-sequence",
            Self::BadRequest => "bad-request",
            Self::LookRequired => "look-required",
            Self::UnconfirmedMove => "unconfirmed-move",
            Self::SequenceExhausted => "sequence-exhausted",
            Self::Blocked => "blocked",
            Self::ZoneFull => "zone-full",
        }
    }
}

impl std::fmt::Display for ZoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ZoneError {}

#[derive(Deserialize)]
struct ActiveZone {
    session: String,
    #[serde(flatten)]
    snapshot: ZoneSnapshot,
}

#[derive(Clone, Copy)]
pub(super) enum ZoneRequest {
    Enter,
    Look,
    Move(ZoneDirection),
    Leave,
}

impl ZoneRequest {
    fn action(self) -> &'static str {
        match self {
            Self::Enter => "zones/enter",
            Self::Look => "zones/look",
            Self::Move(_) => "zones/move",
            Self::Leave => "zones/leave",
        }
    }

    fn body(self, zone: &ZoneState) -> Result<Value, ZoneError> {
        if matches!(self, Self::Enter) {
            return Ok(json!({}));
        }
        let active = zone.active.as_ref().ok_or(ZoneError::NotInZone)?;
        if let Self::Move(direction) = self {
            match zone.sync {
                Sync::LookRequired => return Err(ZoneError::LookRequired),
                Sync::Unconfirmed(step) if step != direction => {
                    return Err(ZoneError::UnconfirmedMove);
                }
                _ => {}
            }
            let seq = active
                .snapshot
                .seq
                .checked_add(1)
                .ok_or(ZoneError::SequenceExhausted)?;
            let (dx, dy) = direction.offset();
            Ok(json!({ "session": active.session, "seq": seq, "dx": dx, "dy": dy }))
        } else {
            Ok(json!({ "session": active.session }))
        }
    }

    fn read(
        self,
        sent: Result<Reply, String>,
        active: Option<&ActiveZone>,
    ) -> Result<Option<ActiveZone>, ZoneError> {
        let reply = sent.map_err(|_| ZoneError::Rooms(RoomsError::Offline))?;
        let unavailable = ZoneError::Rooms(RoomsError::Unavailable);
        if reply.status != 200 {
            return Err(match (reply.status, reply.body["error"].as_str()) {
                (400, Some("bad-request")) => ZoneError::BadRequest,
                (401, _) => ZoneError::Rooms(RoomsError::SignedOut),
                (409, Some("stale-session")) => ZoneError::StaleSession,
                (409, Some("stale-sequence")) => ZoneError::StaleSequence,
                (409, Some("blocked")) => ZoneError::Blocked,
                (409, Some("zone-full")) => ZoneError::ZoneFull,
                (429, Some("too-fast")) => ZoneError::Rooms(RoomsError::TooFast),
                (429, _) => ZoneError::Rooms(RoomsError::RateLimited),
                (404, Some("not-found")) => ZoneError::Rooms(RoomsError::NotOffered),
                _ => unavailable,
            });
        }
        if matches!(self, Self::Leave) {
            return (reply.body["ok"] == true)
                .then_some(None)
                .ok_or(unavailable);
        }
        let next: ActiveZone =
            serde_json::from_value(reply.body).map_err(|_| unavailable.clone())?;
        let valid = match (self, active) {
            (Self::Enter, _) => !next.session.is_empty() && next.snapshot.seq == 0,
            (Self::Look, Some(active)) => {
                next.session == active.session && next.snapshot.seq >= active.snapshot.seq
            }
            (Self::Move(_), Some(active)) => {
                next.session == active.session
                    && Some(next.snapshot.seq) == active.snapshot.seq.checked_add(1)
            }
            _ => false,
        };
        valid.then_some(Some(next)).ok_or(unavailable)
    }
}

#[derive(Default)]
enum Sync {
    #[default]
    Ready,
    Unconfirmed(ZoneDirection),
    LookRequired,
}

#[derive(Default)]
pub(super) struct ZoneState {
    active: Option<ActiveZone>,
    sync: Sync,
    pending: Option<Ticket>,
    done: VecDeque<(Ticket, Result<ZoneAnswer, ZoneError>)>,
}

impl ZoneState {
    pub(super) fn finish(
        &mut self,
        ticket: Ticket,
        request: ZoneRequest,
        sent: Result<Reply, String>,
    ) -> bool {
        debug_assert_eq!(self.pending, Some(ticket));
        self.pending = None;
        let answer = request.read(sent, self.active.as_ref());
        let result = match answer {
            Ok(active) => {
                self.sync = Sync::Ready;
                self.active = active;
                Ok(match &self.active {
                    Some(active) => ZoneAnswer::Snapshot(active.snapshot.clone()),
                    None => ZoneAnswer::Left,
                })
            }
            Err(error) => {
                self.recover(request, &error);
                Err(error)
            }
        };
        let signed_out = result == Err(ZoneError::Rooms(RoomsError::SignedOut));
        self.done.push_back((ticket, result));
        if self.done.len() > MAX_KEPT_ANSWERS {
            self.done.pop_front();
        }
        signed_out
    }

    fn recover(&mut self, request: ZoneRequest, error: &ZoneError) {
        match (request, error) {
            (_, ZoneError::StaleSession | ZoneError::Rooms(RoomsError::SignedOut))
            | (
                ZoneRequest::Enter,
                ZoneError::Rooms(RoomsError::Offline | RoomsError::Unavailable),
            ) => {
                self.active = None;
                self.sync = Sync::Ready;
            }
            (_, ZoneError::StaleSequence)
            | (
                ZoneRequest::Leave,
                ZoneError::Rooms(RoomsError::Offline | RoomsError::Unavailable),
            ) => self.sync = Sync::LookRequired,
            (
                ZoneRequest::Move(direction),
                ZoneError::Rooms(RoomsError::Offline | RoomsError::Unavailable),
            ) => self.sync = Sync::Unconfirmed(direction),
            (ZoneRequest::Move(_), ZoneError::Blocked | ZoneError::ZoneFull) => {
                self.sync = Sync::Ready;
            }
            _ => {}
        }
    }
}

impl Rooms {
    /// Enters the world at the saved position or the configured starting point.
    /// Calling again replaces the presence session and resets its move sequence.
    pub fn zone_enter(&mut self) -> Result<Ticket, ZoneError> {
        self.zone_send(ZoneRequest::Enter)
    }

    /// Refreshes nearby players and renews presence. Call periodically when idle.
    pub fn zone_look(&mut self) -> Result<Ticket, ZoneError> {
        self.zone_send(ZoneRequest::Look)
    }

    /// Requests one step. The snapshot changes only when the server confirms it.
    pub fn zone_move(&mut self, direction: ZoneDirection) -> Result<Ticket, ZoneError> {
        self.zone_send(ZoneRequest::Move(direction))
    }

    /// Ends presence and keeps the last saved position for the next enter.
    pub fn zone_leave(&mut self) -> Result<Ticket, ZoneError> {
        self.zone_send(ZoneRequest::Leave)
    }

    /// The last server-confirmed snapshot for this session, if there is one.
    pub fn zone_snapshot(&self) -> Option<&ZoneSnapshot> {
        self.zone.active.as_ref().map(|active| &active.snapshot)
    }

    /// Takes the action's answer after [`Rooms::update`] has received it.
    /// [`Rooms::is_pending`] works with zone tickets as well.
    pub fn zone_result(&mut self, ticket: Ticket) -> Option<Result<ZoneAnswer, ZoneError>> {
        let at = self.zone.done.iter().position(|(t, _)| *t == ticket)?;
        self.zone.done.remove(at).map(|(_, result)| result)
    }

    fn zone_send(&mut self, action: ZoneRequest) -> Result<Ticket, ZoneError> {
        let config = self.ready(None).map_err(ZoneError::Rooms)?;
        if self.zone.pending.is_some() {
            return Err(ZoneError::Rooms(RoomsError::Busy));
        }
        let mut body = action.body(&self.zone)?;
        // A zone may be running without the lobby's periodic pulse.
        if self.pulse.show != crate::Visibility::Everyone {
            body["show"] = json!(self.pulse.show.name());
        }
        let ticket = self.send(
            Request::Zone(action),
            Method::Post(body),
            config.endpoint(action.action()),
        );
        self.zone.pending = Some(ticket);
        Ok(ticket)
    }
}
