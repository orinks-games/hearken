//! Commands and lobby pulses sent through the shared room transport.

use super::*;

impl Rooms {
    /// A new room of `kind`, with `context` for the handler and `open` to
    /// list it for Play with anyone. Answers [`Answer::Room`].
    pub fn create(
        &mut self,
        kind: &str,
        context: &impl serde::Serialize,
        open: bool,
    ) -> Result<Ticket, RoomsError> {
        let config = self.ready(Some(kind))?;
        let context = serde_json::to_value(context).map_err(|_| RoomsError::BadKind)?;
        let url = config.endpoint(&format!("rooms?kind={kind}"));
        Ok(self.send(
            Request::Create,
            Method::Post(json!({ "context": context, "open": open })),
            url,
        ))
    }

    /// Takes a seat in the room with invite `code`. Answers [`Answer::Room`].
    pub fn join(&mut self, code: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let code = crate::normalize_code(code).ok_or(RoomsError::BadCode)?;
        let url = config.endpoint("rooms/join");
        Ok(self.send(Request::Join, Method::Post(json!({ "code": code })), url))
    }

    /// Joins an open room of `kind` that is waiting, or makes one. Answers
    /// [`Answer::Room`].
    pub fn find(&mut self, kind: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(Some(kind))?;
        let url = config.endpoint(&format!("rooms/find?kind={kind}"));
        Ok(self.send(Request::Find, Method::Post(json!({})), url))
    }

    /// Joins the channel of `kind` called `name`, made the first time
    /// anyone asks for it. Answers [`Answer::Room`].
    pub fn channel(&mut self, kind: &str, name: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(Some(kind))?;
        let name = crate::clean_text(name, crate::MAX_NAME_CHARS);
        if name.is_empty() {
            return Err(RoomsError::BadKind);
        }
        let url = config.endpoint(&format!(
            "rooms/find?kind={kind}&name={}",
            percent_encode(&name)
        ));
        Ok(self.send(Request::Find, Method::Post(json!({})), url))
    }

    /// The room of two of `kind` with the player whose handle this is,
    /// found or made. Answers [`Answer::Room`]; [`RoomsError::Blocked`]
    /// when either has blocked the other.
    pub fn direct(&mut self, kind: &str, handle: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(Some(kind))?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let url = config.endpoint(&format!("rooms/direct?kind={kind}"));
        Ok(self.send(
            Request::Find,
            Method::Post(json!({ "handle": handle })),
            url,
        ))
    }

