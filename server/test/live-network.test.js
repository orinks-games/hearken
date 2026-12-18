import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { memoryAccounts, createLiveWorld } from "../src/index.js";
import { serve } from "../src/node.js";
import { attachLive, accountLogin } from "../src/live-node.js";
import { harbor } from "../examples/harbor.js";
import { credentials, localWorker, dial, exercise } from "./live-support.js";

test("a second local launch cannot take an active server's port", async () => {
  const host = await serve(() => new Response("active"), { port: 0 });
  try {
    const { port } = host.address();
    await assert.rejects(serve(() => new Response("replacement"), { port }), { code: "EADDRINUSE" });
    assert.equal(await (await fetch("http://127.0.0.1:" + port)).text(), "active");
  } finally {
    host.close();
  }
});

test("the Node host orders live actions and authenticates through Hearken accounts", async () => {
  const accounts = memoryAccounts();
  const server = await serve(() => new Response(null, { status: 404 }), { port: 0 });
  const detach = attachLive(server, {
    path: "/live/harbor", world: createLiveWorld({ game: harbor }), authenticate: accountLogin({ accounts }),
  });
  try {
    await exercise("ws://127.0.0.1:" + server.address().port + "/live/harbor",
      [await accounts.tokenFor("Ali"), await accounts.tokenFor("Lee")]);
  } finally {
    detach();
    server.close();
  }
});

test("the Worker accepts only invited accounts and the SQLite world survives a runtime restart", async () => {
  const path = mkdtempSync(join(tmpdir(), "hearken-durable-"));
  const { bindings, tokens } = credentials();
  let worker;
  try {
    worker = await localWorker(bindings, path);
    await exercise(worker.url, tokens);
    await worker.close();
    worker = await localWorker(bindings, path);
    const a = dial(worker.url, tokens[0]);
    try {
      const frame = await a.read("welcome");
      assert.equal(frame.state.loaded, true);
      assert.equal(frame.state.dock, 3);
    } finally {
      a.ws.terminate();
    }
  } finally {
    await worker?.close();
    rmSync(path, { recursive: true, force: true });
  }
});
