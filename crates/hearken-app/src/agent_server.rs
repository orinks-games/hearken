//! `--agent-server`: an MCP server inside the real game, so an agent can
//! play it the way a player does -- keys in, ears out -- while a person
//! listens. Built only with the `agent-server` feature, which no game gets
//! unless it asks; `hearken release` leaves that feature out of the zip
//! players get; and even with it on, only a debug build starts the server.
//!
//! The agent gets the real window loop, real time, real speech (heard on
//! the operator's screen reader) and real sound. Its keys go in as the
//! window's own key events, before the frame, so they pass every screen's
//! normal input handling. What it hears is every spoken line (the game's
//! transcript) and every sound that starts, with where it plays. One
//! inspector tool, `screen`, reads the top screen's text lines; an agent
//! that needs it to play has found something a player cannot hear, and
//! that is a finding.
//!
//! Tools: `listen`, `screen`, `press` (with `times`, and `settle: 0` to
//! reply at once for timing-critical play), `hold`, `release`, `wait`,
//! `wait_for`, `lockstep`, `record_start`, `record_stop` and `quit_game`.
//!
//! `screen` also names the top screen's phase (`State::phase`) and the
//! whole stack, and a recording's log carries every screen and phase change
//! (`Ctx::changes`) beside what was said. Neither reaches `listen`: an
//! agent plays by ear, and inspects when it needs to explain something.
//!
//! `lockstep` (on) holds game time still between tool calls, the way
//! Freight Fate's does. An agent's round trip takes seconds, longer than
//! most reaction windows; in lockstep the game waits while it thinks, so a
//! cue heard in a `wait_for` reply can still be answered in time. Time
//! passes only inside a call: the frames a `press`, `hold` or `release`
//! takes, its settle, and `wait` and `wait_for`. Between calls every frame
//! runs with no time passing: the window answers, a person's keys still
//! land, but no timer moves. Sound already playing plays on, as it does in
//! Freight Fate; the game's own clock is what waits. Off is the default, and
//! what a person playing alongside needs.
//!
//! `record_start` keeps a playtest as two files side by side: a WAV of the
//! final mix, tapped after every bus and effect (Kira backend only; another
//! backend gets the log alone), and a log, timed from the same start, of
//! every spoken line, every sound with its position, and every key, the
//! agent's and any a person pressed. They go where `path` says, or under a
//! dated name in a `recordings` folder beside the game. `record_stop`
//! finishes both and replies with their paths; closing the game does too.
//!
//! Saves go to a sandbox folder (`agent-sandbox` under the game's data
//! folder), and the session holds its own single-instance lock, so the
//! agent never touches a player's settings or saves and never fights a
//! player's copy of the game.
//!
//! Transport: newline-delimited JSON-RPC 2.0 over stdio. `initialize`,
//! `tools/list` and `ping` are answered before any window opens: a client
//! spawns every server it knows just to list its tools, and that must not
//! launch a game. The first tool call boots it. Stdin closing ends the game.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::app::App;
use crate::bindings::{Chord, PadChord};
use crate::game::Game;
use crate::input::{ControllerAxis, ControllerButton, InputEvent, Key};

mod heard;
mod record;

/// One `wait` or `wait_for` may hold the game for at most this long.
const MAX_WAIT_SECONDS: f64 = 300.0;
/// After a press, how long the game runs before the reply, so the reply
/// carries what the press did.
const PRESS_SETTLE_SECONDS: f64 = 0.6;
/// Presses one `press` call may make.
const MAX_REPEAT: u32 = 50;
/// How long a `record_start` waits for the sound device to finish opening,
/// so a recording made as the first call still has sound.
const AUDIO_OPEN_WAIT_SECONDS: f64 = 5.0;

/// The key argument's description, and the hint an unknown key gets back.
/// Punctuation goes by name, never by its character.
const KEY_NAMES: &str = "A key as the settings file names it, with optional ctrl+, alt+, shift+. Names: a-z, 0-9, f1-f12, enter, escape, space, tab, backspace, up, down, left, right, home, end, page_up, page_down, insert, delete, kp_0-kp_9, kp_enter, kp_plus, kp_minus, and punctuation by name: comma, period, slash, backslash, semicolon, apostrophe, grave, minus, equals, plus, left_bracket, right_bracket. E.g. \"ctrl+up\", \"shift+apostrophe\".";

