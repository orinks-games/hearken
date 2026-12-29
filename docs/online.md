# Verified online runs

A Hearken game can send a player's runs to a server that checks them by
playing them again. The game sends the run's seed and inputs, never its
result. The server replays the inputs with its own copy of the game's
rules, built for WebAssembly, and only the result it computes counts. What
that result is for is the game's choice: a leaderboard, a shared goal for
everyone, a ghost to race, an unlock. Nothing in the engine or the server
library knows any of these.

It is opt-in per game. A game that never turns on the `online` feature or
names no rules crate gets none of it.

There are three parts:

| Part | Where | What it does |
|------|-------|--------------|
| `hearken-replay` | `crates/hearken-replay` | The run file, the `Replayable` trait a game's rules implement, `Recording`, and `export_rules!`, which builds the rules into a WebAssembly module. |
| `ctx.online` | `hearken-app`, feature `online` | Connects the player's account from Settings and sends runs in the background. |
| `hearken-rooms` | `crates/hearken-rooms` | Play between players: rooms with seats, turns the server orders, chat and presence, as a client any game loop can poll. `ctx.rooms` and the Online play screens in `hearken-app` wrap it; see "Play between players". |
| `@hearken/online` | `server/` | The server: replays runs with a game's published modules and hands the verified outcome to the game's handler. One web-standard `fetch(Request)` function, so it runs on Vercel, Netlify, Cloudflare Workers, Deno, Bun or a plain Node server. |

## Putting a game online

### 1. Split the rules into their own crate

The rules are the part of the game that decides the outcome: the
simulation, scoring and randomness, with no screen, sound, speech or clock.
They go in a crate that depends on `hearken-replay` (not on `hearken`), so
it builds for `wasm32-unknown-unknown`:

```toml
# my-game-rules/Cargo.toml
[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
hearken-replay = { git = "https://github.com/orinks-games/hearken" }
serde = { version = "1", features = ["derive"] }
```

The rules implement `Replayable`:

```rust
use hearken_replay::{InputCode, Replayable};

impl Replayable for Dive {
    const RULES: &'static str = "sonar-dive"; // the name runs carry
    const MAX_TICKS: u64 = 20 * 60 * 120;     // the longest run a server replays
    type Input = Control;                      // the game's inputs, as InputCode
    type Context = Setup;                      // a mode, a difficulty: any serde type
    type Outcome = Result;                     // what a run comes to: any serde type

    fn new(seed: u64, setup: &Setup) -> Self { /* ... */ }
    fn step(&mut self, inputs: &[Control]) { /* one fixed step */ }
    fn finished(&self) -> bool { /* ... */ }
    fn outcome(&self) -> Result { /* ... */ }
}

hearken_replay::export_rules!(Dive);
```

`crates/hearken-replay/examples/coin_dash.rs` is a complete small example.

Rules must be deterministic: the same seed, context and inputs give the
same outcome on every platform. In practice:

- Run the simulation in fixed steps, one `step` per tick.
- Take randomness only from the seed.
- Read no clock. Time is ticks.
- Do not iterate a `HashMap` where the order matters; use a `BTreeMap` or a `Vec`.
- Keep `sin`, `cos`, `exp`, `powf` and similar out of anything that decides
  the outcome; they can differ between platforms. Plain `+ - * /` and
  `sqrt` on `f64` are the same everywhere.

The rules are also the referee. A run file can say anything, so `step` must
accept any input at any tick and ignore one the game would not allow then,
instead of relying on the menus to prevent it.

`hearken_replay::assert_replays(&recording)` is the determinism check: it
writes the run to a file, reads it back, replays it and compares outcomes.
Run it in the game's tests for each set of rules before turning them on.
It replays natively, so also verify a recorded run with the built module
once, through `@hearken/online` (`server/test/service.test.js` does this
for the example rules), to catch anything that differs in WebAssembly.

`Recording` gives the rules the context and inputs as the run file carries
them, so a `#[serde(skip)]` field or a lossy `InputCode` is lost in play
too, where a test notices. `Recording::too_long` says when a run has grown
past what a server replays. Rules that change through a shared reference
(`Cell`, `RefCell`) must not be changed through `Recording::sim`.

### 2. Record runs in the game

```rust
use hearken::replay::Recording;

let mut run = Recording::<Dive>::new(seed, &setup)?;
// Each fixed step, with the inputs that arrived on it:
clock.advance(dt, |_| { run.step(&inputs_this_step); });
// Read state for speech and sound through run.sim(), which is read-only:
let depth = run.sim().depth();
```

`Recording` steps the rules and records the inputs at once, so what the
player hears is exactly what will be replayed.

### 3. Turn on the online feature and name the server

```toml
# the game's Cargo.toml
[dependencies]
hearken = { git = "https://github.com/orinks-games/hearken", features = ["online"] }

[package.metadata.hearken]
rules = "my-game-rules"
```

```rust
impl Game for MyGame {
    fn online() -> Option<OnlineConfig> {
        Some(OnlineConfig::new("https://orinks.net/api/games/my-game", "orinks.net"))
    }
}
```

Settings now has an **Online account** row. Choosing it asks the server for
a short code and speaks it, letter by letter; the player enters the code on
the site while signed in, and the game keeps the token it is given. Nothing
is sent until the player has connected an account.

Then, when a run ends:

```rust
let ticket = ctx.online.submit("daily-challenge", &run.to_run())?;
// Later, in update():
if let Some(answer) = ctx.online.result(ticket) {
    match answer {
        Ok(result) => { /* whatever the handler returned, as JSON */ }
        Err(e) => ctx.say(e.spoken(ctx.online.site())),
    }
}
```

`submit` refuses at once, without sending anything, when no account is
connected, when the build has no rules ID, or when eight runs are already on
their way. Every error has a `spoken` line for the player.

### 4. Release

`hearken release` builds the rules crate for WebAssembly first, checks the
module imports nothing and exports what a server needs, and puts it in
`dist/` beside the archive as `<game>-<version>-rules-<id>.wasm`. Its
SHA-256 is the release's **rules ID**, which goes into the game so every run
it records names the module that can replay it.

