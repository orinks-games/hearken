import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  createService, createWorld, handleOf, memoryAccounts, memoryLimiter,
  memoryPositions, memoryRooms, sqlitePositions,
} from "../src/index.js";

const map = {
  start: "quay",
  zones: {
    quay: {
      width: 12, height: 4, spawn: { x: 0, y: 0 },
      walls: [{ x: 0, y: 1 }], gates: [{ x: 3, y: 0, to: "loft" }],
    },
    loft: {
      width: 5, height: 5, spawn: { x: 4, y: 4 }, capacity: 1,
      gates: [{ x: 3, y: 4, to: "quay" }],
    },
  },
};

function setup(config = {}, options = {}) {
  let time = 1000;
  const accounts = options.accounts ?? memoryAccounts();
  const rooms = memoryRooms();
  const errors = [];
  const service = createService({
    handlers: {}, basePath: "/games/demo", rooms, accounts,
    limiter: memoryLimiter(), world: createWorld({ ...map, ...config }),
    now: () => time, log: (e) => errors.push(e), ...options,
  });
  async function call(token, action, body = {}, expected = 200) {
    const response = await service.fetch(new Request("https://local.test/games/demo/zones/" + action, {
      method: "POST", headers: token ? { authorization: "Bearer " + token } : {},
      body: typeof body === "string" ? body : JSON.stringify(body),
    }));
    const result = await response.json();
    assert.equal(response.status, expected, JSON.stringify(result));
    assert.equal(response.headers.get("cache-control"), "no-store");
    return result;
  }
  const enter = (token) => call(token, "enter");
  const look = (token, { session }) => call(token, "look", { session });
  const advance = (ms = 200) => { time += ms; };
  async function step(token, view, dx = 1, dy = 0, status = 200) {
    advance();
    return call(token, "move", { session: view.session, seq: view.seq + 1, dx, dy }, status);
  }
  return { accounts, rooms, call, enter, look, step, advance, errors };
}

test("enter restores a saved tile, rotates the session and never accepts a client position", async () => {
  const { accounts, call, enter, step, look } = setup();
  const a = await accounts.tokenFor("Ada");
  const b = await accounts.tokenFor("Bea");
  const first = await call(a, "enter", { x: 99, y: 50, zone: "loft" });
  assert.deepEqual([first.zone, first.x, first.y, first.seq], ["quay", 0, 0, 0]);
  const walked = await step(a, first);
  const bea = await enter(b);
  assert.equal(bea.nearby.length, 1);
  assert.deepEqual(Object.keys(bea.nearby[0]).sort(), ["handle", "name", "x", "y"]);
  assert.equal(bea.nearby[0].x, 1);
  const otherComputer = await accounts.tokenForPlayer(await accounts.player(a));
  const back = await enter(otherComputer);
  assert.notEqual(back.session, first.session);
  assert.deepEqual([back.x, back.y, back.seq], [walked.x, walked.y, 0]);
  assert.equal((await call(a, "leave", { session: first.session }, 409)).error, "stale-session");
  assert.equal((await call(b, "look", { session: back.session }, 409)).error, "stale-session");
  assert.equal((await look(b, bea)).nearby.length, 1);
  assert.deepEqual(await call(otherComputer, "leave", { session: back.session }), { ok: true });
  assert.deepEqual((await look(b, bea)).nearby, []);
  assert.equal((await enter(a)).x, 1);
});

test("a lost response, a duplicate packet and an old command cannot move the player twice", async () => {
  const { accounts, call, enter, step, look } = setup();
  const t = await accounts.tokenFor("Lee");
  const first = await enter(t);
  const move = { session: first.session, seq: 1, dx: 1, dy: 0 };
  const [one, copy] = await Promise.all([call(t, "move", move), call(t, "move", move)]);
  assert.deepEqual(copy, one);
  assert.equal(one.x, 1);
  assert.equal((await call(t, "move", { ...move, dx: -1 }, 409)).error, "stale-sequence");
  assert.equal((await call(t, "move", { ...move, seq: 3 }, 409)).error, "stale-sequence");
  assert.equal((await call(t, "move", { ...move, seq: 2 }, 429)).error, "too-fast");
  const back = await enter(t);
  assert.equal((await call(t, "move", { ...move, session: back.session }, 429)).error, "too-fast");
  const two = await step(t, back);
  assert.equal(two.x, 2);
  assert.deepEqual(await look(t, back), two);
});

test("a wall, edge, diagonal or jump does not advance the sequence", async () => {
  const { accounts, step, enter, look } = setup();
  const t = await accounts.tokenFor("Lou");
  const first = await enter(t);
  for (const [dx, dy] of [[1, 1], [0, 0], [0, 2], [0.5, 0.5], ["1", 0]]) {
    assert.equal((await step(t, first, dx, dy, 400)).error, "bad-request");
  }
  assert.equal((await step(t, first, -1, 0, 409)).error, "blocked");
  assert.equal((await step(t, first, 0, 1, 409)).error, "blocked");
  assert.deepEqual(await look(t, first), first);
  assert.equal((await step(t, first)).seq, 1);
});