/// Whether this run was asked to be an agent server: a debug build only,
/// launched with `--agent-server`. A release build never starts it, even
/// with the feature on.
pub fn asked() -> bool {
    cfg!(debug_assertions) && std::env::args().any(|a| a == "--agent-server")
}

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

fn send(out: &Out, msg: &Value) -> bool {
    let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
    writeln!(out, "{msg}").and_then(|_| out.flush()).is_ok()
}

fn reply(out: &Out, id: &Value, text: String, is_error: bool) -> bool {
    send(
        out,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "content": [{ "type": "text", "text": text }], "isError": is_error },
        }),
    )
}

/// What the agent asked the game to do.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Listen,
    Screen,
    Press {
        chord: Chord,
        times: u32,
        /// Seconds the game runs after the key comes up, before the reply.
        settle: f64,
    },
    Hold(Chord),
    Release(Chord),
    /// A controller input: pressed and let go `times` times, or held, or
    /// let go. A test pad is connected on first use.
    Pad {
        chord: PadChord,
        how: PadHow,
        settle: f64,
    },
    /// A touch gesture, or (`lift`) the fingers of a swipe and hold
    /// coming up.
    Gesture {
        gesture: crate::touch::Gesture,
        lift: bool,
    },
    Wait(f64),
    WaitFor {
        text: String,
        seconds: f64,
    },
    Quit,
    /// Hold game time still between calls (on) or let it run (off).
    Lockstep(bool),
    /// Start recording, to this path or a dated default.
    RecordStart(Option<String>),
    RecordStop,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PadHow {
    Press(u32),
    Hold,
    Release,
}

/// The events that push a pad input down: a button's press, or a stick or
/// trigger pushed all the way, with the right bumper first for the second
/// layer.
fn pad_down(chord: PadChord) -> Vec<InputEvent> {
    let mut out = Vec::new();
    if chord.modified {
        out.push(InputEvent::button(ControllerButton::RightShoulder));
    }
    out.push(match pad_axis(chord.button) {
        Some((axis, value)) => InputEvent::axis(axis, value),
        None => InputEvent::button(chord.button),
    });
    out
}

/// The events that let it go again.
fn pad_up(chord: PadChord) -> Vec<InputEvent> {
    let mut out = vec![match pad_axis(chord.button) {
        Some((axis, _)) => InputEvent::axis(axis, 0),
        None => InputEvent::button_up(chord.button),
    }];
    if chord.modified {
        out.push(InputEvent::button_up(ControllerButton::RightShoulder));
    }
    out
}

/// The axis and full push of a stick direction or trigger.
fn pad_axis(button: ControllerButton) -> Option<(ControllerAxis, i16)> {
    use ControllerAxis as A;
    use ControllerButton as B;
    Some(match button {
        B::LeftStickUp => (A::LeftY, i16::MIN),
        B::LeftStickDown => (A::LeftY, i16::MAX),
        B::LeftStickLeft => (A::LeftX, i16::MIN),
        B::LeftStickRight => (A::LeftX, i16::MAX),
        B::RightStickUp => (A::RightY, i16::MIN),
        B::RightStickDown => (A::RightY, i16::MAX),
        B::RightStickLeft => (A::RightX, i16::MIN),
        B::RightStickRight => (A::RightX, i16::MAX),
        B::LeftTrigger => (A::TriggerLeft, i16::MAX),
        B::RightTrigger => (A::TriggerRight, i16::MAX),
        _ => return None,
    })
}

/// Connect a test pad as instance 0 unless one is already active.
fn ensure_pad<G: Game>(app: &mut App<G>) {
    let controller = &mut app.ctx.controller;
    if !controller.active() {
        controller.bind_device(
            Box::new(crate::controller::fakes::FakePad::new(0)),
            "agent pad",
        );
        controller.set_id_pending(false);
    }
}

enum Msg {
    Call(Value, Ask),
    /// Stdin closed: the client is gone.
    Hangup,
}

/// The tools, in a file of their own because `hearken mcp` lists them too.
fn tools() -> Value {
    serde_json::from_str(include_str!("agent_server/tools.json")).expect("tools.json is JSON")
}