The module is built with the features the game's own release build turns
on in the rules crate, so the server runs the rules the player played. The
game must depend on its rules crate; a release refuses one that does not.
When one of the game's own crates (a path dependency of the rules crate)
gets other features in the game's build than in the module, because
another crate in the game turned one on, the release names it: check that
none of those features change the rules.

Publish that module on the server. Runs from a build whose module is not
published are refused. Each platform's release builds its own module. The
build writes the workspace, Cargo's home and path dependencies under fixed
names, so the same source usually gives the same module everywhere; but
when the project sets Rust flags of its own (`RUSTFLAGS`, or `rustflags` in
a `.cargo/config.toml`), the release keeps them and leaves the paths as
they are. Publish every module that differs. Flags that could make the
module play differently from the game are refused: a `--cfg`, or flags set
for some targets only (a `[target.…]` section in a Cargo config, or any
`CARGO_TARGET_<TRIPLE>_RUSTFLAGS`).

What a release cannot see is rules code that is itself different for
WebAssembly: `#[cfg(target_arch = "wasm32")]`, a build script that acts
on the target, or a dependency that does either. Keep the rules crate free
of those, and before a release goes online, verify one run the game
recorded with the module in `dist/`, as above.

A release made by `hearken release` never reads `<PREFIX>_ONLINE_URL` or
`HEARKEN_RULES_ID`, with or without rules, so nothing in a player's
environment can point it at another server.

The rules target must be installed: `rustup target add
wasm32-unknown-unknown`, or `targets = ["wasm32-unknown-unknown"]` in the
game's `rust-toolchain.toml`.

### Trying it locally

```sh
cargo build -p my-game-rules --target wasm32-unknown-unknown --release
mkdir -p rules && cp target/wasm32-unknown-unknown/release/my_game_rules.wasm rules/
node <hearken>/server/bin/dev-server.js --rules rules --handlers ./handlers.js
```

Then run a developer build with `<PREFIX>_ONLINE_URL=http://127.0.0.1:8787`
and `HEARKEN_RULES_ID` set to the module's SHA-256 (`sha256sum`). A
developer build reads both when it runs; a release reads neither, so a
player's copy always talks to the game's own server with its own rules ID.
The dev server's page at `http://127.0.0.1:8787/activate` approves a code.

## The run file

A compact binary file, usually a few kilobytes:

```text
"HKRN"               magic
u8                   format version, 1
[u8; 32]             build: the SHA-256 of the rules module that made it
varint + UTF-8       rules: the name the rules go by
u64 little-endian    seed
varint + UTF-8       context, as canonical JSON (sorted keys, no spaces)
varint               ticks: how many steps the run took
varint               how many inputs follow
each input:          varint ticks since the previous input, varint code,
                     varint value (zigzag)
```

Every run has exactly one encoding (no padded varints, no trailing bytes,
canonical JSON), so the SHA-256 of the file is the run's ID. The build is at
a fixed offset, byte 5, so a server picks the module before parsing.

Limits: 4 MiB per file, 1,048,576 inputs, a 64-byte rules name and a 16 KiB
context. A replay also refuses a run longer than the rules' `MAX_TICKS`, a
run whose rules end before its last tick, and one whose inputs run out
before the rules end.

## The rules module

Built by `export_rules!`. It imports nothing and exports (ABI 2; a server
also takes ABI 1 modules, which lack `hearken_play`):

| Export | What it does |
|--------|--------------|
| `memory` | The module's memory, capped at 256 MiB by `hearken release`. |
| `hearken_abi() -> u32` | The ABI version, 2. |
| `hearken_alloc(len) -> ptr` / `hearken_free(ptr, len)` | Room for the host to write a run or request into. |
| `hearken_rules() -> u64` | `{"rules":["sonar-dive"]}`: the rules the module has. |
| `hearken_inspect(run, len) -> u64` | What a run file says about itself: ID, build, rules, seed, context, ticks. Nothing in it is verified. |
| `hearken_verify(run, len, request, len) -> u64` | The run checked against the request, then replayed. |
| `hearken_play(request, len) -> u64` | A match built from a server's turns and played: where it stands, or its outcome once finished (see "Play between players"). |

An answer is a `u64` with a pointer in the high half and a length in the
low half, JSON, freed by the host. The request is
`{"rules":"sonar-dive","seed":"123","context":{...}}`, the seed as a decimal
string. The request's context matches the run's when both mean the same
to the rules: each is read as the rules' `Context` type and written back,
so a handler may send `1` for a float field, `0.1` for an `f32`, and leave
out an `Option` field that is `None`. A field the rules' `Context` does not
have is a mismatch. A verified answer is
`{"ok":true,"run_id":"...","rules":"...","build":"...","seed":"...","ticks":N,"outcome":{...}}`;
a refused one is `{"ok":false,"error":"wrong-seed"}`. The server library
runs each call in a fresh instance, so one run can leave nothing behind for
the next.

## The HTTP protocol

What `ctx.online` speaks, relative to the game's base URL. Any server that
speaks it works; `@hearken/online` is one.

### Connecting an account

`POST activate/start` with `{}` answers:

```json
{ "device_code": "<64 hex>", "user_code": "ABCD-EF34",
  "verify_url": "https://orinks.net/activate", "expires_in": 600, "interval": 5 }
```

An optional `verify_url_complete` is the same page with the code filled in,
such as `https://orinks.net/activate?code=ABCD-EF34`. The game opens it (or
`verify_url` when there is none) in the player's browser, as long as it is on
the game's own server; `www.` and the bare host count as the same server.
Agent sessions never open a browser.

The game speaks the user code and the URL, then sends
`POST activate/poll` with `{"device_code": "..."}` every `interval` seconds:

- `200 {"status":"pending"}`: not yet.
- `200 {"status":"ready","token":"...","name":"Ada"}`: connected. The token
  is handed out once; the device code is spent.
