// Local only. Measure delivery through Miniflare, never a deployed world.
// The wire tests verify the codec separately. This test sends representative
// 60-byte payloads at a 20 ms cadence and checks delivery to every listener.
import assert from "node:assert/strict";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";
import { credentials, dial, localWorker } from "./live-support.js";

const capacity = 32;
const count = 250;
const names = Array.from({ length: capacity + 1 }, (_, n) => "Crew " + (n + 1));
const { tokens, bindings } = credentials(names);
const worker = await localWorker(bindings);
const peers = [];
try {
  let revision;
  for (let i = 0; i < capacity; ++i) {
    const peer = dial(worker.url, tokens[i]);
    peers.push(peer);
    const welcome = await peer.read("welcome");
    assert.equal(welcome.players.length, i);
    revision = welcome.revision;
  }
  const full = dial(worker.url, tokens[capacity]);
  const [, response] = await once(full.ws, "unexpected-response", { signal: AbortSignal.timeout(8000) });
  response.resume();
  full.ws.terminate();
  assert.equal(response.statusCode, 429);

  await Promise.all(peers.map(async peer => {
    peer.send({ type: "tune", channel: "radio-9" });
    assert.equal((await peer.read("tuned")).channel, "radio-9");
  }));
  const [sender, ...listeners] = peers;
  sender.send({ type: "claim", key: 1 });
  assert.equal((await sender.read("floor")).status, "granted");
  const sent = [];
  const lag = [];
  const received = listeners.map(peer => {
    const frames = [];
    peer.ws.on("message", raw => {
      const f = JSON.parse(raw.toString());
      if (f.type === "voice") {
        frames.push(f.seq);
        lag.push(performance.now() - sent[f.seq]);
      }
    });
    return frames;
  });
  const opus = Buffer.alloc(60).toString("base64");
  const started = performance.now();
  for (let seq = 0; seq < count; ++seq) {
    if (seq === 50) {
      listeners[0].send({ type: "act", id: "east", revision, action: { kind: "east" } });
    }
    sent.push(performance.now());
    sender.send({ type: "voice", opus, seq });
    await delay(20);
  }
  sender.send({ type: "release", key: 1 });
  sender.send({ type: "chat", text: "Finished." });
  // The chat frame follows all voice frames on each socket.
  await Promise.all(peers.map(async peer => {
    const state = await peer.read("snapshot");
    assert.equal(state.revision, revision + 1);
    assert.equal(state.state.x, peer === listeners[0] ? 1 : 0);
    assert.equal((await peer.read("chat")).text, "Finished.");
  }));
  const expected = Array.from({ length: count }, (_, i) => i);
  for (const seq of received) assert.deepEqual(seq, expected);
  lag.sort((a, b) => a - b);
  const percentile = p => lag[Math.ceil(lag.length * p) - 1].toFixed(1);
  console.log(`Local Worker, ${capacity} players, extra connection refused. ${lag.length} ordered deliveries over ${((performance.now() - started) / 1000).toFixed(2)} s.`);
  console.log(`One sender to ${listeners.length} listeners. Local relay time p50 ${percentile(.50)} ms, p95 ${percentile(.95)} ms. No device, codec or Internet latency included.`);
} finally {
  for (const peer of peers) peer.ws.terminate();
  await worker.close();
}
