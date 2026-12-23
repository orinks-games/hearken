#!/usr/bin/env node
// Two human-controlled desktop clients on one machine, with separate saves.
// Build the template in debug mode with live,lobby. Neither client needs
// the agent server. No keyboard input or microphone is automated.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { sqliteLiveStore } from "../src/index.js";
import { localHarbor } from "../examples/harbor-local.js";

const exe = resolve(process.argv[2] ?? "target/debug/hello-hearken.exe");
const modulePath = resolve(process.argv[3] ?? "target/wasm32-unknown-unknown/release/examples/pebbles.wasm");
const root = resolve(process.argv[4] ?? "target/harbor-pair");
const prefix = process.argv[5] ?? "HELLO_HEARKEN";
if (!/^[A-Z][A-Z0-9_]*$/.test(prefix)) throw new Error("Invalid game environment prefix.");
if (!existsSync(exe)) throw new Error("Build hello-hearken in debug mode with live,lobby first.");
let db;
const host = await localHarbor({
  bytes: readFileSync(modulePath),
  port: 29743,
  openStore() {
    mkdirSync(root, { recursive: true });
    db = new DatabaseSync(join(root, "harbor.sqlite"));
    return sqliteLiveStore(db, "harbor");
  },
});

async function play(name) {
  const token = host.signIn(name);
  const profile = join(root, "playtest-" + name.toLowerCase());
  mkdirSync(profile, { recursive: true });
  const file = join(profile, "settings.json");
  const settings = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : {};
  settings.online = { ...settings.online, name, token, guest: false };
  writeFileSync(file, JSON.stringify(settings), { mode: 0o600 });
  const game = spawn(exe, [], {
    env: { ...process.env, [`${prefix}_ONLINE_URL`]: host.origin, [`${prefix}_DATA_DIR`]: root,
      [`${prefix}_TEST_PROFILE`]: name, HEARKEN_RULES_ID: host.build },
    stdio: ["ignore", "ignore", "inherit"],
    // These are the two interactive GUI windows. Hiding them on Windows
    // would also hide them from Alt+Tab and the screen reader.
    windowsHide: false,
  });
  try {
    console.log("Started " + name + " in process " + game.pid);
    const [code] = await once(game, "exit");
    if (code !== 0) throw new Error(name + "'s window exited with status " + code);
  } finally {
    host.signOut(token);
    if (existsSync(file)) {
      const current = JSON.parse(readFileSync(file, "utf8"));
      if (current.online?.token === token) {
        delete current.online.token;
        delete current.online.name;
        writeFileSync(file, JSON.stringify(current), { mode: 0o600 });
      }
    }
  }
}

try {
  const results = await Promise.allSettled([play("Alex"), play("Lee")]);
  for (const r of results) if (r.status === "rejected") throw r.reason;
} finally {
  host.close();
  db.close();
}
