import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLiveWorld, memoryLiveStore, sqliteLiveStore, memoryRooms, memoryPresence } from "../src/index.js";
import { harbor } from "../examples/harbor.js";

const ali = { name: "Ali", handle: "a".repeat(16), team: "north" };
const lee = { name: "Lee", handle: "b".repeat(16), team: "north" };
const jo = { name: "Jo", handle: "c".repeat(16), team: "south" };

function socket() {
  return {
    frames: [],
    send(text) { this.frames.push(JSON.parse(text)); },
    close(code) { this.closed = code; },
    save(data) { this.saved = structuredClone(data); },
    last(type) { return this.frames.findLast(f => f.type === type); },
    clear() { this.frames.length = 0; },
  };
}

function connect(world, player) {
  const s = socket();
  world.open(s, player);
  s.post = frame => world.message(s, JSON.stringify(frame));
  s.act = (id, revision, kind) => s.post({ type: "act", id, revision, action: { kind } });
  s.tune = channel => s.post({ type: "tune", channel });
  s.moderate = (other, mode) => s.post({ type: "moderate", handle: other.handle, mode });
  return s;
}

const voice = { type: "voice", seq: 1, opus: "+P/+" };
const chat = { type: "chat", text: "Hello" };

test("two drivers contend for the same revision and a lost ack is safe across restart", () => {
  const store = memoryLiveStore();
  const world = createLiveWorld({ game: harbor, store });
  const a = connect(world, ali);
  const b = connect(world, lee);
  a.act("first", 0, "transfer");
  assert.equal(a.last("snapshot").state.loaded, true);
  assert.equal(b.last("snapshot").state.loaded, false);
  assert.equal(b.last("snapshot").state.dock, 3);
  b.act("other", 0, "transfer");
  assert.equal(b.last("error").code, "stale-revision");
  b.act("other", 1, "transfer");
  assert.equal(b.last("ack").revision, 2);
  const c = connect(createLiveWorld({ game: harbor, store }), ali);
  c.act("first", 0, "transfer");
  assert.equal(c.last("ack").revision, 1);
  assert.equal(c.last("snapshot").revision, 2);
  assert.equal(c.last("snapshot").state.dock, 2);
  c.act("first", 2, "east");
  assert.equal(c.last("error").code, "id-reused");
  for (let n = 0; n < 6; n++) c.act("step" + n, 2 + n, "east");
  c.act("drop", 8, "transfer");
  c.act("drop", 8, "transfer");
  assert.equal(c.last("snapshot").state.delivered, 1);
  assert.equal(c.last("snapshot").state.loaded, false);
});

test("a refused command and a failed write cannot publish any mutation", () => {
  const store = memoryLiveStore();
  const world = createLiveWorld({ game: harbor, store });
  const a = connect(world, ali);
  a.act("west", 0, "west");
  assert.equal(a.last("error").code, "at-dock");
  const save = store.save;
  store.save = () => { throw new Error("private database information"); };
  a.act("move", 0, "east");
  assert.deepEqual(a.last("error"), { type: "error", id: "move", code: "unavailable" });
  assert.equal(a.last("ack"), undefined);
  store.save = save;
  a.act("move", 0, "east");
  assert.equal(a.last("snapshot").state.x, 1);
  assert.equal(a.last("snapshot").revision, 1);
});

test("elapsed time catches up once on join and on heartbeat without a background timer", () => {
  let time = 10;
  const options = { game: harbor, store: memoryLiveStore(), now: () => time };
  const a = connect(createLiveWorld(options), ali);
  assert.equal(a.last("welcome").state.dock, 4);
  time += 125000;
  const b = connect(createLiveWorld(options), lee);
  assert.equal(b.last("welcome").state.dock, 6);
  time += 55000;
  b.post({ type: "ping" });
  assert.equal(b.last("snapshot").state.dock, 7);
  assert.equal(b.last("snapshot").revision, 2);
  assert.equal(b.last("pong").type, "pong");
});

test("private projections, replacement and expiry prevent a stale session acting", () => {
  let time = 1;
  const world = createLiveWorld({ game: harbor, now: () => time });
  const a = connect(world, { ...ali, id: "private", token: "secret" });
  const b = connect(world, lee);
  assert.deepEqual(b.last("welcome").players, [{ handle: ali.handle, name: "Ali" }]);
  assert.doesNotMatch(JSON.stringify([b.frames, a.saved]), /secret|private|drivers/);
  const replacement = connect(world, { ...ali, expires: 50 });
  assert.equal(a.closed, 4009);
  a.act("step", 0, "east");
  assert.equal(a.last("ack"), undefined);
  time = 50;
  b.post(chat);
  assert.equal(replacement.closed, 4001);
  assert.equal(replacement.last("chat"), undefined);
  assert.deepEqual(b.last("snapshot").players, []);
});

