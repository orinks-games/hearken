// From the repository root: node server/test/live-wire.js [--worker | --lobby]
// A remote test may instead supply HEARKEN_LIVE_TEST_URL, HEARKEN_LIVE_ALI
// and HEARKEN_LIVE_LEE. Only use disposable accounts, never real saves.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createInterface } from "node:readline";
import { createLiveWorld, memoryAccounts, memoryLiveStore } from "../src/index.js";
import { serve } from "../src/node.js";
import { attachLive, accountLogin } from "../src/live-node.js";
import { harbor } from "../examples/harbor.js";
import { credentials, localWorker } from "./live-support.js";

async function start() {
  if (process.argv.includes("--lobby")) {
    const { localHarbor } = await import("../examples/harbor-local.js");
    const bytes = await readFile("target/wasm32-unknown-unknown/release/examples/pebbles.wasm");
    const server = await localHarbor({ bytes });
    return {
      lobby: true,
      env: {
        HEARKEN_LIVE_TEST_URL: server.origin.replace("http:", "ws:") + "/live/harbor",
        HEARKEN_LIVE_ALI: server.signIn("Ali"), HEARKEN_LIVE_LEE: server.signIn("Lee"),
        HEARKEN_LOBBY_BUILD: server.build,
      },
      close: server.close,
    };
  }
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
  const store = memoryLiveStore();
  const attach = () => attachLive(server, { path: "/live/harbor", world: createLiveWorld({ game: harbor, store }),
    authenticate: accountLogin({ accounts, team: () => "harbor" }) });
  let detach = attach();
  return {
    env: {
      HEARKEN_TEST_RESTART: "1",
      HEARKEN_LIVE_TEST_URL: "ws://127.0.0.1:" + server.address().port + "/live/harbor",
      HEARKEN_LIVE_ALI: await accounts.tokenFor("Ali"), HEARKEN_LIVE_LEE: await accounts.tokenFor("Lee"),
    },
    restart() { detach(); detach = attach(); },
    close() { detach(); server.close(); },
  };
}

const host = await start();
try {
  const child = spawn("cargo", [
    "test", "--locked", "-p", "hello-hearken", "--features", host.lobby ? "live,lobby" : "live",
    "--test", "live_wire", "--", "--ignored",
    "--nocapture", "--test-threads=1",
  ], { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, HEARKEN_TEST_RESTART: "", ...host.env } });
  const lines = createInterface({ input: child.stdout });
  lines.on("line", line => {
    console.log(line);
    if (line === "Restart the local world now") host.restart?.();
  });
  const [code] = await once(child, "exit");
  process.exitCode = code ?? 1;
} finally {
  await host.close();
}