- `410 {"status":"expired"}`: the code ran out.
- `429`: poll more slowly.

The site's own page, where a signed-in player enters the code, is the
site's business. User codes should use letters a voice does not blur (the
library's alphabet leaves out O, 0, I, 1, L, S, 5, Z and 2), and the page
should rate limit attempts.

### Guests

A server whose accounts store has `createGuest` lets players play with no
account. The game turns it on with `OnlineConfig::with_guests()`; the
Online account screen then offers "Play as a guest" beside connecting an
account.

`POST activate/guest` with `{}` answers
`200 {"status":"ready","token":"...","name":"Copper Fox 12","guest":true}`.
The server picks the name, a word from each of two lists and a number
(`server/src/names.js`), and ignores anything the request says, so no
name a player typed can reach a board. New guests are limited per address
per day (`limits.guestsPerDay`, 5), and a store without `createGuest`
answers `404`.

`POST activate/rename`, with the guest's token, answers
`200 {"ok":true,"name":"..."}`: another name from the same lists
(`limits.renamesPerHour`, 20). An account's token gets
`422 {"error":"not-a-guest"}`.

A guest connects an account the usual way, but sends its own token with
`activate/start`. Once the code is approved, the server calls the
service's `onLink({ guest, player })` with the guest's id and the account,
so the game's boards can move the guest's scores, and the guest's tokens
stop working.

### Asking what to play

`POST start?kind=<kind>`, with the bearer token and `{}`, for a kind whose
handler hands out seeds. It answers
`200 {"ok":true,"seed":"<decimal>","context":{...}}` plus any fields of the
handler's own, `404 {"error":"unknown-kind"}` when the handler has no
`start`, and `401` for an unknown token. `ctx.online.start(kind)` sends it;
`Plan::from_answer` reads the answer. See "Choosing seeds" for why a game
would ask instead of working the seed out itself.

### Sending a run

`POST runs?kind=<kind>`, with `Authorization: Bearer <token>`,
`Content-Type: application/octet-stream` and the run file as the body. A
kind is 1 to 32 of `a-z`, `0-9` and `-`, and names one of the game's
handlers.

| Answer | Meaning |
|--------|---------|
| `200 {"ok":true,"run_id":"...","result":...}` | Verified and accepted. `result` is whatever the handler returned. A repeat of the same run by the same player gets the stored answer with `"repeat":true`. |
| `401 {"error":"signed-out"}` | The token is unknown or revoked. The game forgets it. |
| `404 {"error":"unknown-kind"}` | No handler for that kind. |
| `409 {"error":"already-submitted"}` | Another player already sent this exact run for this kind. |
| `413 {"error":"too-large"}` | Over 4 MiB. |
| `422 {"error":"<code>","message"?:"..."}` | Refused: `unknown-build`, a verification code (`wrong-seed`, `wrong-context`, `unfinished`, `too-long`, ...), or a handler's own refusal with a line for the player. |
| `429 {"error":"rate-limited"}` | Too many runs; the game says so. |
| `503 {"error":"unavailable"}` | The server is broken or down. |

### Reading

`GET <kind>/<path...>` reaches the handler's `read`, when it has one: a
leaderboard's top ten, a ghost to download, an event's total. The token is
optional there. `ctx.online.read("<kind>/<path>")` sends it, with the token
when an account is connected, and its answer is the whole JSON body.

### Synced files

