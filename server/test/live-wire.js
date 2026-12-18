// From the repository root: node server/test/live-wire.js [--worker]
// A remote test may instead supply HEARKEN_LIVE_TEST_URL, HEARKEN_LIVE_ALI
// and HEARKEN_LIVE_LEE. Only use disposable accounts, never real saves.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createLiveWorld, memoryAccounts } from "../src/index.js";
import { serve } from "../src/node.js";
import { attachLive, accountLogin } from "../src/live-node.js";
import { harbor } from "../examples/harbor.js";
import { credentials, localWorker } from "./live-support.js";

async function start() {
  if (process.env.HEARKEN_LIVE_TEST_URL) {
    if (!process.env.HEARKEN_LIVE_ALI || !process.env.HEARKEN_LIVE_LEE) throw new Error("Missing test accounts");
    return { env: {}, close() {} };
  }
  if (process.argv.includes("--worker")) {
    const { bindings, tokens } = credentials();
    const worker = await localWorker(bindings);
    return { env: { HEARKEN_LIVE_TEST_URL: worker.url, HEARKEN_LIVE_ALI: tokens[0],
      HEARKEN_LIVE_LEE: tokens[1] }, close: worker.close };
  }
  const accounts = memoryAccounts();
  const server = await serve(() => new Response(null, { status: 404 }), { port: 0 });
  const detach = attachLive(server, { path: "/live/harbor", world: createLiveWorld({ game: harbor }),
    authenticate: accountLogin({ accounts, team: () => "harbor" }) });
  return {
    env: {
      HEARKEN_LIVE_TEST_URL: "ws://127.0.0.1:" + server.address().port + "/live/harbor",
      HEARKEN_LIVE_ALI: await accounts.tokenFor("Ali"), HEARKEN_LIVE_LEE: await accounts.tokenFor("Lee"),
    },
    close() { detach(); server.close(); },
  };
}

const host = await start();
try {
  const child = spawn("cargo", [
    "test", "--locked", "-p", "hello-hearken", "--features", "live", "--test", "live_wire", "--", "--ignored",
    "--nocapture", "--test-threads=1",
  ], { stdio: "inherit", env: { ...process.env, ...host.env } });
  const [code] = await once(child, "exit");
  process.exitCode = code ?? 1;
} finally {
  await host.close();
}
