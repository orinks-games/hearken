// Test credentials last only for this test run. Keep the bearer values in
// the parent process and pass only their digests to the private example.
import { randomBytes, createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { WebSocket } from "ws";
import assert from "node:assert/strict";
import { once } from "node:events";

export function credentials(names = ["Ali", "Lee"]) {
  const players = {};
  const tokens = names.map(name => {
    const token = randomBytes(32).toString("hex");
    players[createHash("sha256").update(token).digest("hex")] = {
      name, handle: randomBytes(8).toString("hex"), expires: Date.now() + 30 * 60_000, team: "harbor",
    };
    return token;
  });
  return { tokens, bindings: { HEARKEN_PLAYERS: JSON.stringify(players) } };
}

export async function localWorker(bindings, persist = false) {
  const { Miniflare } = await import("miniflare");
  const root = new URL("..", import.meta.url);
  const mainModule = "examples/cloudflare/live-worker.js";
  const modules = {};
  for (const path of [mainModule, "examples/harbor.js", "src/live.js", "src/live-state.js",
    "src/room-state.js", "src/rules.js", "src/refusal.js"]) {
    modules[path] = { type: "esm", contents: readFileSync(new URL(path, root), "utf8") };
  }
  const mf = new Miniflare({
    host: "127.0.0.1", port: 0, cf: false, telemetry: { enabled: false }, enableDevRegistry: false,
    resourcePersistencePath: persist || undefined,
    workers: [{ config: {
      name: "harbor", compatibilityDate: "2026-05-01",
      manifest: { mainModule, modulesRoot: fileURLToPath(root), modules },
      env: {
        HEARKEN_PLAYERS: { type: "text", value: bindings.HEARKEN_PLAYERS },
        WORLDS: { type: "durable-object", worker: "harbor", exportName: "HarborWorld" },
      },
      exports: { HarborWorld: { type: "durable-object", storage: "sqlite" } },
    } }],
  });
  try {
    const url = (await mf.ready).origin.replace(/^http:/, "ws:") + "/live/harbor";
    return { url, close: () => mf.dispose() };
  } catch (e) {
    await mf.dispose();
    throw e;
  }
}

export function dial(url, token) {
  const ws = new WebSocket(url, { headers: { authorization: "Bearer " + token }, handshakeTimeout: 8000 });
  const queue = [];
  let next;
  ws.on("message", raw => {
    queue.push(JSON.parse(raw.toString()));
    next?.();
  });
  ws.on("error", () => next?.());
  ws.on("close", () => next?.());
  return {
    ws,
    send(frame) { ws.send(JSON.stringify(frame)); },
    async read(type) {
      const deadline = Date.now() + 8000;
      while (true) {
        while (queue.length) {
          const frame = queue.shift();
          if (frame.type === type) return frame;
          if (frame.type === "error") throw new Error("Unexpected server refusal: " + frame.code);
        }
        if (ws.readyState >= WebSocket.CLOSING) throw new Error("Closed before " + type);
        if (Date.now() >= deadline) throw new Error("Timed out waiting for " + type);
        await new Promise(resolve => {
          const timer = setTimeout(resolve, deadline - Date.now());
          next = () => { clearTimeout(timer); resolve(); };
        });
        next = null;
      }
    },
  };
}

export async function exercise(url, [first, second]) {
  const invalid = dial(url, "0".repeat(64));
  const [, response] = await once(invalid.ws, "unexpected-response");
  response.resume();
  invalid.ws.terminate();
  assert.equal(response.statusCode, 401);
  const a = dial(url, first);
  let b, c;
  try {
    const me = await a.read("welcome");
    b = dial(url, second);
    const other = await b.read("welcome");
    assert.notEqual(other.handle, me.handle);
    assert.equal(other.players[0].handle, me.handle);
    await a.read("snapshot");
    a.send({ type: "act", id: "load", revision: me.revision, action: { kind: "transfer" } });
    const ack = await a.read("ack");
    assert.equal(ack.revision, me.revision + 1);
    const after = await b.read("snapshot");
    assert.equal(after.state.dock, me.state.dock - 1);
    assert.equal(after.state.loaded, false);
    a.send({ type: "chat", text: "Crate loaded." });
    assert.equal((await b.read("chat")).text, "Crate loaded.");
    for (const person of [a, b]) {
      person.send({ type: "tune", channel: "radio-9" });
      assert.equal((await person.read("tuned")).channel, "radio-9");
    }
    a.send({ type: "claim", key: 1 });
    assert.equal((await a.read("floor")).status, "granted");
    b.send({ type: "claim", key: 2 });
    assert.equal((await b.read("floor")).status, "busy");
    a.send({ type: "voice", seq: 7, opus: "+P/+" });
    const voice = await b.read("voice");
    assert.equal(voice.handle, me.handle);
    assert.equal(voice.seq, 7);
    const closed = once(a.ws, "close");
    c = dial(url, first);
    const rejoined = await c.read("welcome");
    assert.equal((await closed)[0], 4009);
    assert.equal(rejoined.state.loaded, true);
    assert.equal(rejoined.channel, "public");
    c.send({ type: "act", id: "load", revision: me.revision, action: { kind: "transfer" } });
    assert.equal((await c.read("ack")).revision, ack.revision);
    assert.equal((await c.read("snapshot")).state.dock, after.state.dock);
  } finally {
    for (const client of [a, b, c]) client?.ws.terminate();
  }
}