A server given a `saves` option keeps a copy of a game's save with each
account, so progress follows the player to another computer. The game seals
the file before it leaves (`Vault::seal_bytes`), so the server never reads
it, and opens what comes back with the same key (`Vault::open_bytes`). All
three calls need an account's token; a guest gets `403
{"error":"account-needed"}` unless the server allows guests.

| Call | Answer |
|------|--------|
| `GET saves/<name>/head` | `200 {"ok":true,"account":"<id>","save":{"revision":7,"hash":"<sha256>","bytes":1234,"format":3,"at":<ms>} \| null}` |
| `GET saves/<name>` | `200 {"ok":true,"revision":7,"hash":"...","format":3,"content":"<base64>"}`, or `404 {"error":"no-save"}` |
| `POST saves/<name>` with `{"base":7,"format":3,"hash":"<sha256 of the bytes>","content":"<base64>","card":{...}}` | `200 {"ok":true,"revision":8}` |

An upload names the revision it was made from (`base`, 0 for none). If the
account has moved on, it is refused with `409 {"error":"stale","revision":9}`:
the game downloads that revision, merges it into its own, and uploads again,
so two computers never overwrite each other unseen. An upload whose bytes
are the latest revision's answers that revision. Other refusals: `413
too-large`, `422 bad-save` (the hash does not match), `422 not-sealed` (a
plain file where the server wants sealed ones), `429 rate-limited`.

`format` is the version of the file's layout; a game never merges or
replaces a copy from a newer one. `card` is optional public facts about the
save (bests, counts), shaped by the server's `card` check and handed to its
`onSave`; the server does not keep it.

On the game's side, `hearken::sync::FileSync` drives these calls as an
explicit state machine (`SyncState`): it asks for the file's bytes when it
needs them (`Need::Export`), hands over the account's copy to merge
(`Need::Merge`) together with the base, the last copy this computer and the
account agreed on (kept sealed in the vault as `sync-<name>-base`), so the
game can merge three ways, and stops at `NeedsChoice` the first time an
account meets a computer that already has progress of its own. It fetches
the account's copy first and asks only once that copy opens here, so a
developer build meeting a release's save is never asked. The answer is kept
as soon as it is given: Combine remembers the account even if the merge or
upload does not finish, and Keep apart turns syncing off. A file with
no progress never goes up to an empty account. When the server no longer
knows the token, the sync stops with `SyncEvent::SignedOut` for the game to
tell the player. `hearken::sync::testing::FakeSaves` answers the routes in
memory for tests.

## Play between players

For a shared map with movement, nearby players and saved positions, see
[Shared zones](zones.md). A game can offer both zones and turn-based rooms.

For continuous co-op with shared inventory, server-pushed updates, scoped
text and voice, see [Live worlds and radio](live.md). The sample game
uses the same account to sign in to a live world.

A match between players is one run with a seat on each input, ordered by
the server. Nothing new is trusted: the server replays the match with the
game's published rules module exactly as it replays a solo run, and only
what it computes counts. It is opt-in per game, on top of verified runs:
the game's server gains a rooms store and room kinds, and the game turns
on `with_rooms()`.

| Part | Where | What it does |
|------|-------|--------------|
| `Seat`, `Seated<I>` | `hearken-replay` | A seat (0 to 15) in the top 4 bits of an input code; `Seated::Left` when a seat leaves. |
| `hearken_play` | the rules module (ABI 2) | Builds a run from a server's turns and plays it: where the match stands, or its outcome. |
| rooms routes and store | `@hearken/online` | Rooms with invite codes, seats, phases and an ordered event log; turns stamped with the sender's seat. Channels and direct rooms for chat, with history, mutes, blocks and reports. |
| `hearken-rooms` | `crates/hearken-rooms` | The client: `Rooms` (requests on worker threads, polling), `Match<R>` (the rules stepped in server order). No `Ctx`, so a game with its own screens embeds it. |
| `ctx.rooms` and screens | `hearken-app`, feature `online` | The Online play menu, the Room screen, the My games list and the Players list, ready made, and the chat keys that work from any screen. |

### How a match works

1. A player creates a room of a kind and hears its six-letter invite code,
   from the same voice-safe alphabet as connect codes (no O, 0, I, 1, L,
   S, 5, Z, 2). Others join by code, or "Play with anyone" joins the first
   open room of that kind still waiting and makes one when none is. Each
   member takes the next seat, 0 upward.
2. When every seat is filled, or the host starts with at least the
   minimum, the server asks the kind's handler for the seed and context,
   as it does for a solo run. The seed is the server's, so no player can
   prepare the match.
3. A move is a list of inputs, as the game's `InputCode` encodes them. The
   client posts it; the server stamps each code with the player's seat,
   appends it to the room's log with the next sequence number, and
   answers with that number. Every client, the mover included, applies the
   turns in server order, one `Recording::step` per turn. The rules are
   the referee: a move from the wrong seat, or one the rules do not allow,
   is stepped and ignored, as a hand-written run file would be.
4. After each turn the server replays the log through `hearken_play`
   (when the handler asks for `progress`) and keeps the outcome so far as
   the room's snapshot, so a list of games can say whose move it is
   without a client replaying anything. When the rules report finished,
   the match is over: the handler's `accept` gets the verified outcome and
   the seat list, and the room is read-only.
5. A player who leaves a match in play forfeits: the rules see a
   `Seated::Left` input for that seat and decide what it means. A player
   who merely closes the game keeps the seat, and carries on from My games
   a day later: the client reads the log from where it left off.

A room is an explicit state machine. Its phase is on the room record and
changes only through one transition:

| Phase | Enters on | Leaves on |
|-------|-----------|-----------|
| `waiting` | create, or find with no open room | start, the last seat filled, the last member leaving, the idle limit |
| `playing` | start by the host, or the last seat filled | the rules finishing, the idle limit |
| `finished` | the rules report finished (a turn, a seat leaving) | never |
| `closed` | a waiting room emptied or sat idle | never |
| `abandoned` | a match nobody moved in for the idle limit | never |

A turn, chat line or finish on a room that is not playing is refused as
`409 wrong-phase`, naming the phase, never dropped.

### Rules for a match

Rules that want more than one player take `Seated<Move>` as their input
and read the seat:

```rust
impl Replayable for Pebbles {
    type Input = Seated<Take>;
    fn step(&mut self, inputs: &[Seated<Take>]) {
        for input in inputs {
            match *input {
                Seated::Left { seat } => self.winner = Some(other(seat)),
                Seated::Input { seat, input } if seat == self.turn => self.take(input),
                Seated::Input { .. } => {} // not their move: ignored
            }
        }
    }
}
```

Nothing else in `Replayable` changes; `Recording` and `assert_replays`
work as they do. `hearken_replay::pebbles` is the whole of a two-player
game (take 1 to 3 from a pile; whoever takes the last pebble loses) and the
pattern to copy. An outcome that carries `next_seat` (the seat to move) and
`summary` (one line per seat) lets the engine's My games list say "Pebbles
with Bo: your move, 7 left" without knowing the game.

Codes above 4,094 cannot be seated: a seated run's codes are 12 bits, and
4,095 is `Left`.

### The client

`hearken_rooms::Rooms` sends requests from worker threads and answers
through tickets, as `ctx.online` does; `update` collects the answers, polls
the rooms the game is watching (every 2 s, then every 10 s after a minute
without a change) and says what changed as `Notice`s: new events, a changed
room, a new phase, the connection lost or found. `Match<R>` keeps a
`Recording<R>` in step with a room: `post` sends the player's inputs,
`apply_all` or `apply_next` steps the turns the server ordered, and `sync`
says where the recording stands (`Idle`, `Posting`, `Behind(n)`).

```rust
let mut game = Match::<Pebbles>::new(&room.info)?;   // from the room's seed and context
game.post(&mut ctx.rooms, &id, &[Take(2)])?;         // my move, applied when the server orders it
game.update(&mut ctx.rooms);                          // the answer: ordered, or refused once
for turn in game.apply_all(ctx.rooms.room(&id)?) {    // every turn read but not applied, in order
    speak(turn.seat, &turn.inputs, game.sim());
}
```

In `hearken-app` the client is `ctx.rooms`, polled by the app and on the
same token as `ctx.online`; a screen takes `ctx.take_room_notices()` in its
`update`. A game describes a kind once and pushes the Online play menu:

```rust
ctx.push(OnlinePlayScreen::new(RoomKind::new(
    "pebbles", "Pebbles", &Setup { pile: 10 },
    |ctx, id| ctx.push(PebblesMatch::new(id.clone())),
)));
```

The menu offers Create a game, Join with a code, Play with anyone and My
games, or to connect an account first. The Room screen speaks the invite
code, the players as they arrive, Start for the host, and the result once
the match is over; the game's own screen, opened by the closure, plays the
match. `template/src/online.rs` is the whole of it for Pebbles. A game
with its own screens (one that does not use `hearken-app`) uses
`hearken-rooms` directly with its own token.

### Chat

A line of chat is a room event like a turn, kept in the same log and read
back with it. In `hearken-app` every game with rooms has it without
writing anything: T opens a one-line field that sends to the room in
focus (the last room a screen watched: the Room screen, the match
screen), Enter sends, Escape drops it; Shift+T reads the chat back,
newest first, one line per press. Lines from other players arrive as
"Bo: nice move", queued behind what is being said, under the Chat row of
Settings: every line, a sound for each, or off (reading back still works).
Three or more at once are told as "3 new chat lines." With no room in
focus the keys do nothing and belong to the game. The Room screen also
has Say something, and Mute or report a player: the other players, each
with Mute, Block and Report. Block and Report ask first; a report also
mutes the player.

While the lobby's `hold` is true (a timed run) the chat waits too: lines
that arrive are kept and said once it ends, after any notices, and the
chat keys do nothing and say nothing. Where that stands is the quiet, an
explicit state (`Quiet`: open, held) logged as `[quiet] open -> held`; a
line is `waiting`, `held`, `said` or `counted` (`[chat] line 4: held ->
said`).

A game whose keys clash moves them, or takes them over:

```rust
fn chat() -> Option<ChatConfig> {
    Some(ChatConfig {
        say: Some(Chord::alt(Key::C)),
        read: None,
        list: Some(Chord::plain(Key::F4)),
        ready: |kind| match kind {
            "parlor" => vec![ReadyLine { id: "hello", text: "Hello.".into() }],
            _ => vec![ReadyLine { id: "gg", text: "Good game.".into() }],
        },
        guests: |kind| if kind == "parlor" { GuestChat::None } else { GuestChat::Ready },
        rules: Some("Chat rules: be kind, no personal details."),
        max_chars: 120,
        ..Default::default()
    })
}
```

`list` opens the chat list (`screens::ChatListScreen`): the room in
focus, else the lobby's channel. It is Say something, the lines newest
first (Enter on one opens its speaker: mute, block, or report that line,
sent with the lines around it), and Players at a table. `ready` gives a
kind's ready lines, matching the server kind's `quick`: Up and Down in
an empty field choose one, and each player hears it in their own game's
words. `guests` says what a guest may send (`All`, `Ready`, `None`),
matching `guest_chat`. `rules` is agreed to once per account, before the
first typed line. A game that needs different keys on different screens
overrides `Game::chat_for(ctx, top)`; it defaults to `chat()`.
`screens::MutesScreen`, in Settings, Online as Blocked and muted
players, lists them and lets one back.

`say: None` or `read: None` leaves that key to the game, which calls
`ctx.open_chat()` and `ctx.read_chat_back()` itself; `spoken: false`
leaves speaking lines to the game, which reads the `Chat` events in
`take_room_notices` (`Event::chat_line` gives the spoken form). `None`
from `chat()` turns the engine's part off altogether.

Beyond a match, a kind with `seats` but no `rules` is a channel: a room
that is `open` as soon as it is made, where members come and go and only
chat is posted. `rooms.channel(kind, name)` joins the channel of that
name, made the first time anyone asks for it, and a channel first watched
reads its last 20 lines rather than its whole log; a named channel never
closes, and keeps its lines for the kind's `history` (a week by default).
`rooms.direct(kind, handle)` finds or makes the two-member room with
another player, for a kind with `seats: {min: 2, max: 2}`; it is on both
players' lists, and closes when either leaves. Players are known to each
other by `handle`, a short stable id on every member and chat event, never
the account id. A host whose account ids appear anywhere public passes the
service a secret `handleKey`, so a handle cannot be worked out from an id;
set it once, since changing it changes every handle and the mutes kept by
them. `rooms.set_mute(handle, MuteMode::Mute)` leaves that
player's lines out of what this player reads, in every room, without
telling them; `Block` does that both ways and keeps the two out of each
other's direct rooms and Play-with-anyone games, hides each from the
other in every list and channel, and ends the blocker's friendship and
invites with them; `rooms.report_line(id, handle, seq, note)` hands that
player's recent lines in the room, and the lines around `seq`, to the
server's `report` hook, and `rooms.report_player(handle, note)` reports a
name met outside a room. A line may carry a `tag` (`say_tagged`), a short line about
the sender spoken with their name ("Ada, Lake Road: ..."), for a game that
wants a place or a role on each line.

### The lobby

Beyond one room, a game can show who is online, let players invite each
other to a match, keep a list of friends, and tell the player what
happened wherever they are. The client sends a pulse once a minute (every
10 s while a lobby screen is open): where the player is, and who may see
them. The answer lists who is here, the player's friends, invites, their
own matches waiting or in play, and open tables, and the client turns
what changed since the last pulse into `LobbyNotice`s: `Arrived` (the
first pulse: "2 games wait on you. 4 players here."), `Invited`,
`Answered`, `SatDown`, `YourMove`, `FriendHere` and `OpenTable`, plus
`ChannelLine` (a new line in a channel the game named) and `Standing`
(the host's line about the player's chat, always said).

A game opts in with `Game::lobby`:

```rust
fn lobby() -> Option<LobbyConfig<Self>> {
    Some(
        LobbyConfig::new(|ctx| vec![pebbles::room_kind()])
            .key(Chord::plain(Key::F3))
            .whereabouts(|ctx, top| Whereabouts::here())
            .hold(|ctx, top| top == "my_game_run"),
    )
}
```

The engine then keeps the pulse going while the player is online, speaks
each notice once with a cue behind what is being said, and lets the key
reach the newest (Go there, Later, No). `hold` keeps notices back while
it is true, so nothing talks over a timed run; they are said once it is
false. A notice is an explicit state (`NoticeState`: waiting, held, said,
kept, done), logged as `[notice] 3 invited: waiting -> said`. Moves and
seats at the table the player is at are never notices. `go` takes the
player to a match when they need to leave where they are first. The
screens are in `screens::lobby`: `PlayOnlineScreen` (Who's here,
Invites, Friends, Notices, then each kind's Online play menu), the player
lists, one player (Invite, Add or Remove friend, Mute or Unmute, Block,
Report), invites and notices. `.channel(Channel { kind, name, label })`
gives the game a channel: a row first in Play online ("Parlor, new
lines, 3 here") that opens its chat list, and away from it one notice
("Bo spoke in the Parlor.") at most every 15 minutes. Settings, Online gains Online notices
(all, friends and my games, off) and Show me as here (everyone, friends
only, nobody); the first time a player is listed they hear so once.

Presence is kept in the server's memory, never stored: a player is away
once no pulse has come for 2 minutes, and a pulse with `state: "away"`
(sent on quitting) drops them at once. Friends are one-sided: adding
someone does not ask or tell them, and "friends only" shows the player to
the players they added. Guests are listed like accounts. An invite lapses
after three days unanswered; the sender hears the answer once. Mutes and
blocks apply: a muted player's invites do not reach the player, and a
blocked pair never sees each other. An invite to a player who blocked the
sender is answered as sent and never reaches them, so a block cannot be
found out by inviting.

### The rooms protocol

Relative to the game's base URL, with the bearer token on every request.
`{ok:true, room}` carries the room as the player sees it (other players'
ids are not sent).

| Route | What it does |
|-------|--------------|
| `POST rooms?kind=K` `{context?, open?}` | A new room with an invite code; the player takes seat 0 as host. `open` lists it for `find`. |
| `POST rooms/join` `{code}` | The next seat in that room. `404 unknown-code` (also when someone there blocked the player), `403 blocked-at-table` (the player blocked someone there), `409 full`, `409 started`. The last seat starts the match. |
| `POST rooms/find?kind=K` | Joins the oldest open room of that kind with a free seat, or makes one. Never seats two players who have blocked each other. |
| `POST rooms/find?kind=K&name=N` | Joins the channel of that kind called `N`, made the first time anyone asks. `422 not-a-channel` for a kind with rules. |
| `POST rooms/direct?kind=K` `{handle}` | The two-member room of that kind with the player whose handle this is, found or made (they are seated too). `404 unknown-player`, `403 blocked`, `422 not-direct` for a kind that is not two seats without rules. |
| `GET rooms` | The player's rooms, newest first, each with `unread`: events since the player last read it. |
| `GET rooms/<id>?after=<seq>` | The room, the events after `seq` (`more` when there are over 500), presence, and `read_to`, the last seq the page covered. The client's poll; it marks the room read. |
| `GET rooms/<id>?last=N` | The room and its last `N` events the reader hears (at most 100), oldest first, with `first_seq`, the earliest seq looked at; `&before=<seq>` pages back from there, and `more` says whether there is more to page. `&only=chat` counts and returns chat lines alone. For a channel's history. |
| `POST rooms/<id>/start` | The host starts with at least `seats.min` filled. `403 not-the-host`, `422 not-enough-players`. |
| `POST rooms/<id>/events` | One event: `turn {inputs:[[code,value],...]}`, `chat {text, tag?}` or `chat {quick}` (one of the kind's ready lines), `leave`, or `finish`. Answers `{seq}`. `leave` frees a waiting seat, forfeits a match in play, leaves a channel, closes a direct room, and drops a room that is over from the player's list. |
| `POST rooms/<id>/report` `{handle, seq?, note?}` | Hands that member's last 20 lines in the room, the line `seq` and up to 10 lines either side from anyone, with the note, to the service's `report` hook, and mutes the player (unless already blocked). 5 an hour. Answers `{lines, marked, muted}`. |
| `POST rooms/report` `{handle, note?}` | Reports a player met outside a room: the name and note, no lines. Mutes them too. |
| `POST rooms/pulse` `{state, game?, place?, show, heard?}` | The lobby's pulse. `state` is `here`, `playing`, `table` or `away`; `show` is `everyone`, `friends` or `nobody`; `heard` lists invite ids the player has had; `channels` lists up to 4 `{kind, name}` to report on. Answers `{you, state, here, friends, invites, rooms, open, channels, standing, every}`: players `{handle, name, guest, state, game, place, friend, muted}`, channels `{kind, name, here, last:{seq, name, handle, at}}`, `standing` from the service's `standing` hook (`{chat, until, message}`), invites `{id, kind, from, to, state, at, changed_at, mine, room}`, the player's matches as `GET rooms` gives them, open tables `{room, kind, code, host, since}`, and `every`, the seconds to the next pulse. |
| `POST rooms/invites` `{kind, handle}` | Invites that player to a match of that kind. `404 unknown-player`, `422 too-many` (20 waiting at once), 30 an hour. Across a block it answers as sent and is never delivered. |
| `POST rooms/invites/<id>` `{answer}` | `accept` (the invited player: makes the match with both seated and starts it, answering `{room}`), `decline`, or `withdraw` (the sender). `409 invite-over`, `403 not-yours`. |
| `POST rooms/friends` `{handle, friend}` | Adds or removes a friend. The other player is not told. |
| `GET rooms/mutes` | Who the player has muted or blocked: `{mutes:[{handle, mode, name}]}`. |
| `POST rooms/mutes` `{handle, mode}` | `mode` is `mute`, `block` or `none`. The other player is not told. A block closes any direct room between the two, removes the friend, and withdraws the blocker's invites to them; a line posted to a direct room across a block is `403 blocked`. |

A room is `{id, kind, code, name, direct, phase, open, seats:{min,max},
host, members, you, seed, context, seq, snapshot, result, updated_at,
turn_started_at}`; `seed` is a decimal string once playing, `you` the
reader's seat, `members` `{seat, name, handle, guest, here, left}` with
`here` true for a member who polled in the last 30 s. Phases are
`waiting`, `playing`, `finished`, `closed`, `abandoned`, and `open` for a
channel. Events are `{seq, type, at, ...}`: `join` and `leave` (`seat`,
`name`, `handle`), `start` (`seed`, `context`, `build`), `turn` (`seat`,
`inputs`), `left` (`seat`, `reason`: `left` or `turn-limit`), `chat`
(`seat`, `name`, `handle`, `text`, `tag?`, `quick?`). Chat lines are at
most 200 characters (less with the kind's `chat_limit.max_chars`) and tags 64, cleaned of control and invisible characters
before they are stored, 10 a minute per player unless the kind says
otherwise (`chat_limit`); a line that comes too soon is `429 too-fast`,
and one the screen turns away is `422 screened` with a line for the
player, or the screen's own code. A guest's typed line in a kind with
`guest_chat: "quick"` is `403 guests-quick`. A reader's own mutes and
blocks, and anyone who has blocked them, are left out of the events they
read, and out of a channel's members, joins and leaves. A
channel member not seen for 15 minutes (`channelAwayMs`) gives up the
seat, logged as a `leave` with `reason: "away"`; the next read is `403
not-a-member`, and the game joins again. A named channel never closes,
whatever its kind's `idle_limit`. A room
takes 60 events a minute per player, and a player holds at most 20 rooms
that are not over.

### The play request

`hearken_play` takes `{rules, seed, context, turns:[{seat, inputs:[[code,
value],...], left?}], finish}` and builds the run itself: one tick per
turn, each code stamped with its seat, `left` as the `Left` input for that
seat. It answers `{ok:true, rules, seed, ticks, finished, outcome}` with the
outcome so far, or `{ok:false, error}`: `unfinished` when `finish` is set
and the rules have not ended, `too-many-ticks`, `bad-seat`, `bad-code`.
The server, not the module, decides which seat sent what, so the request
is the record of the match and no player can move for another.

### Room kinds on the server

A kind with rooms is a handler with `seats`:

```js
pebbles: {
  rules: "pebbles",
  seats: { min: 2, max: 2 },
  progress: true,                // replay after each turn: whose move, in the snapshot
  turn_limit: 3 * 86_400,        // seconds a seat may hold its move, else it is `left`
  idle_limit: 30 * 86_400,       // seconds without a move before the match is abandoned
  async start({ kind, room, players, context }) {
    return { seed: randomSeed(), context: { pile: context?.pile ?? 10 } };
  },
  async accept({ kind, room, players, verified }) {
    const winner = players.find((p) => p.seat === verified.outcome.winner);
    await ratings.record(winner, players);
    return { winner: winner?.name };   // the room's `result`, for every player
  },
},
```

`start` runs once, when the room starts; its context is what the rules
play from, whatever the creator sent. `accept` runs once, after the rules
finish, with `verified` from the full replay (`run_id`, `build`, `ticks`,
`outcome`) and `players` as `{seat, id, name, guest, left}`. `turn_limit`
needs `progress`, since the server must know whose move it is.

A channel is a kind with `seats` and no `rules`:

```js
lobby: {
  seats: { min: 1, max: 200 },         // up to 500 in a channel
  history: 7 * 86_400,                 // seconds a line is kept; 0 keeps none
  chat_limit: { per_minute: 20, gap: 3 }, // and at least 3 s between a player's lines
  idle_limit: 0,                       // a named channel stays open; 0 is never
  quick: { hello: "Hello." },          // ready lines: id and the line a server keeps
  guest_chat: "none",                  // "all", "quick" (ready lines only) or "none"
},
dm: { seats: { min: 2, max: 2 }, history: 7 * 86_400 },
```

The service takes a `rooms` store (`memoryRooms()` for one process; a
real one mirrors its guarantees, above all that `append` gives one `seq`
per event with no gaps, and that `prune` keeps the numbering), an
optional `screen({text, tag, quick, player, room})` that may refuse a chat line
(`false` or a line for the player answers `422 screened`; `{code,
message}` answers with the game's own code, `muted` say), and an optional
`report({reporter, about, room, lines, context, marked, note, at})` that
takes a player's report of another with that player's last lines in the
room and the lines around the one marked, and an optional
`standing(player)` answering `{chat, until, message}` for a host that
keeps warnings and chat bans (`message` is heard once; the host clears it).
`server/examples/handlers.js` has the Pebbles kind, a `lobby` and a `dm`,
and the dev server offers them with `memoryRooms()`.

## Writing a server

```js
import { createService, publishedRules, refuse } from "@hearken/online";