test("only one player takes the final place across a gate, then a timeout frees it", async () => {
  const { accounts, call, enter, look, step, advance } = setup({ leaseMs: 1000 });
  const players = await Promise.all(["Ann", "Ben"].map((name) => accounts.tokenFor(name)));
  const atGate = [];
  for (const t of players) atGate.push(await step(t, await step(t, await enter(t))));
  advance();
  const moves = players.map((token, i) => ({
    token, body: { session: atGate[i].session, seq: 3, dx: 1, dy: 0 },
  }));
  const won = await call(moves[0].token, "move", moves[0].body);
  assert.deepEqual([won.zone, won.x, won.y, won.nearby], ["loft", 4, 4, []]);
  assert.deepEqual(await call(moves[0].token, "move", moves[0].body), won);
  assert.equal((await call(moves[1].token, "move", moves[1].body, 409)).error, "zone-full");
  assert.equal((await look(players[1], atGate[1])).x, 2);
  advance(600);
  await look(players[1], atGate[1]);
  advance(400);
  const next = await call(moves[1].token, "move", moves[1].body);
  assert.equal(next.zone, "loft");
  assert.equal((await call(players[0], "look", { session: won.session }, 409)).error, "stale-session");
  assert.equal((await call(players[0], "enter", {}, 409)).error, "zone-full");
  assert.equal((await step(players[1], next, -1)).zone, "quay");
  assert.equal((await enter(players[0])).zone, "loft");
});

test("nearby is sorted and capped, honors two-way blocks and never leaks hidden players via more", async () => {
  const { accounts, rooms, enter, look, step } = setup({ radius: 1, limit: 1 });
  const [a, b, c] = await Promise.all(["Ada", "Ben", "Cy"].map((name) => accounts.tokenFor(name)));
  const ada = await enter(a);
  let ben = await step(b, await enter(b));
  await enter(c);
  const crowd = await look(a, ada);
  assert.equal(crowd.nearby[0].name, "Cy");
  assert.equal(crowd.more, true);
  const cy = await accounts.player(c);
  const me = await accounts.player(a);
  const handle = await handleOf(me.id);
  await rooms.setMute({ ...me, handle }, await handleOf(cy.id), "block", cy);
  const fewer = await look(a, ada);
  assert.equal(fewer.nearby[0].name, "Ben");
  assert.equal(fewer.more, false);
  assert.equal((await enter(c)).nearby[0].name, "Ben");
  ben = await step(b, ben);
  assert.deepEqual((await look(a, ada)).nearby, []);
  const across = await step(a, ada);
  assert.equal(across.nearby[0].name, "Ben");
  assert.equal((await look(b, ben)).nearby[0].name, "Ada");
});

test("only the player's own friends see a friends-only position, even with no lobby pulse", async () => {
  const { accounts, rooms, call, enter, look } = setup();
  const [a, b, c] = await Promise.all(["Ada", "Ben", "Cy"].map((name) => accounts.tokenFor(name)));
  const ada = await accounts.player(a);
  await rooms.setFriend(ada.id, await handleOf((await accounts.player(b)).id), true);
  const view = await call(a, "enter", { show: "friends" });
  const ben = await enter(b);
  const cy = await enter(c);
  assert.deepEqual(ben.nearby.map((p) => p.name), ["Ada"]);
  assert.deepEqual(cy.nearby.map((p) => p.name), ["Ben"]);
  await call(a, "look", { session: view.session, show: "nobody" });
  assert.deepEqual((await look(b, ben)).nearby.map((p) => p.name), ["Cy"]);
  await call(a, "enter", { show: "invalid" }, 400);
});

test("a crowd cannot push the closest players out of a bounded response", async () => {
  const world = createWorld({
    zones: { square: { width: 1, height: 1, spawn: { x: 0, y: 0 }, capacity: 2000 } },
    start: "square", limit: 8,
  });
  const join = (id) => world.act({
    id, name: String(id), handle: String(id).padStart(8, "0"), show: "everyone",
  }, "enter", {}, 1000, () => false);
  for (let i = 1999; i > 0; i--) assert.equal(join(i).body.zone, "square");
  const crowd = join(2000).body;
  assert.equal(crowd.more, true);
  assert.deepEqual(crowd.nearby.map((p) => p.name), ["1", "2", "3", "4", "5", "6", "7", "8"]);
  assert.equal(join(2001).error, "zone-full");
});

