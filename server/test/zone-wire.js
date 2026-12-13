// Drive the public Rust client against a real, ephemeral loopback service.
// Run from the repository root with node server/test/zone-wire.js.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createService, createWorld, memoryAccounts, memoryLimiter, memoryRooms } from "../src/index.js";
import { serve } from "../src/node.js";

const accounts = memoryAccounts();
const world = createWorld({
  start: "quay", stepMs: 1,
  zones: {
    quay: { width: 3, height: 1, spawn: { x: 0, y: 0 }, gates: [{ x: 2, y: 0, to: "loft" }] },
    loft: { width: 2, height: 3, spawn: { x: 1, y: 2 } },
  },
});
const service = createService({
  accounts, world, rooms: memoryRooms(), limiter: memoryLimiter(),
  handlers: {}, basePath: "/test",
});
const server = await serve(service.fetch, { port: 0 });
try {
  const child = spawn("cargo", [
    "test", "--locked", "-p", "hearken-rooms", "--test", "zone_wire", "--", "--ignored",
  ], {
    stdio: "inherit",
    env: {
      ...process.env,
      HEARKEN_TEST_WORLD: `http://127.0.0.1:${server.address().port}/test`,
      HEARKEN_TEST_ALI: await accounts.tokenFor("Ali"),
      HEARKEN_TEST_LEE: await accounts.tokenFor("Lee"),
    },
  });
  const [code] = await once(child, "exit");
  process.exitCode = code ?? 1;
} finally {
  server.close();
}