test("radio, team, reciprocal direct and proximity channels route both voice and text", () => {
  const world = createLiveWorld({ game: harbor });
  const a = connect(world, ali);
  const b = connect(world, lee);
  const c = connect(world, jo);
  for (const s of [a, b, c]) s.tune("team");
  a.post({ ...chat, handle: jo.handle, name: "Jo", text: "Hi\u202e   there" });
  assert.deepEqual(b.last("chat"), { ...chat, text: "Hi there", name: ali.name, handle: ali.handle, channel: "team" });
  assert.equal(c.last("chat"), undefined);
  a.tune("radio-40");
  b.tune("radio-39");
  c.tune("radio-40");
  a.post({ type: "claim", key: 1 });
  a.post(voice);
  assert.equal(b.last("voice"), undefined);
  assert.equal(c.last("voice").handle, ali.handle);
  assert.equal(a.last("voice"), undefined);
  a.tune("radio-41");
  assert.equal(a.last("error").code, "tune-rejected");
  a.tune("dm-" + lee.handle);
  a.post(chat);
  assert.equal(a.last("error").code, "dm-unavailable");
  b.tune("dm-" + ali.handle);
  a.post(voice);
  assert.equal(b.last("voice").channel, "dm-" + ali.handle);
  a.tune("nearby");
  b.tune("nearby");
  a.post(chat);
  assert.equal(b.last("chat").channel, "nearby");
  b.clear();
  a.act("one", 0, "east");
  a.act("two", 1, "east");
  a.post(chat);
  a.post(voice);
  assert.equal(b.last("chat"), undefined);
  assert.equal(b.last("voice"), undefined);
  assert.deepEqual(b.last("snapshot").state.nearby, [jo.handle]);
});

test("a private audience ends on departure, replacement, retune or block without public fallback", () => {
  for (const reason of ["leave", "replace", "retune", "block"]) {
    const world = createLiveWorld({ game: harbor });
    const a = connect(world, ali);
    let b = connect(world, lee);
    const stranger = connect(world, jo);
    a.tune("dm-" + lee.handle);
    b.tune("dm-" + ali.handle);
    if (reason === "leave") world.close(b);
    if (reason === "leave" || reason === "replace") b = connect(world, lee);
    if (reason === "retune") b.tune("public");
    if (reason === "block") {
      b.moderate(ali, "block");
      b.moderate(ali, "none");
    }
    assert.equal(a.last("error")?.code, "direct-ended", reason);
    assert.equal(a.saved.channel, "");
    b.tune("dm-" + ali.handle);
    a.post(voice);
    a.post(chat);
    for (const peer of [b, stranger]) {
      assert.equal(peer.last("voice"), undefined);
      assert.equal(peer.last("chat"), undefined);
    }
    a.tune("dm-" + lee.handle);
    a.post(chat);
    assert.equal(b.last("chat").text, "Hello");
  }
});

test("mute is one way, block is mutual and survives a restart, and unblocking works while hidden", () => {
  const store = memoryLiveStore();
  const world = createLiveWorld({ game: harbor, store });
  const a = connect(world, ali);
  const b = connect(world, lee);
  b.moderate(ali, "mute");
  a.post(voice);
  assert.equal(b.last("voice"), undefined);
  b.post(voice);
  assert.ok(a.last("voice"));
  b.moderate(ali, "block");
  assert.deepEqual(a.last("snapshot").players, []);
  assert.deepEqual(b.last("snapshot").players, []);
  assert.deepEqual(b.last("snapshot").state.nearby, []);
  const next = createLiveWorld({ game: harbor, store });
  const x = connect(next, ali);
  const y = connect(next, lee);
  assert.deepEqual(y.last("moderation").entries, [{ handle: ali.handle, name: "Ali", mode: "block" }]);
  x.tune("dm-" + lee.handle);
  assert.equal(x.last("error").code, "tune-rejected");
  y.post(chat);
  assert.equal(x.last("chat"), undefined);
  y.moderate(ali, "none");
  assert.equal(x.last("snapshot").players.length, 1);
  x.post(voice);
  assert.ok(y.last("voice"));
});

test("existing room mutes, blocks and lobby visibility apply to live frames", async () => {
  const rooms = memoryRooms();
  const presence = memoryPresence();
  const p = { ...ali, id: "first" }, q = { ...lee, id: "second" };
  await rooms.rememberPlayer(p);
  await rooms.rememberPlayer(q);
  const world = createLiveWorld({ game: harbor, ...rooms.livePolicy(presence) });
  const a = connect(world, p);
  const b = connect(world, q);
  await rooms.setMute(p, q.handle, "mute", q);
  b.post(voice);
  assert.equal(a.last("voice"), undefined);
  await rooms.setMute(p, q.handle, "block", q);
  a.post(chat);
  assert.equal(b.last("chat"), undefined);
  await rooms.setMute(p, q.handle, "none", q);
  presence.set({ id: p.id, show: "nobody" });
  world.refresh();
  assert.deepEqual(b.last("snapshot").players, []);
  a.post(voice);
  assert.equal(b.last("voice"), undefined);
});