fn parse_chord(args: &Value) -> Result<Chord, String> {
    let name = args["key"].as_str().ok_or("key is required")?;
    Chord::parse(&name.trim().to_ascii_lowercase())
        .ok_or_else(|| format!("unknown key: {name}. {KEY_NAMES}"))
}

fn seconds(args: &Value, default: f64) -> f64 {
    args["seconds"]
        .as_f64()
        .unwrap_or(default)
        .clamp(0.0, MAX_WAIT_SECONDS)
}

fn parse_call(params: &Value) -> Result<Ask, String> {
    let args = &params["arguments"];
    Ok(match params["name"].as_str().unwrap_or("") {
        "listen" => Ask::Listen,
        "screen" => Ask::Screen,
        "press" => Ask::Press {
            chord: parse_chord(args)?,
            times: args["times"]
                .as_u64()
                .unwrap_or(1)
                .clamp(1, MAX_REPEAT as u64) as u32,
            settle: args["settle"]
                .as_f64()
                .unwrap_or(PRESS_SETTLE_SECONDS)
                .clamp(0.0, MAX_WAIT_SECONDS),
        },
        "hold" => Ask::Hold(parse_chord(args)?),
        "release" => Ask::Release(parse_chord(args)?),
        "pad" => {
            let name = args["button"].as_str().ok_or("button is required")?;
            let mut chord = PadChord::parse(&name.trim().to_ascii_lowercase())
                .ok_or_else(|| format!("unknown button: {name}"))?;
            chord.modified = args["bumper"].as_bool().unwrap_or(false);
            let times = args["times"]
                .as_u64()
                .unwrap_or(1)
                .clamp(1, MAX_REPEAT as u64) as u32;
            let how = match args["how"].as_str().unwrap_or("press") {
                "press" => PadHow::Press(times),
                "hold" => PadHow::Hold,
                "release" => PadHow::Release,
                other => return Err(format!("unknown how: {other}")),
            };
            Ask::Pad {
                chord,
                how,
                settle: args["settle"]
                    .as_f64()
                    .unwrap_or(PRESS_SETTLE_SECONDS)
                    .clamp(0.0, MAX_WAIT_SECONDS),
            }
        }
        "gesture" => Ask::Gesture {
            gesture: args["gesture"]
                .as_str()
                .and_then(crate::touch::Gesture::parse)
                .ok_or("gesture is required: tap, double_tap, 2_tap, flick_right, 2_flick_down, hold_up, ...")?,
            lift: args["lift"].as_bool().unwrap_or(false),
        },
        "wait" => Ask::Wait(seconds(args, 1.0)),
        "wait_for" => Ask::WaitFor {
            text: args["text"]
                .as_str()
                .ok_or("text is required")?
                .to_lowercase(),
            seconds: seconds(args, 30.0),
        },
        "quit_game" => Ask::Quit,
        "lockstep" => Ask::Lockstep(
            args["on"]
                .as_bool()
                .ok_or("on (true or false) is required")?,
        ),
        "record_start" => Ask::RecordStart(args["path"].as_str().map(String::from)),
        "record_stop" => Ask::RecordStop,
        other => return Err(format!("unknown tool: {other}")),
    })
}

/// Answers the handshake itself; queues tool calls for the game.
fn serve(input: Box<dyn BufRead + Send>, out: Out, calls: mpsc::Sender<Msg>) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            send(
                &out,
                &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } }),
            );
            continue;
        };
        // A notification has no id and wants no answer.
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let answer = match msg["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "hearken-agent", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "A Hearken game, played by ear. The first tool call opens the real game window, with speech and sound the operator hears. Keys go in through press, hold and release; listen, wait and wait_for return what was said and which sounds started. For reaction-time play, turn lockstep on: game time then waits between calls.",
            }),
            "tools/list" => json!({ "tools": tools() }),
            "ping" => json!({}),
            "tools/call" => {
                match parse_call(&msg["params"]) {
                    Ok(ask) => {
                        if calls.send(Msg::Call(id, ask)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        reply(&out, &id, e, true);
                    }
                }
                continue;
            }
            method => {
                send(
                    &out,
                    &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("no method {method}") } }),
                );
                continue;
            }
        };
        if !send(
            &out,
            &json!({ "jsonrpc": "2.0", "id": id, "result": answer }),
        ) {
            break;
        }
    }
    let _ = calls.send(Msg::Hangup);
}

