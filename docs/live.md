# Live worlds and radio

A host owns one world. Players send actions. The host checks each action,
saves the result and sends each player their own view. The game can keep
inventory, jobs, vehicle assignments and other state while nobody is
connected. The host can also decide which players are close enough to
hear each other.

Use [rooms](online.md#play-between-players) for saved conversations,
friend lists, invitations and replay-verified matches. Use [shared
zones](zones.md) for the existing HTTP tile map. A live world can share
accounts with both. Each game's live rules still have to define what a
player may do, who can join and what information a player may see.

## Start a new project

In Hearken Studio choose File, New game, Multiplayer. The matching CLI
command is `hearken new river-crew --template=multiplayer`. The generated
game has `live` and `lobby` enabled. In a Menu project the same features
are optional. The Blank project keeps its single screen.

Use a Hearken checkout with the sample server and Node 24. From the
checkout, run `rustup target add wasm32-unknown-unknown` and
`npm ci --prefix server --omit=dev` once. In the generated game folder
run `node tools/play-pair.mjs "path/to/hearken"` to build the game and
start the two windows. The game folder's `MULTIPLAYER.md` gives the
controls and the game's own environment variable names.

The generator normally points Cargo at the engine's main branch. To try
an unpublished engine, set `HEARKEN_NEW_ENGINE_DIR` to the full checkout
path before launching Studio or running `hearken new`. The new manifest
uses a local path and the launcher can find the server without an argument.
This path is specific to your computer. Replace it with a shared dependency
before sharing the project. Clearing the variable affects future projects.

## Try Harbor relay

### Two windows on one Windows PC

Use Node 24. With the repository toolchain and the
`wasm32-unknown-unknown` target installed, run from the checkout root.

```sh
npm ci --prefix server
cargo build --locked -p hearken-replay --example pebbles --target wasm32-unknown-unknown --release
cargo build --locked -p hello-hearken --features live,lobby
node server/bin/harbor-pair.js
```

Choose Harbor relay in both windows. Press R to identify Alex or Lee.
Switch with Alt+Tab. Only the foreground player can use the microphone.
Try the same delivery with both windows, then close both to stop the
loopback service. The game and settings stay under `target/harbor-pair`.
SQLite keeps deliveries, positions, cargo and world moderation between
sessions. Lobby presence, friends, invitations and Pebbles matches in this
local example last until both copies close.

Both windows use isolated settings and locks. The launcher sets
`HELLO_HEARKEN_TEST_PROFILE` for each player. Unsealed debug builds with
`live` accept names of 1 to 24 ASCII letters or digits. The name appears in
the window title. The server listens only on loopback port 29743.

### Single window with account activation

Use a development checkout with Rust and Node 24. From the repository
root, install the server dependencies and start a loopback server.

```sh
npm ci --prefix server
cargo build -p hearken-replay --example pebbles --target wasm32-unknown-unknown --release --locked
node server/bin/dev-server.js --harbor --rules target/wasm32-unknown-unknown/release/examples
```

In another PowerShell window, start the template.

```powershell
$env:HELLO_HEARKEN_ONLINE_URL = "http://127.0.0.1:8787"
cargo run --locked -p hello-hearken --features live,lobby
```

Choose **Harbor relay**. Press Enter to request an account code. Use
the local activation page, then select Harbor relay again. The local
server accepts any name. Only use it for development on this machine.
A guest must connect an account. The demo server keeps accounts and state
in memory. Stopping it clears both. If a prior local token is rejected,
disconnect under Settings and connect again.

The optional `lobby` feature adds **Lobby and friends** for hosts with
the HTTP rooms service. Check who is online, add friends, invite a
player to Pebbles or review notices there. F3 opens the latest notice.
Invites are for matches. Players enter the shared harbor directly.

At the dock, load one crate. Travel six steps east, unload at the clinic
and return west. Each player has their own position and cargo. Everyone
shares the dock stock and delivery count. The dock receives a crate every
minute up to twelve. Reported stock catches up after time away. Rejoining
from the same account replaces the previous session.

| Key | Action |
| --- | --- |
| Space or Enter | Load at the dock or unload at the clinic. |
| Right or Left | Move east or west. |
| R | Read position, stock, delivery count, audience and voice status. |
| F1 or F2 | Read the controls or stop speech. |
| T | Type a message. Enter sends and Escape cancels. |
| H or Shift+T | Read recent chat, newest first. |
| Home, N or Y | Choose public, nearby within one step, or team. |
| C | Type a radio channel from 1 to 40, then press Enter. |
| Page Up or Page Down | Step through radio channels. |
| Up or Down | Choose another player or review saved mutes and blocks. |
| D | Select the chosen player for a private conversation. Both players must select each other. |
| M | Mute or restore the selected player's chat and voice. |
| B | Press twice to block. Press once on a blocked player to restore them. |
| L | Toggle listening. Turning it off also closes the microphone. |
| P | Enable push to talk, or turn off an active microphone mode. |
| V | Hold to speak in push-to-talk mode. Release to stop. |
| A | Press twice within ten seconds on a confirmed channel for voice activation. Press once while active to turn it off. |
| Minus or equals | Adjust voice chat volume. The setting also appears in Settings. |
| Escape | Leave the world. |

Voice starts off. Use headphones. Voice activation is a level gate, so
room noise, game speech and screen readers can trigger it. There is no
echo cancellation. Numbered radio channels allow one speaker at a time.
Wait for the opening cue. If busy, release and try again. A transmission
ends after a minute or a 1.5-second gap without packets. Other channels
allow multiple speakers.

Changing channels silences the microphone. Entering a text field, leaving
the window, losing the connection or leaving the world closes the audio
devices. Enable voice again when ready. After reconnecting, select a
channel before sending anything. Only the receive volume is remembered.
In a private conversation, leaving, changing channels or blocking the
other player ends the connection between you. Both people must choose
each other again. Neither person automatically moves to public chat.

## Integrate a client

Enable the `live` feature on `hearken` and configure the game's existing
online account URL. Return true from `Game::live_voice_chat()` to add
voice volume to Settings and apply `ctx.settings.online.voice_volume()`
as a percentage on join. `ctx.online.join_world("harbor")` uses the current
bearer token and the same server under `/live/harbor`. Use HTTPS outside
loopback. Check `ctx.online.account_generation()` each frame and leave on
an account change. The game template in `template/src/harbor/` shows the
complete screen, event handling and key bindings.

For a game with its own window or account system, enable `live` on
`hearken-rooms` and optionally on `hearken-comms`. Both work without
`hearken-app`. They use a background network worker. Keep the game loop
running while joining.

```rust
use hearken_rooms::live::{LiveClient, LiveCommand, LiveEvent};
use hearken_comms::LiveSession;

let client = LiveClient::connect("wss://example.org/live/county", token)?;
let mut session = LiveSession::new(client);
session.set_focused(window_has_focus);
// On each game tick, process all pending events before pumping audio.
while let Some(event) = session.poll() {
    match event {
        LiveEvent::Welcome { revision, state, players, .. }
        | LiveEvent::Snapshot { revision, state, players } => {
            game.apply_view(revision, state, players);
        }
        LiveEvent::Disconnected { error, retrying } => game.offline(error, retrying),
        other => game.handle_live_event(other),
    }
}
session.pump_audio();
if let Some(message) = session.take_error() {
    game.announce(message);
}
```

- Only send after `Welcome`. Keep the latest confirmed revision. Give an
  action an ID unique to the account, a JSON object of up to 1,024 bytes
  and the expected revision. Wait for the outcome before issuing another
  dependent action. A local queue admission is not a server acknowledgement.
- Treat a fresh snapshot as authoritative. If the host rejects an old
  revision, reconsider the action with the new state. Retrying the exact
  same ID, revision and payload can recover a lost acknowledgement. An
  old revision cannot apply twice even after the last 64 receipts expire.
- Select channels with `LiveCommand::Tune`. Wait for `Tuned` before chat
  or voice. On rejection pick another channel. Session queues are discarded
  on disconnect. No chat, audio or gameplay command is replayed automatically.
- On explicit player input call `listen()` or `set_mode(TransmitMode::PushToTalk)`.
  Ignore repeat key events. Forward press and release to `set_ptt`. Require
  confirmation before `VoiceActivation`. Call `set_focused(false)` on
  blur, pause and screen cover, and `disconnect()` on exit. Announce the
  microphone state on request. Never save a microphone opt-in.
- `LiveSession` owns channel arbitration and audio. Its desktop adapter
  uses the system default input and output devices. For an existing mixer
  use `Voice::capture`, `Voice::receive` and `Voice::render` with 960
  mono samples every 20 ms. Supply your own focus and floor handling
  when using `LiveClient` directly.

## Define a world

`server/examples/harbor.js` implements four synchronous game hooks and
a proximity check. `start(now)` returns an initial JSON object.
`act({ state, player, action, now })` checks an action against a private
copy of the current state. Return the updated object or throw
`refuse("error-code")`. Use short codes made of letters, digits, hyphens
and underscores. Never take a player's identity, team, position or
inventory balance from the wire.

`advance({ state, from, now })` is optional. It runs at join, on an action
and on heartbeat. Return null if nothing changed. Store the next deadline
in the game state so partial intervals survive player actions and restarts.
Clock values are Unix milliseconds. The sample does no work between
connections. A game needing an event delivered at a precise time while
empty needs its own alarm or simulation process.

`view({ state, player, players })` returns only the information the caller
may see. The read-only state is shared. The other-player list already
excludes blocked or hidden players. Use that list when projecting any
location or roster data. `nearby({ state, from, to })` must return true
for delivery on the nearby channel. Teams come from the host's identity
provider. Write tests for every game-specific visibility boundary.

On Node, attach to the server returned by `serve`. The game owns the
database connection. Supply stable account IDs and a durable account
provider before persisting world state. Do not reuse a fresh in-memory
account ID with a previous player's save.

```js
import { createLiveWorld, sqliteLiveStore } from "@hearken/online";
import { accountLogin, attachLive } from "@hearken/online/live-node";

const world = createLiveWorld({
  game,
  store: sqliteLiveStore(db, "county"),
  ...rooms.livePolicy(presence), // for memoryRooms and memoryPresence
  screen: ({ text, player }) => allowLine(player, text),
});
const detach = attachLive(server, {
  path: "/live/county",
  world,
  authenticate: accountLogin({ accounts, rooms, handleKey, team: teamFor }),
});
```

Use the same `handleKey`, rooms and presence as the HTTP service.
`accountLogin` refuses guests unless explicitly allowed. Guests who are
allowed have no live chat or voice. A custom store must supply synchronous
`visible(viewer, subject)` and `canHear(viewer, subject)` checks if it
has its own restrictions. Refresh the view after changing those policies.
Live mutes and blocks are stored per world in addition to host rules.
The optional synchronous `screen` hook must return true to pass a line.
The existing saved room history and report endpoints are separate from
the transient live channel. Voice and live chat are relayed without
recording them on the server. The template retains up to 50 text lines
while in the world and omits typed and spoken chat from the game log.
Other players and speech tools can still retain what they receive.

## Cloudflare example

`server/examples/cloudflare/wrangler.live.jsonc` binds one SQLite-backed
Durable Object. Its Worker validates the bearer at the edge before routing
to a fixed world. The sample requires a secret named `HEARKEN_PLAYERS`.
Its value is a JSON object keyed by the lowercase SHA-256 hex digest of
each random test token. Each value has a display name, a stable unique
16-character lowercase hex handle, an optional team and an expiry in Unix
milliseconds named `expires`. Use separate random tokens of at least 32
bytes encoded as hex for temporary testers. Keep raw tokens out of files,
URLs, code and logs. Without the secret the Worker refuses every player.

This is an invitation-only integration fixture. For a real game replace
that lookup with the game's account service, check entitlement to the
requested world, enforce account revocations and the host's moderation
policy, and key each object by a server-approved world ID. The example
has no account activation website. Replacing a test secret stops new
connections using the old token. Already connected test sessions are
checked against their expiry on incoming traffic.

The object saves the game state and recent receipts in a single SQLite
write. Mutes and blocks have a separate row per handle. Hibernation keeps
the player, tuned channel, rate counters and short speaker lease in socket
attachments. Reconstructing a live object does not send a second welcome.
A cold start after loss of a connection requires a new authenticated join.
Use Wrangler's local runtime and disposable accounts before a deployment.
Review the account's usage limits and back up data before any production
migration.

### Estimating radio traffic

One active speaker sends 50 packets a second. At the
[Durable Objects WebSocket billing ratio](https://developers.cloudflare.com/durable-objects/platform/pricing/)
of 20 incoming messages per request, an hour of aggregate speaking time accounts for
about 9,000 request units. Add the time each person actually transmits,
including overlapping speakers. Outgoing fan-out still takes processing
time. Budget separately for upgrades, heartbeats, game actions, active
duration and storage. Check the plan and measure real play before sizing
a county or a fleet. Large, always-on voice channels merit a separate
media relay.

## Protocol and limits

The upgrade carries `Authorization: Bearer …`. Messages are UTF-8 JSON
objects with a `type` field. Do not accept bearer credentials in query
strings. A host owns one writer per world. A reconnect with the same
handle supersedes the previous connection. The defaults are 32 players
per world, 8 KiB per inbound command, 64 KiB per projected message and
512 KiB per saved state including receipts. A slow client can lose voice
packets, then reconnect for a fresh view if its reliable queue fills.

| Client command | Server response or effect |
| --- | --- |
| Open socket | `welcome` with handle, channel, revision, state and players, then `moderation` with saved entries |
| `act` with id, revision and action | `ack` with id and revision or `error` with a code. A changed view arrives as `snapshot`. |
| `tune` with channel | `tuned` or `tune-rejected`. Use public, team, nearby, radio-1 through radio-40 or dm- followed by the other handle. A `direct-ended` error requires a new choice. |
| `chat` with text | A cleaned line of up to 200 characters with the speaker's handle, name and channel |
| `claim` with a numeric key | On numbered channels wait for a matching `floor` response of granted, busy or expired. A late response is ignored. |
| `voice` with seq and opus | One base64 Opus packet, 48 kHz mono, 20 ms, target 24 kbps. Sequence numbers wrap at 32 bits. |
| `release` with the same key | Release the speaker lease. Disconnect and retuning also release it. |
| `moderate` with handle and mode | mute, block or none. Returns `moderated` and an updated `moderation` list. |
| `ping` every 20 seconds | `pong`. A missed heartbeat causes a reconnect with bounded backoff. |

This implementation sends small, complete views and rewrites a bounded
save on changes. Profile larger populations, continuous physics or dense
vehicle traffic separately. Radio is relayed through WebSockets. The
sample does not provision an SFU, TURN service, D1, R2 or VPS.

## Verification

From the checkout root after installing the server dependencies, run the
following with disposable local worlds.

```sh
cargo test --locked -p hearken-rooms -p hearken-comms --features live
node server/test/live-wire.js
node server/test/live-wire.js --worker
node server/test/live-wire.js --lobby
node server/test/live-capacity.js
```

The Node test interrupts both connections. The Worker test runs locally
using Miniflare. Both exercise the game via its real keyboard and speech
handlers and relay encoded packets without using a microphone. The
server suite also restarts the Worker runtime against a temporary SQLite
store. See [server tests](../server/README.md#tests) for fixture setup.

The lobby check uses the compiled Pebbles module and the same loopback
host as the two-window launcher. It checks friends, invitations and
joining a match. The capacity check runs only in Miniflare. It fills a
32-player room, verifies that the next connection gets HTTP 429 and sends
250 synthetic 60-byte packets from one player to the other 31 during a
world update. It measures local relay time, excluding codec, device and
Internet latency.

Set `HEARKEN_TEST_PCM` to a signed 16-bit little-endian, 48 kHz mono
file between 160 ms and 30 seconds for a listening check.
`HEARKEN_RECEIVED_PCM` saves the decoded stream in the same format.
This checks the codec and transport. Check device latency, background
noise, echo and screen reader interaction on two physical systems too.