const service = createService({
  rules: publishedRules([{ bytes: moduleBytes }]), // the published builds
  accounts,  // players and tokens
  runs,      // run claims, for idempotency
  limiter,   // rate limits
  basePath: "/api/games/my-game",
  handlers: {
    "daily-challenge": {
      // What the run must have started from. The server decides, never the run.
      async expect({ run, player }) {
        const seed = await seedFor(today());
        return { rules: "sonar-dive", seed, context: { mode: "daily" } };
      },
      // The verified outcome. Store it, and answer the game.
      async accept({ player, verified }) {
        const rank = await board.record(player, verified.outcome.depth);
        return { rank, of: await board.size() };
      },
      async read({ path }) { return board.top(10); },
    },
  },
});

export default { fetch: (request) => service.fetch(request) };
```

Make `accept` safe to run twice for one run: if storing its reply fails
(the database is briefly down), the claim is kept, but it frees after a
couple of minutes like any claim with no reply, and the run could be sent
again. Keeping a player's best result, or keying what it stores by
`verified.run_id`, makes a second count harmless.

Synced files are one more option:

```js
saves: {
  store,                       // memorySaves(), or the host's database
  files: { records: { sealed: true, maxBytes: 512 * 1024, card: (card) => checkCard(card) } },
  guests: false,               // guests get 403 account-needed
  onSave: async ({ player, name, revision, card }) => saveCard(player, card),
},
```

A store has `head(player, name)`, `read(player, name)` and `write(player,
name, { base, format, hash, content, bytes, at })`, which answers `{ revision }`
or `{ stale: true, revision }`. The base check and the new revision must be
one transaction. `saves` is a reserved route, so no kind may use the name.

A handler can also have `start({ kind, player })`, which answers
`POST start` with the seed and context to play (see "Choosing seeds").

By default a handler refuses a run file another player already sent for the
same kind (`409 already-submitted`), whichever published build the copy
names. That stops only a copy of what was played:
adding an input that changes nothing (a key let go that was never pressed)
makes a different file with the same outcome. Binding runs to players is
done with seeds, below. A handler that refuses nothing can set
`copies: "allow"`, as a turn-based game where two players can honestly make
the same moves from the same seed may want.

### Choosing seeds

The handler decides what a run must have started from, and how it does
decides what a cheat can do:

- **A seed anyone can compute** (a hash of the date, as Wicket's offline
  challenges use): simple, and the game works offline. But anyone can work
  out any day's course ahead of time and have a program find the perfect
  run, and a run one player made can be resubmitted by another with a
  harmless input added.
- **A secret shared seed, revealed when its period begins**: the handler's
  `start` returns HMAC(secret, "daily:<day>") and `expect` checks it. Every
  player still plays the same course, and nobody can prepare for a day
  before it starts. Copying a run within the day is still possible.
- **A seed of the player's own**: `start` returns HMAC(secret,
  "<kind>:<player id>:<period>"). A run made by anyone else started
  somewhere else, so it can never pass as this player's. Players no longer
  share a course, which suits personal bests and unlocks more than a
  ranked board.

`server/examples/handlers.js` has one kind of each.

`accounts`, `runs` and `limiter` are small interfaces, so any storage
works. `server/src/memory.js` implements all three in memory and says what
each method must guarantee; a real store mirrors it:

| Interface | Methods | Guarantee |
|-----------|---------|-----------|
| `accounts` | `player(token)`, `startActivation({ clientKey, machine })`, `pollActivation(deviceCode)` | Tokens and device codes stored only as SHA-256 hashes; a token handed out once. |
| `runs` | `claim(key, record)`, `complete(key, claim, reply)`, `release(key, claim)` | `claim` is atomic: of two claims of one key at once, one wins. |
| `limiter` | `allow(key, limit, windowMs)` | A count per key per window. |

### Hosting

- **Vercel or Next.js** (the Freight Fate driver board's setup):
  `server/examples/vercel-next/route.js` is a catch-all route,
  `app/api/games/[game]/[...path]/route.js`, with Convex behind the three
  interfaces. Use the Node runtime and pass `workerReplay()` from
  `@hearken/online/node` for a hard time limit on each replay.
- **Cloudflare Workers**: `server/examples/cloudflare/worker.js` imports the
  `.wasm` modules directly and keeps state in a Durable Object, D1 or KV.
- **Netlify, Deno, Bun**: each takes a `fetch(Request)` function as is.
- **Your own server or a VPS**: `serve()` from `@hearken/online/node` runs
  the service on Node's own HTTP server; `rulesFromDir()` loads every
  module in a folder.

The activation rate limit is per client address. By default that is the
last `X-Forwarded-For` entry, the one the nearest proxy added; any earlier
entry is whatever the client sent. Vercel and Netlify set the header
themselves. On Cloudflare pass `clientKey: (r) =>
r.headers.get("cf-connecting-ip")`, and behind a chain of proxies pass a
`clientKey` that picks the hop you trust.

A published module keeps accepting runs until it is taken out of the
published list. To retire a build whose rules had a bug, unpublish its
module; its players' runs are then refused as `unknown-build` until they
update.

A replay is usually milliseconds, but a long run costs more. `MAX_TICKS`
bounds it; on Node, `workerReplay({ timeoutMs })` stops one that runs over.
Hosts without worker threads (Cloudflare Workers) rely on the platform's own
CPU limit.

## What it protects against

| Cheat | Result |
|-------|--------|
| Edit a result in a save or the request | Ignored: the server never reads a result from the game. |
| Hand-craft a run file | Its outcome is whatever the inputs really produce: that is playing the game. |
| Use a modified build | The server replays with its own published copy of the rules, so the build's changes do nothing. A run naming an unpublished module is refused; a modified build can still name a published one, which is harmless for the same reason. |
| Replay an old day's seed for today | The handler supplies the seed, not the run. |
| Prepare a day's perfect run in advance | Stopped when the handler's seed comes from a secret and `start` reveals it only when the day begins. |
| Send the same run twice, or flood | Run IDs make repeats harmless; tokens are rate limited. |
| Submit another player's run | Stopped when each player is given a seed of their own. With a shared seed, a byte-for-byte copy is refused, but a copy with a harmless input added is not. |
| A run that takes forever to replay | Refused above `MAX_TICKS`; stopped by the time limit on Node. |

Accepted limits, which no replay can close:

- **Bots and tool-assisted play.** A replay proves the inputs produce the
  result, not that a person typed them. Input timing checks in a handler,
  reports and moderation are the answer for a small community.
- **Shared accounts.** An account policy matter.
- **Copied runs on a shared seed.** Nothing in a run proves who played it.
  When every player gets the same seed, a player can send another's run
  (with a harmless input added) and tie their score. Seeds of each player's
  own close this, at the cost of a shared course.
- **A compromised server.** It can tell the player anything in its refusal
  messages, and send the connect flow to a page of its own. The game
  speaks only cleaned text (no control or invisible characters), and only
  a code page on the game's own host, but trusts the server it names.
- **Phished codes.** An attacker could talk a player into entering the
  attacker's connect code, which connects the player's account to the
  attacker's computer. This is the nature of code sign-in, as on a TV; the
  site's connect page should say which game is asking.