/// The call the game is working on.
struct Job {
    id: Value,
    ask: Ask,
    /// Seconds of game left before the reply.
    left: f64,
    /// Presses still to send, and whether the last one's key is still down.
    presses: u32,
    down: bool,
    /// A `wait_for` whose text has been heard.
    found: bool,
}

/// The game side of the server: stepped once a frame by `run`.
pub struct AgentServer {
    out: Out,
    calls: Receiver<Msg>,
    queue: VecDeque<(Value, Ask)>,
    job: Option<Job>,
    /// What was heard since the last reply.
    heard: heard::Heard,
    /// `Ctx::said` when last read.
    said: u64,
    /// `Ctx::speech_logged` when last read.
    speech_logged: u64,
    /// `Ctx::changed` when last read.
    changed: u64,
    recording: Option<record::Recording>,
    /// Hold game time still between calls.
    lockstep: bool,
    /// Seconds of real time since the game opened. The recording log runs
    /// on it, as the WAV does, so the two stay aligned even when lockstep
    /// holds the game's own clock.
    wall: f64,
}

impl AgentServer {
    /// Starts serving stdio and waits for the first tool call, which is
    /// when the game should open. `None` when the client left first.
    pub fn start() -> Option<AgentServer> {
        AgentServer::over(
            Box::new(BufReader::new(std::io::stdin())),
            Box::new(std::io::stdout()),
        )
    }

    /// `start`, over any line source and sink: stdio for a real session, a
    /// pipe in tests.
    fn over(input: Box<dyn BufRead + Send>, output: Box<dyn Write + Send>) -> Option<AgentServer> {
        let out: Out = Arc::new(Mutex::new(output));
        let (tx, calls) = mpsc::channel();
        let serve_out = out.clone();
        std::thread::Builder::new()
            .name("agent-server".into())
            .spawn(move || serve(input, serve_out, tx))
            .ok()?;
        let first = match calls.recv() {
            Ok(Msg::Call(id, ask)) => (id, ask),
            _ => return None,
        };
        log::info!("agent server: first tool call, opening the game");
        Some(AgentServer {
            out,
            calls,
            queue: VecDeque::from([first]),
            job: None,
            heard: heard::Heard::default(),
            said: 0,
            speech_logged: 0,
            changed: 0,
            recording: None,
            lockstep: false,
            wall: 0.0,
        })
    }

    /// Before the game runs: the sound tap.
    pub fn attach<G: Game>(&mut self, app: &mut App<G>) {
        app.ctx.audio.keep_heard();
    }

    /// One frame, before `App::step`: take new calls, gather what was heard
    /// last frame, add the agent's keys to `events`, and reply to a call
    /// that is done. `dt` is the frame's length; the return is how far the
    /// step moves the game on, which is 0 between calls in lockstep.
    pub fn frame<G: Game>(
        &mut self,
        app: &mut App<G>,
        events: &mut Vec<InputEvent>,
        dt: f64,
    ) -> f64 {
        let offline = app.ctx.audio.is_offline();
        if !offline {
            self.wall += dt;
        }
        let from_window = events.len();
        let working = self.step(app, events, dt);
        let game_dt = if self.lockstep && !working { 0.0 } else { dt };
        if offline && game_dt > 0.0 {
            self.wall += game_dt;
        }
        if let Some(rec) = &mut self.recording {
            for (i, e) in events.iter().enumerate() {
                rec.key(
                    self.wall,
                    if i < from_window { "player" } else { "agent" },
                    e,
                );
            }
        }
        game_dt
    }