test("hibernation restores channels and rate counters without persisting chat or voice", () => {
  const store = memoryLiveStore();
  const options = { game: harbor, store, now: () => 10 };
  const world = createLiveWorld(options);
  const a = connect(world, ali), b = connect(world, lee);
  a.tune("radio-1");
  b.tune("radio-1");
  a.post({ type: "claim", key: 2 });
  a.post(voice);
  a.post(chat);
  assert.doesNotMatch(JSON.stringify([a.saved, store.load("state")]), /Hello|opus|\+P\/\+/);
  const next = createLiveWorld(options);
  next.resume(a, a.saved);
  next.resume(b, b.saved);
  b.clear();
  next.message(a, JSON.stringify(voice));
  assert.equal(b.last("voice").channel, "radio-1");
  for (let i = 0; i < 6; i++) next.message(a, JSON.stringify(chat));
  assert.equal(a.closed, 4008);
});

test("numbered radio allows a single speaker, explicit release and stale floor expiry", () => {
  let time = 0;
  const world = createLiveWorld({ game: harbor, now: () => time });
  const a = connect(world, ali), b = connect(world, lee), c = connect(world, jo);
  for (const s of [a, b, c]) s.tune("radio-20");
  const claim = (s, key) => {
    s.post({ type: "claim", key });
    return s.last("floor").status;
  };
  assert.equal(claim(a, 1), "granted");
  assert.equal(claim(b, 2), "busy");
  b.post(voice);
  assert.equal(c.last("voice"), undefined);
  a.post(voice);
  assert.equal(c.last("voice").handle, ali.handle);
  a.post({ type: "release", key: 99 });
  assert.equal(claim(b, 3), "busy");
  a.post({ type: "release", key: 1 });
  assert.equal(claim(b, 4), "granted");
  time = 1501;
  assert.equal(claim(a, 5), "granted");
  b.post(voice);
  assert.equal(b.last("floor").status, "expired");
  a.tune("public");
  assert.equal(claim(c, 6), "granted");
  world.close(c);
  assert.equal(claim(b, 7), "granted");
  for (let i = 0; i < 60; i++) {
    time += 1000;
    b.post(voice);
  }
  assert.equal(b.last("floor").status, "expired");
  a.tune("radio-20");
  assert.equal(claim(a, 8), "granted");
});

test("bad input, bans, player caps and rate limits fail closed", () => {
  const world = createLiveWorld({ game: harbor, maxPlayers: 2, screen: () => false });
  const a = connect(world, ali);
  const b = connect(world, { ...lee, talk: false });
  assert.equal(world.canJoin(ali.handle), true);
  assert.equal(world.canJoin(jo.handle), false);
  assert.equal(connect(world, jo).closed, 4008);
  a.post(chat);
  assert.equal(a.last("error").code, "screened");
  b.post(voice);
  assert.equal(b.last("error").code, "talk-disabled");
  for (const opus of ["AA", "", "A".repeat(1704), "??!!"]) {
    a.post({ ...voice, opus });
    assert.equal(a.last("error").code, "bad-voice");
  }
  a.post({ ...chat, text: "a".repeat(201) });
  assert.equal(a.last("error").code, "bad-chat");
  assert.equal(b.last("voice"), undefined);
  world.message(a, "x".repeat(8193));
  b.post({ type: "__proto__" });
  assert.equal(a.closed, 4002);
  assert.equal(b.closed, 4002);
});

test("SQLite restores player and shared state and isolates each world", async t => {
  let DatabaseSync;
  try { ({ DatabaseSync } = await import("node:sqlite")); }
  catch { return t.skip("node:sqlite unavailable"); }
  const folder = mkdtempSync(join(tmpdir(), "hearken-live-"));
  const path = join(folder, "test.db");
  let db = new DatabaseSync(path);
  try {
    const start = key => createLiveWorld({ game: harbor, store: sqliteLiveStore(db, key) });
    const a = connect(start("first"), ali);
    a.act("load", 0, "transfer");
    db.close();
    db = new DatabaseSync(path);
    assert.equal(connect(start("first"), ali).last("welcome").state.loaded, true);
    assert.equal(connect(start("first"), lee).last("welcome").state.dock, 3);
    assert.equal(connect(start("second"), ali).last("welcome").state.dock, 4);
  } finally {
    db.close();
    rmSync(folder, { recursive: true, force: true });
  }
});
