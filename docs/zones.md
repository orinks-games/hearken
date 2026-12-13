# Shared zones

Two players can meet on the quay, walk into the loft together and start
there the next time they sign in. The server owns the map, accepts one
step at a time and saves each player's last tile. Rooms, turns and scores
keep working as before.

## Set up the map

Pass a world to the game's existing `createService` call. Use the same
account store on every start so each player keeps the same id. The Node
example uses an open SQLite database. Without `positions` the service
keeps positions in memory until it stops.

```js
import { DatabaseSync } from "node:sqlite";
import { createService, createWorld, sqlitePositions } from "@hearken/online";

const db = new DatabaseSync("harbor.db");
const world = createWorld({
  positions: sqlitePositions(db, "harbor"),
  start: "quay",
  zones: {
    quay: {
      width: 12, height: 5, spawn: { x: 0, y: 0 },
      walls: [{ x: 0, y: 1 }],
      gates: [{ x: 3, y: 0, to: "loft" }],
    },
    loft: {
      width: 5, height: 5, spawn: { x: 4, y: 4 }, capacity: 24,
      gates: [{ x: 3, y: 4, to: "quay" }],
    },
  },
});
const service = createService({ ...gameOptions, world });
```

Here `gameOptions` holds the [game's online configuration](online.md).
Use a Node version with `node:sqlite` for this adapter. The host closes
`db` on shutdown. To use another local store, implement synchronous
`load(id)` and `save(id, { zone, x, y, ready })`. Return null for a new
player. Save the whole record atomically or throw. The movement clock
`ready` is in milliseconds since the Unix epoch.

One running service owns the live sessions and spatial index for a world.
Route every player in that world to that instance. Two independent workers
sharing a database would disagree about who is present. A restart clears
sessions. Each player returns with a new session at their saved tile.
If a map edit removed that tile, put the player at the starting spawn.

## Drive a player

Enable the `online` feature and `OnlineConfig::with_rooms()`. A game can
use `ctx.rooms` or drive `hearken_rooms::Rooms` itself. Standalone clients
set the token and call `update()` each frame. Hearken does that for
`ctx.rooms`. Each action returns a ticket. Save it and take its
`zone_result(ticket)` in a later frame. Allow one outstanding zone action.

| Action | What to do |
| --- | --- |
| `zone_enter()` | Enter or reconnect. The previous connection loses control. |
| `zone_move(ZoneDirection::East)` | Ask for one tile to the east. North decreases y. Only the four cardinal directions are valid. |
| `zone_look()` | Refresh the nearby list. Call every 5 to 10 seconds while idle. |
| `zone_leave()` | Remove the player from the map and keep their position. |

A `ZoneAnswer::Snapshot` supplies `zone`, `x`, `y`, `seq`, `nearby` and
`more`. Read the latest confirmed view with `zone_snapshot()`. Announce a
new zone once. Let the player ask who is nearby and in which direction.
Compare handles to identify arrivals and departures. A full list on each
step can interrupt directions. If `more` is true, someone missing from
the shorter list may still be nearby.

The list contains only players in the same zone, closest first, with ties
ordered by handle. The default radius is 8 tiles and the default limit is
32. Adjust `radius` and `limit` on the world. A zone holds 1,024 players by
default. Use the room store for friends, mutes and blocks. The shared map
honors the client's visibility setting and the current lobby setting.
A friends-only player stays hidden when the server has no friends list.
Names and public handles are visible to eligible players. Session tokens
and account ids stay out of other players' views.

## Recover from interruptions

The default `stepMs` is 200 and `leaseMs` is 30,000. An accepted look or
step refreshes the lease. The service allows 600 zone requests per minute
per account by default. Set `limits.zoneActionsPerMinute` to change it.

- After a lost response, retry the same step or ask for a fresh look. A
  retry carries the same sequence number and cannot move the player twice.
- After `StaleSequence`, ask for a look before moving. After `StaleSession`,
  call enter again when the player wants to reconnect. Avoid an automatic
  race between two devices signing in to the same account.
- A wall, map edge, full zone or early step leaves the player where they
  were. A gate leads to the destination's spawn in one saved move.
- A failed save leaves the tile and sequence unchanged. Report the
  interruption and let the player retry.

## Check the connection

Run `node server/test/zone-wire.js` from the repository root to connect
two Rust clients to a local Node server. The test walks a player past a
wall, changes visibility, reconnects on a second client, crosses a gate and
leaves. Run `node --test server/test/zones.test.js` to check the server,
including a restart with a temporary SQLite file on supported Node versions.