    /// Works through the calls; true while one still needs game time this
    /// frame.
    fn step<G: Game>(&mut self, app: &mut App<G>, events: &mut Vec<InputEvent>, dt: f64) -> bool {
        loop {
            match self.calls.try_recv() {
                Ok(Msg::Call(id, ask)) => self.queue.push_back((id, ask)),
                Ok(Msg::Hangup) | Err(TryRecvError::Disconnected) => {
                    log::info!("agent server: the client left, closing the game");
                    app.ctx.running = false;
                    return false;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        self.gather(app);

        loop {
            if self.job.is_none() {
                let Some((id, ask)) = self.queue.pop_front() else {
                    return false;
                };
                self.job = self.begin(id, ask, app, events);
                continue;
            }
            let job = self.job.as_mut().expect("a job is running");
            if let Ask::Press { chord, .. } = &job.ask {
                let chord = *chord;
                if job.down {
                    events.push(InputEvent::KeyUp {
                        key: chord.key,
                        mods: chord.mods,
                    });
                    job.down = false;
                    return true;
                } else if job.presses > 0 {
                    events.push(key_down(chord));
                    job.presses -= 1;
                    job.down = true;
                    return true;
                }
            }
            if let Ask::Pad {
                chord,
                how: PadHow::Press(_),
                ..
            } = &job.ask
            {
                let chord = *chord;
                if job.down {
                    events.extend(pad_up(chord));
                    job.down = false;
                    return true;
                } else if job.presses > 0 {
                    events.extend(pad_down(chord));
                    job.presses -= 1;
                    job.down = true;
                    return true;
                }
            }
            // A recording waiting on the sound device: it needs real time,
            // not game time, so lockstep stays held while it waits.
            if let Ask::RecordStart(path) = &job.ask {
                if app.ctx.audio.opening() && job.left > 0.0 {
                    job.left -= dt;
                    return false;
                }
                let path = path.clone();
                let job = self.job.take().expect("a job is running");
                self.record_start(app, &job.id, path.as_deref());
                continue;
            }
            // Judged before this frame runs, so the reply carries every
            // line the waited time produced, and in lockstep no time passes
            // after it.
            let done = match &job.ask {
                Ask::WaitFor { .. } => job.left <= 0.0 || job.found,
                _ => job.left <= 0.0,
            };
            if !done {
                job.left -= dt;
                return true;
            }
            let job = self.job.take().expect("a job is running");
            let mut text = self.heard.take();
            if let Ask::WaitFor { text: want, .. } = &job.ask {
                if !job.found {
                    text = format!("(not heard: \"{want}\")\n{text}");
                }
            }
            if text.is_empty() {
                text = "(silence)".into();
            }
            if !reply(&self.out, &job.id, text, false) {
                app.ctx.running = false;
                return false;
            }
        }
    }

    /// Starts a call. One that needs no game time (listen, screen, quit)
    /// replies now and leaves no job.
    fn begin<G: Game>(
        &mut self,
        id: Value,
        ask: Ask,
        app: &mut App<G>,
        events: &mut Vec<InputEvent>,
    ) -> Option<Job> {
        let mut job = Job {
            id,
            ask: ask.clone(),
            left: PRESS_SETTLE_SECONDS,
            presses: 0,
            down: false,
            found: false,
        };
        match ask {
            Ask::Listen => job.left = 0.0,
            Ask::Screen => {
                let mut text = format!("screen: {}", app.top_name());
                if let Some(phase) = app.top_phase() {
                    text.push_str(&format!(", phase: {phase}"));
                }
                text.push_str(&format!("\nstack: {}", app.stack_names().join(" > ")));
                for line in app.top_lines() {
                    text.push('\n');
                    text.push_str(&line);
                }
                reply(&self.out, &job.id, text, false);
                return None;
            }
            Ask::Quit => {
                app.ctx.running = false;
                reply(&self.out, &job.id, "(quitting)".into(), false);
                return None;
            }
            Ask::Lockstep(on) => {
                self.lockstep = on;
                let text = if on {
                    "Lockstep is on: game time waits between calls. It passes only inside press, hold, release, wait and wait_for."
                } else {
                    "Lockstep is off: the game runs on the wall clock again."
                };
                reply(&self.out, &job.id, text.into(), false);
                return None;
            }
            Ask::RecordStart(path) => {
                // The sound device opens on its own thread after the game
                // window does; a recording started before it is ready
                // would have no sound, so wait for it (see `step`).
                if app.ctx.audio.opening() && self.recording.is_none() {
                    job.left = AUDIO_OPEN_WAIT_SECONDS;
                    return Some(job);
                }
                self.record_start(app, &job.id, path.as_deref());
                return None;
            }
            Ask::RecordStop => {
                let text = match self.recording.take() {
                    Some(rec) => rec.stop(self.wall, Some(&mut app.ctx.audio)),
                    None => "not recording".to_string(),
                };
                reply(&self.out, &job.id, text, false);
                return None;
            }
            Ask::Press { times, settle, .. } => {
                job.presses = times;
                job.left = settle;
            }
            Ask::Pad { chord, how, settle } => {
                ensure_pad(app);
                job.left = settle;
                match how {
                    PadHow::Press(times) => job.presses = times,
                    PadHow::Hold => events.extend(pad_down(chord)),
                    PadHow::Release => events.extend(pad_up(chord)),
                }
            }
            Ask::Hold(chord) => events.push(key_down(chord)),
            Ask::Release(chord) => events.push(InputEvent::KeyUp {
                key: chord.key,
                mods: chord.mods,
            }),
            Ask::Gesture {
                gesture,
                lift: false,
            } => events.push(InputEvent::gesture(gesture)),
            Ask::Gesture {
                gesture,
                lift: true,
            } => events.push(InputEvent::GestureEnd { gesture }),
            Ask::Wait(s) => job.left = s,
            Ask::WaitFor { seconds, ref text } => {
                job.left = seconds;
                job.found = self.heard.contains(text);
            }
        }
        Some(job)
    }

    /// Starts a recording and replies to the call that asked for it.
    fn record_start<G: Game>(&mut self, app: &mut App<G>, id: &Value, path: Option<&str>) {
        let (text, failed) = if self.recording.is_some() {
            ("already recording; record_stop first".to_string(), true)
        } else {
            match record::Recording::start(&mut app.ctx, path, self.wall) {
                Ok((rec, text)) => {
                    self.recording = Some(rec);
                    (text, false)
                }
                Err(e) => (e, true),
            }
        };
        reply(&self.out, id, text, failed);
    }

    fn gather<G: Game>(&mut self, app: &mut App<G>) {
        let ctx = &mut app.ctx;
        let new = (ctx.said - self.said).min(ctx.transcript.len() as u64) as usize;
        self.said = ctx.said;
        let start = ctx.transcript.len() - new;
        let new_speech =
            (ctx.speech_logged - self.speech_logged).min(ctx.speech_events.len() as u64) as usize;
        self.speech_logged = ctx.speech_logged;
        let speech_start = ctx.speech_events.len() - new_speech;
        let sounds = ctx.audio.take_heard();
        let new_changes = (ctx.changed - self.changed).min(ctx.changes.len() as u64) as usize;
        self.changed = ctx.changed;
        if let Some(rec) = &mut self.recording {
            // Screen and phase changes go to the log, never to the agent's
            // ears: `listen` stays what a player hears, `screen` inspects.
            for line in &ctx.changes[ctx.changes.len() - new_changes..] {
                rec.change(self.wall, line);
            }
            for line in &ctx.transcript[start..] {
                rec.said(self.wall, line);
            }
            for ev in &ctx.speech_events[speech_start..] {
                rec.speech_event(self.wall, ev);
            }
            for s in &sounds {
                rec.sound(self.wall, s);
            }
        }
        let want = match &self.job {
            Some(Job {
                ask: Ask::WaitFor { text, .. },
                found: false,
                ..
            }) => Some(text.clone()),
            _ => None,
        };
        let lines = ctx.transcript[start..].iter().cloned().chain(
            sounds
                .iter()
                .map(|s| format!("sound: {}", record::describe_sound(s))),
        );
        for line in lines {
            if want
                .as_deref()
                .is_some_and(|w| line.to_lowercase().contains(w))
            {
                if let Some(job) = &mut self.job {
                    job.found = true;
                }
            }
            self.heard.push(line);
        }
    }

    /// The game is closing: finish a recording, and answer whatever is
    /// still waiting.
    pub fn finish<G: Game>(&mut self, app: &mut App<G>) {
        if let Some(rec) = self.recording.take() {
            rec.stop(self.wall, Some(&mut app.ctx.audio));
        }
        if let Some(job) = self.job.take() {
            let text = self.heard.take();
            reply(
                &self.out,
                &job.id,
                format!("{text}\n(the game closed)"),
                false,
            );
        }
        for (id, _) in self.queue.drain(..) {
            reply(&self.out, &id, "(the game closed)".into(), true);
        }
    }
}

fn key_down(chord: Chord) -> InputEvent {
    let plain = !chord.mods.ctrl && !chord.mods.alt;
    let text = crate::bindings::key_saved_name(chord.key)
        .filter(|n| plain && n.len() == 1)
        .and_then(|n| n.chars().next())
        .map(|c| {
            if chord.mods.shift {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .or((plain && chord.key == Key::Space).then_some(' '));
    InputEvent::KeyDown {
        key: chord.key,
        mods: chord.mods,
        text,
        repeat: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_parse_into_asks() {
        let p = json!({ "name": "press", "arguments": { "key": "Ctrl+Up", "times": 3 } });
        let Ask::Press { chord, times, .. } = parse_call(&p).unwrap() else {
            panic!("a press")
        };
        assert_eq!((chord.key, chord.mods.ctrl, times), (Key::Up, true, 3));
        let w = json!({ "name": "wait_for", "arguments": { "text": "Night ONE", "seconds": 999 } });
        assert_eq!(
            parse_call(&w).unwrap(),
            Ask::WaitFor {
                text: "night one".into(),
                seconds: MAX_WAIT_SECONDS
            }
        );
        assert!(parse_call(&json!({ "name": "press", "arguments": { "key": "nope" } })).is_err());
        assert!(parse_call(&json!({ "name": "fly" })).is_err());
    }

    #[test]
    fn the_listed_tools_match_the_code() {
        let tools = tools();
        let press = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "press")
            .unwrap();
        let props = &press["inputSchema"]["properties"];
        assert_eq!(props["key"]["description"], KEY_NAMES);
        assert_eq!(props["times"]["maximum"], MAX_REPEAT);
        assert_eq!(props["settle"]["maximum"].as_f64(), Some(MAX_WAIT_SECONDS));
        for tool in tools.as_array().unwrap() {
            let call = json!({ "name": tool["name"], "arguments": {} });
            if let Err(e) = parse_call(&call) {
                assert!(!e.starts_with("unknown tool"), "{e}");
            }
        }
    }

    #[test]
    fn a_letter_press_types_its_letter() {
        let down = key_down(Chord::parse("shift+a").unwrap());
        assert!(matches!(
            down,
            InputEvent::KeyDown {
                text: Some('A'),
                ..
            }
        ));
        let ctrl = key_down(Chord::parse("ctrl+a").unwrap());
        assert!(matches!(ctrl, InputEvent::KeyDown { text: None, .. }));
    }

    #[test]
    fn gestures_parse() {
        let flick = json!({ "name": "gesture", "arguments": { "gesture": "2_flick_down" } });
        assert!(matches!(
            parse_call(&flick),
            Ok(Ask::Gesture {
                gesture: crate::touch::Gesture::TWO_FINGER_FLICK_DOWN,
                lift: false
            })
        ));
        let lift =
            json!({ "name": "gesture", "arguments": { "gesture": "hold_up", "lift": true } });
        assert!(matches!(
            parse_call(&lift),
            Ok(Ask::Gesture { lift: true, .. })
        ));
        assert!(
            parse_call(&json!({ "name": "gesture", "arguments": { "gesture": "wave" } })).is_err()
        );
    }

    #[test]
    fn pad_parses_buttons_sticks_and_the_second_layer() {
        let p = json!({ "name": "pad", "arguments": { "button": "RSTICK_LEFT", "bumper": true, "times": 2 } });
        let Ask::Pad { chord, how, .. } = parse_call(&p).unwrap() else {
            panic!("a pad call")
        };
        assert_eq!(chord, PadChord::modified(ControllerButton::RightStickLeft));
        assert_eq!(how, PadHow::Press(2));
        assert_eq!(
            pad_down(chord),
            [
                InputEvent::button(ControllerButton::RightShoulder),
                InputEvent::axis(ControllerAxis::RightX, i16::MIN)
            ]
        );
        let hold = json!({ "name": "pad", "arguments": { "button": "x", "how": "hold" } });
        assert!(matches!(
            parse_call(&hold),
            Ok(Ask::Pad {
                how: PadHow::Hold,
                ..
            })
        ));
        assert!(parse_call(&json!({ "name": "pad", "arguments": { "button": "z" } })).is_err());
    }

    #[test]
    fn lockstep_parses() {
        let on = json!({ "name": "lockstep", "arguments": { "on": true } });
        assert_eq!(parse_call(&on).unwrap(), Ask::Lockstep(true));
        assert!(parse_call(&json!({ "name": "lockstep", "arguments": {} })).is_err());
    }
}

#[cfg(all(test, feature = "testing"))]
mod session_tests;