    /// Who the player has muted or blocked. Answers [`Answer::Mutes`].
    pub fn mutes(&mut self) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let url = config.endpoint("rooms/mutes");
        Ok(self.send(Request::Mutes, Method::Get, url))
    }

    /// Whether the player muted, blocked or reported `handle`, as far as
    /// this client knows: their lines are left out where they were read.
    pub fn is_hidden(&self, handle: &str) -> bool {
        self.hidden.contains(handle)
    }

    /// Mutes, blocks or hears again the player with `handle`. Answers
    /// [`Answer::Done`]. The other player is never told.
    pub fn set_mute(&mut self, handle: &str, mode: MuteMode) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let url = config.endpoint("rooms/mutes");
        match mode {
            MuteMode::None => self.hidden.remove(handle),
            _ => self.hidden.insert(handle.to_string()),
        };
        Ok(self.send(
            Request::SetMute,
            Method::Post(json!({ "handle": handle, "mode": mode })),
            url,
        ))
    }

    /// Reports the player with `handle` for what they said in room `id`:
    /// the server hands their recent lines there to the game's host, with
    /// `note` when the player gave one. Answers [`Answer::Done`]. The
    /// server also mutes them for the player.
    pub fn report(&mut self, id: &RoomId, handle: &str, note: &str) -> Result<Ticket, RoomsError> {
        self.report_line(id, handle, None, note)
    }

    /// As [`Rooms::report`], marking the line at `seq` as the one reported:
    /// the host also gets the lines from anyone around it.
    pub fn report_line(
        &mut self,
        id: &RoomId,
        handle: &str,
        seq: Option<u64>,
        note: &str,
    ) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let note = crate::clean_text(note, crate::MAX_CHAT_CHARS);
        self.hidden.insert(handle.to_string());
        let url = config.endpoint(&format!("rooms/{id}/report"));
        let body = match seq {
            Some(seq) => json!({ "handle": handle, "seq": seq, "note": note }),
            None => json!({ "handle": handle, "note": note }),
        };
        Ok(self.send(Request::Report, Method::Post(body), url))
    }

    /// Reports a player met outside a room (a name in Who's here): the
    /// host gets the name and `note`, no lines. Answers [`Answer::Done`].
    pub fn report_player(&mut self, handle: &str, note: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let note = crate::clean_text(note, crate::MAX_CHAT_CHARS);
        self.hidden.insert(handle.to_string());
        let url = config.endpoint("rooms/report");
        Ok(self.send(
            Request::Report,
            Method::Post(json!({ "handle": handle, "note": note })),
            url,
        ))
    }

    /// The named channels each pulse asks after: how many are in each and
    /// who spoke last, in [`Lobby::channels`], and a
    /// [`LobbyNotice::ChannelLine`] when someone new speaks. At most four.
    pub fn set_channels(&mut self, channels: &[(&str, &str)]) {
        let wanted: Vec<(String, String)> = channels
            .iter()
            .take(4)
            .map(|(k, n)| ((*k).to_string(), (*n).to_string()))
            .collect();
        if self.pulse.channels != wanted {
            self.pulse.channels = wanted;
            self.pulse_soon();
        }
    }

    // -- The lobby: the pulse, invites and friends (see `lobby`) ---------------

    /// Turns the pulse on or off. On, the client tells the server where the
    /// player is about once a minute and keeps the [`Lobby`] it answers;
    /// the first pulse goes at once. Off, the server stops listing the
    /// player within two minutes.
    pub fn set_pulse(&mut self, on: bool) {
        if self.pulse.on == on {
            return;
        }
        self.pulse.on = on;
        self.pulse.next = None;
        if !on {
            self.pulse.lobby = None;
            self.pulse.notices.clear();
        }
    }

    /// Whether the pulse is on.
    pub fn pulse_is_on(&self) -> bool {
        self.pulse.on
    }

    /// Where the player is now, for the next pulse. A change of presence
    /// (into a run, to a table, back to the menus) is sent soon after.
    pub fn set_whereabouts(&mut self, whereabouts: Whereabouts) {
        if self.pulse.whereabouts == whereabouts {
            return;
        }
        let moved = self.pulse.whereabouts.presence != whereabouts.presence;
        self.pulse.whereabouts = whereabouts;
        if moved && self.pulse.lobby.is_some() {
            self.pulse_soon();
        }
    }

    /// Who may see the player as here, for the next pulse.
    pub fn set_visibility(&mut self, show: Visibility) {
        if self.pulse.show != show {
            self.pulse.show = show;
            self.pulse_soon();
        }
    }

    /// Pulses every few seconds while `fast` (a lobby screen is open), else
    /// at the server's pace.
    pub fn set_pulse_fast(&mut self, fast: bool) {
        if self.pulse.fast != fast {
            self.pulse.fast = fast;
            if fast {
                self.pulse_soon();
            }
        }
    }

    /// Pulses again as soon as the last one allows: after an invite or an
    /// answer, so the lobby shows it.
    pub fn pulse_soon(&mut self) {
        self.pulse.next = None;
    }

    /// What the last pulse brought back; `None` before the first answer.
    pub fn lobby(&self) -> Option<&Lobby> {
        self.pulse.lobby.as_ref()
    }

    /// Goes up by one with each pulse answered, so a screen listing the
    /// lobby knows to read it again.
    pub fn lobby_generation(&self) -> u64 {
        self.pulse.generation
    }

    /// What changed in the lobby since the last call, oldest first.
    pub fn take_lobby_notices(&mut self) -> Vec<LobbyNotice> {
        self.pulse.notices.drain(..).collect()
    }

    /// The invite's notice was given: the server hears so with the next
    /// pulse, and moves it from sent to heard.
    pub fn mark_heard(&mut self, invite: &str) {
        if !self.pulse.heard.iter().any(|h| h == invite) {
            self.pulse.heard.push(invite.to_string());
        }
    }

    /// Tells the server the player is leaving, so they are away at once.
    /// Sent and not waited for.
    pub fn say_away(&mut self) {
        if !self.pulse.on {
            return;
        }
        if let Ok(config) = self.ready(None) {
            let url = config.endpoint("rooms/pulse");
            self.send(
                Request::Pulse,
                Method::Post(json!({ "state": "away" })),
                url,
            );
            self.pulse.lobby = None;
        }
    }

    /// Invites the player with `handle` to a match of `kind`, with
    /// `context` for the handler as Create sends. Answers [`Answer::Invite`].
    pub fn invite(
        &mut self,
        handle: &str,
        kind: &str,
        context: &impl serde::Serialize,
    ) -> Result<Ticket, RoomsError> {
        let config = self.ready(Some(kind))?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let context = serde_json::to_value(context).map_err(|_| RoomsError::BadKind)?;
        let url = config.endpoint("rooms/invites");
        Ok(self.send(
            Request::Invite,
            Method::Post(json!({ "handle": handle, "kind": kind, "context": context })),
            url,
        ))
    }

    /// Answers invite `id`: accept (the match starts; answers
    /// [`Answer::Room`]), decline, or withdraw one of the player's own
    /// (answers [`Answer::Invite`]).
    pub fn answer_invite(&mut self, id: &str, answer: InviteAnswer) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if id.len() != 24 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(RoomsError::Refused {
                code: "unknown-invite".into(),
                message: Some("No such invite.".into()),
            });
        }
        let url = config.endpoint(&format!("rooms/invites/{id}"));
        Ok(self.send(
            Request::AnswerInvite,
            Method::Post(json!({ "answer": answer })),
            url,
        ))
    }

    /// Adds the player with `handle` as a friend, or removes them. Friends
    /// are one-sided: they are not asked. Answers [`Answer::Done`].
    pub fn set_friend(&mut self, handle: &str, friend: bool) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if !crate::valid_handle(handle) {
            return Err(RoomsError::UnknownPlayer);
        }
        let url = config.endpoint("rooms/friends");
        Ok(self.send(
            Request::Friend,
            Method::Post(json!({ "handle": handle, "friend": friend })),
            url,
        ))
    }

    pub(super) fn schedule_pulse(&mut self, now: Instant) {
        if !self.pulse.on || self.pulse.ticket.is_some() || self.token.is_none() {
            return;
        }
        if self.pulse.next.is_some_and(|t| t > now) {
            return;
        }
        if self
            .pulse
            .last_sent
            .is_some_and(|t| now.duration_since(t) < PULSE_GAP)
        {
            return;
        }
        let Ok(config) = self.ready(None) else {
            return;
        };
        let w = &self.pulse.whereabouts;
        self.pulse.heard_sent = std::mem::take(&mut self.pulse.heard);
        let body = json!({
            "state": w.presence.name(),
            "game": w.game,
            "place": w.place,
            "show": self.pulse.show.name(),
            "heard": self.pulse.heard_sent,
            "channels": self
                .pulse
                .channels
                .iter()
                .map(|(kind, name)| json!({ "kind": kind, "name": name }))
                .collect::<Vec<_>>(),
        });
        let url = config.endpoint("rooms/pulse");
        let ticket = self.send(Request::Pulse, Method::Post(body), url);
        self.pulse.ticket = Some(ticket);
        self.pulse.last_sent = Some(now);
        let pace = if self.pulse.fast {
            PULSE_FAST
        } else {
            self.pulse.every.unwrap_or(PULSE_EVERY)
        };
        self.pulse.next = Some(now + pace);
    }

    pub(super) fn finish_pulse(
        &mut self,
        ticket: Ticket,
        answer: Result<Value, RoomsError>,
        now: Instant,
        notices: &mut Vec<Notice>,
    ) {
        if self.pulse.ticket != Some(ticket) {
            // A leaving pulse, or one from before the player changed.
            return;
        }
        self.pulse.ticket = None;
        let heard = std::mem::take(&mut self.pulse.heard_sent);
        let lobby = answer.and_then(|body| {
            serde_json::from_value::<Lobby>(body).map_err(|e| {
                log::warn!("rooms: a pulse answer did not read: {e}");
                RoomsError::Unavailable
            })
        });
        match lobby {
            Ok(lobby) => {
                if lobby.every > 0 {
                    self.pulse.every = Some(Duration::from_secs(lobby.every.clamp(10, 600)));
                }
                // The player's known rooms take what the pulse said of them.
                for info in &lobby.rooms {
                    if self.rooms.contains_key(&info.id) {
                        self.take_info(info.clone(), now, notices);
                    }
                }
                let changes = lobby::changes(self.pulse.lobby.as_ref(), &lobby);
                for change in changes {
                    log::info!("[lobby] {}", change.name());
                    self.pulse.notices.push_back(change);
                }
                while self.pulse.notices.len() > MAX_LOBBY_NOTICES {
                    self.pulse.notices.pop_front();
                }
                self.pulse.lobby = Some(lobby);
                self.pulse.generation += 1;
            }
            Err(e) => {
                // Heard invites go again with the next pulse.
                let mut again = heard;
                again.append(&mut self.pulse.heard);
                self.pulse.heard = again;
                if e == RoomsError::Offline {
                    log::info!("rooms: no answer to the pulse");
                }
            }
        }
    }

    /// The player's rooms, newest first. Answers [`Answer::List`], and
    /// refreshes every room this client knows.
    pub fn list(&mut self) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let url = config.endpoint("rooms");
        Ok(self.send(Request::List, Method::Get, url))
    }

    /// Starts the room, as its host, once enough seats are filled.
    pub fn start(&mut self, id: &RoomId) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let url = config.endpoint(&format!("rooms/{id}/start"));
        Ok(self.send(Request::Start, Method::Post(json!({})), url))
    }

    /// Sends a move: the game's inputs as `(code, value)` pairs, codes at
    /// or below [`hearken_replay::MAX_SEATED_CODE`]. The server orders it
    /// and stamps the seat. Answers [`Answer::Seq`]; the turn itself
    /// arrives as an event on the next poll.
    pub fn post_turn(&mut self, id: &RoomId, inputs: &[(u16, i32)]) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        if inputs
            .iter()
            .any(|(code, _)| *code > hearken_replay::MAX_SEATED_CODE)
        {
            return Err(RoomsError::BadKind);
        }
        let url = config.endpoint(&format!("rooms/{id}/events"));
        let body = json!({ "type": "turn", "inputs": inputs });
        Ok(self.send(Request::Post(id.clone()), Method::Post(body), url))
    }

    /// Sends a line of chat. Answers [`Answer::Seq`].
    pub fn say(&mut self, id: &RoomId, text: &str) -> Result<Ticket, RoomsError> {
        self.say_tagged(id, text, "")
    }

    /// Sends a ready line the room's kind offers, by its id: each player
    /// hears it in their own words. Answers [`Answer::Seq`].
    pub fn say_quick(&mut self, id: &RoomId, quick: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let quick = crate::clean_text(quick, crate::MAX_TAG_CHARS);
        if quick.is_empty() {
            return Err(RoomsError::Refused {
                code: "empty".into(),
                message: Some("Nothing to send.".into()),
            });
        }
        let body = json!({ "type": "chat", "quick": quick });
        let url = config.endpoint(&format!("rooms/{id}/events"));
        Ok(self.send(Request::Post(id.clone()), Method::Post(body), url))
    }

    /// Sends a line of chat with a tag: a short line about the sender that
    /// is spoken with their name ("Ada, Lake Road: ..."). Answers
    /// [`Answer::Seq`].
    pub fn say_tagged(&mut self, id: &RoomId, text: &str, tag: &str) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let text = crate::clean_text(text, crate::MAX_CHAT_CHARS);
        if text.is_empty() {
            return Err(RoomsError::Refused {
                code: "empty".into(),
                message: Some("Nothing to send.".into()),
            });
        }
        let tag = crate::clean_text(tag, crate::MAX_TAG_CHARS);
        let body = if tag.is_empty() {
            json!({ "type": "chat", "text": text })
        } else {
            json!({ "type": "chat", "text": text, "tag": tag })
        };
        let url = config.endpoint(&format!("rooms/{id}/events"));
        Ok(self.send(Request::Post(id.clone()), Method::Post(body), url))
    }

    /// Leaves the room: a waiting room frees the seat, a match forfeits it.
    /// Answers [`Answer::Seq`]. The room stays known until `forget`.
    pub fn leave(&mut self, id: &RoomId) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let url = config.endpoint(&format!("rooms/{id}/events"));
        Ok(self.send(
            Request::Post(id.clone()),
            Method::Post(json!({ "type": "leave" })),
            url,
        ))
    }

    /// Tells the server the rules have finished, for a kind whose handler
    /// does not replay after each turn. Answers [`Answer::Seq`].
    pub fn finish(&mut self, id: &RoomId) -> Result<Ticket, RoomsError> {
        let config = self.ready(None)?;
        let url = config.endpoint(&format!("rooms/{id}/events"));
        Ok(self.send(
            Request::Post(id.clone()),
            Method::Post(json!({ "type": "finish" })),
            url,
        ))
    }

    /// Polls `id` while `on`: a room screen watches its room, and stops
    /// when it closes. A watched room is polled at once, and becomes the
    /// focus of the chat keys; unwatching it clears that. A channel
    /// watched for the first time reads its recent lines
    /// ([`HISTORY_LINES`]) rather than its whole log.
    pub fn watch(&mut self, id: &RoomId, on: bool) {
        if let Some(room) = self.rooms.get_mut(id) {
            room.watched = on;
            if on {
                room.next_poll = None;
                if room.events.is_empty() && room.info.is_channel() && room.info.seq > 0 {
                    room.history = Some(HISTORY_LINES);
                }
                self.focus = Some(id.clone());
            } else if self.focus.as_ref() == Some(id) {
                self.focus = None;
            }
        }
    }

    /// Polls `id` now, watched or not.
    pub fn refresh(&mut self, id: &RoomId) {
        if let Some(room) = self.rooms.get_mut(id) {
            room.next_poll = None;
        }
    }
}
