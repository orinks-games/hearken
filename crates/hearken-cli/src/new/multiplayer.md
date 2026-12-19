# Hello Hearken multiplayer

## Start two players

The Multiplayer template enables the `live` and `lobby` features. The
Menu template includes the same examples with both features off by
default. The local launcher enables both for this run. Neither template
joins a service until you configure one.

Use Rust, Node 24 and a checkout of Hearken with the Harbor relay
example. Prepare the checkout once. From the Hearken folder run these
commands.

```sh
rustup target add wasm32-unknown-unknown
npm ci --prefix server --omit=dev
```

In this game folder, run the following. Replace the last argument with
the path to your Hearken checkout. You can omit it if the game uses
that local checkout as its Cargo dependency.

```sh
node tools/play-pair.mjs "path/to/hearken"
```

This builds the game and starts Alex and Lee in separate windows on this
computer. The server accepts connections only on loopback port 29743.
Each launch generates temporary accounts. Close both windows to stop it.
Each player's settings and the shared world stay in `target/harbor-pair`.
Lobby friends and matches last until both windows close.

## Make a delivery

1. Choose Harbor relay in each window. Use R for your name and status.
2. At the dock press Space. Move Right six times and press Space again.
   Switch windows and press R to check the shared delivery count.
3. Press T to write a message. Enter sends it. H reads recent messages.
4. Home selects public chat, N selects nearby, Y selects team and C
   takes a radio channel from 1 to 40. For a private conversation, each
   player selects the other with Down and presses D.
5. Escape returns to the title. Choose Lobby and friends to invite
   someone to Pebbles. F3 opens the latest notice.
6. F1 reads controls. F2 stops speech.

Voice starts off. Use headphones. L enables listening. P enables push
to talk. Hold V to transmit. Press A twice to allow voice activation,
which can also send room noise and screen reader speech. Changing the
audience silences the microphone. Leaving the window closes the audio
devices. Use two computers with a shared test server to check real voice.

## Adapt the example

For one client, set `HELLO_HEARKEN_ONLINE_URL` to your development server
and run `cargo run --features live,lobby`. The URL override is for developer
builds. For a distributed game configure `Game::online` and use HTTPS.

The screen, controls and network events are in `src/harbor`. Pebbles is
in `src/online.rs`. The Hearken checkout contains the server rules in
`server/examples/harbor.js` and the private Worker example in
`server/examples/cloudflare`. Read `docs/live.md` there before wiring your
own account service. Keep tokens and microphone permission out of source
control. Generating this project deploys nothing.