test("a full nearby list still admits a closer player and a better tie", () => {
  const positions = memoryPositions();
  const world = createWorld({
    start: "park", radius: 4, limit: 2, positions,
    zones: { park: { width: 16, height: 16, spawn: { x: 5, y: 5 } } },
  });
  const join = (handle, x, y) => {
    positions.save(handle, { zone: "park", x, y, ready: 0 });
    return world.act({ id: handle, handle, name: handle }, "enter", {}, 1000, () => false).body;
  };
  // All these players share one index cell. The last two beat the cutoff.
  join("dee", 8, 5);
  join("cy", 5, 8);
  join("ed", 9, 5);
  join("zoe", 6, 5);
  join("al", 8, 5);
  join("far", 9, 9);
  const viewer = { id: "viewer", handle: "viewer", name: "viewer" };
  const checked = [];
  const view = world.act(viewer, "enter", {}, 1000, (p) => {
    checked.push(p.handle);
    return false;
  }).body;
  assert.deepEqual(view.nearby.map((p) => p.handle), ["zoe", "al"]);
  assert.equal(view.more, true);
  assert.ok(!checked.includes("far"), "skip visibility checks outside the circle");

  const exact = world.act(viewer, "look", { session: view.session }, 1001,
    (p) => p.handle !== "al" && p.handle !== "zoe").body;
  assert.deepEqual(exact.nearby, view.nearby);
  assert.equal(exact.more, false, "hidden players do not count as overflow");
});

test("extra players behind a settled cutoff need no further visibility checks", () => {
  const world = createWorld({
    start: "gate", limit: 2,
    zones: { gate: { width: 1, height: 1, spawn: { x: 0, y: 0 } } },
  });
  const enter = (id, hidden) => world.act(
    { id, name: id, handle: id }, "enter", {}, 1000, hidden,
  ).body;
  for (const name of ["a", "b", "c", "d", "e", "f"]) enter(name, () => false);
  const checked = [];
  const view = enter("z", (player) => {
    checked.push(player.handle);
    return player.id === "c";
  });
  assert.deepEqual(view.nearby.map((p) => p.handle), ["a", "b"]);
  assert.equal(view.more, true);
  assert.deepEqual(checked, ["a", "b", "c", "d"]);
});

test("invalid or unauthenticated requests and missing worlds are refused", async () => {
  const { call, accounts } = setup({}, { limits: { zoneActionsPerMinute: 3 } });
  assert.equal((await call(null, "enter", {}, 401)).error, "signed-out");
  const t = await accounts.tokenFor("Pat");
  await call(t, "teleport", {}, 404);
  for (const body of ["{", "[]", "X".repeat(1025)]) await call(t, "enter", body, 400);
  assert.equal((await call(t, "enter", {}, 429)).error, "rate-limited");
  await setup({}, { world: null }).call(t, "enter", {}, 404);
});

test("a storage failure leaves both the nearby index and the next step intact", async () => {
  const positions = memoryPositions();
  const { accounts, step, look, enter, errors } = setup({ positions });
  const a = await accounts.tokenFor("Pat");
  const b = await accounts.tokenFor("Kim");
  const first = await enter(a);
  const second = await enter(b);
  const save = positions.save;
  positions.save = () => { throw new Error("disk offline"); };
  assert.equal((await step(a, first, 1, 0, 503)).error, "unavailable");
  assert.equal((await look(b, second)).nearby[0].x, 0);
  positions.save = save;
  assert.equal((await step(a, first)).x, 1);
  assert.equal(errors.length, 1);
});

test("SQLite restores the actual tile after a restart without reviving stale sessions", async (t) => {
  if (!process.getBuiltinModule?.("node:sqlite")) return t.skip("requires node:sqlite");
  const { DatabaseSync } = await import("node:sqlite");
  const dir = mkdtempSync(join(tmpdir(), "hearken-world-"));
  const file = join(dir, "test.db");
  try {
    let db = new DatabaseSync(file);
    const first = setup({ positions: sqlitePositions(db, "one") });
    const token = await first.accounts.tokenFor("Ari");
    const other = await first.accounts.tokenFor("Bea");
    const view = await first.step(token, await first.enter(token));
    await first.enter(other);
    db.close();
    db = new DatabaseSync(file);
    try {
      const second = setup({ positions: sqlitePositions(db, "one") }, { accounts: first.accounts });
      await second.call(token, "look", { session: view.session }, 409);
      const back = await second.enter(token);
      assert.deepEqual([back.x, back.y, back.seq, back.nearby], [1, 0, 0, []]);
      const different = setup({ positions: sqlitePositions(db, "two") }, { accounts: first.accounts });
      assert.equal((await different.enter(token)).x, 0);
    } finally {
      db.close();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a changed map sends a player off a retired tile to the start", async () => {
  const positions = memoryPositions();
  const { accounts, enter } = setup({ positions });
  const token = await accounts.tokenFor("Min");
  positions.save((await accounts.player(token)).id, { zone: "quay", x: 0, y: 1, ready: 0 });
  assert.equal((await enter(token)).y, 0);
  assert.throws(() => createWorld({ ...map, start: "gone" }), /starting zone/);
  assert.throws(() => createWorld({ ...map, zones: { quay: map.zones.quay } }), /gate destination/);
  assert.throws(() => createWorld({ ...map, radius: Infinity }), /radius/);
});
