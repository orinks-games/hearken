# @hearken/online

The server side of Hearken's verified runs. A game sends a run file (its
seed and inputs); this library replays it with the game's own rules,
published as a WebAssembly module, and hands the outcome it computed to the
game's handler for that kind of run. The handler decides what the outcome
is for: a leaderboard, a shared total, a ghost, anything.

The core uses web-standard APIs (WebAssembly, `Request`, `Response` and
Web Crypto). The optional Node WebSocket adapter uses `ws`. Run `npm ci`
in this directory with Node 24 for the full test and development setup.

```js
import { createService, publishedRules } from "@hearken/online";

const service = createService({ rules, accounts, runs, limiter, handlers });
export default { fetch: (request) => service.fetch(request) };
```

- `src/rules.js`: loading and calling a rules module.
- `src/service.js`: the HTTP protocol, as one `fetch` function.
- `src/zones.js` and `src/positions.js` run [shared maps](../docs/zones.md)
  with nearby players, movement and saved positions.
- `src/live.js` and `src/live-state.js` run [live worlds](../docs/live.md).
  Use `src/live-node.js` on Node or see `examples/cloudflare/live-worker.js`
  for a SQLite-backed Durable Object.
- `src/rooms.js`: play between players: rooms with seats, server-ordered
  turns replayed through `hearken_play`, chat with channels, direct rooms,
  history, mutes, blocks and reports, and the in-memory store.
- `src/memory.js`: accounts, run claims and rate limits in memory, and what
  a real store must guarantee.
- `src/node.js`: `serve()` for Node's HTTP server, `rulesFromDir()`, and
  `workerReplay()` for a hard time limit per replay.
- `bin/dev-server.js`: a local server for trying a game before it has a
  real one.
- `examples/`: handlers for the example rules, and setups for Vercel with
  Convex, a Cloudflare Worker and a self-hosted Node server.

`docs/online.md` in the Hearken repository covers the protocol, the rules
module, writing handlers and hosting.

## Tests

```sh
cargo test -p hearken-replay
cargo build -p hearken-replay --example coin-dash --example pebbles --target wasm32-unknown-unknown --release
cd server && npm ci && npm test
```

The tests verify the runs the Rust tests recorded against the real Coin
Dash module, so build both first.
