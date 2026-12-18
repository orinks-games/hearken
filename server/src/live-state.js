// One writer per world. The game state and its recent action receipts are
// committed together so a lost acknowledgement never repeats a delivery.
import { refuse } from "./refusal.js";

const encoder = new TextEncoder();
export const bytes = text => encoder.encode(text).length;
export const actionId = id => typeof id === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(id);

export function memoryLiveStore() {
  const items = new Map();
  return {
    load: key => structuredClone(items.get(key) ?? null),
    save: (key, value) => items.set(key, structuredClone(value)),
  };
}

// The host owns the DatabaseSync and its lifetime.
export function sqliteLiveStore(db, world) {
  if (typeof world !== "string" || !world.trim()) throw new Error("Missing world name");
  db.exec(`CREATE TABLE IF NOT EXISTS hearken_live (
    world TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL,
    PRIMARY KEY(world, name)) WITHOUT ROWID`);
  const get = db.prepare("SELECT value FROM hearken_live WHERE world = ? AND name = ?");
  const put = db.prepare(`INSERT INTO hearken_live VALUES (?, ?, ?)
    ON CONFLICT(world, name) DO UPDATE SET value = excluded.value`);
  return {
    load: key => JSON.parse(get.get(world, key)?.value ?? "null"),
    save(key, value) { put.run(world, key, JSON.stringify(value)); },
  };
}

function freeze(value) {
  if (value && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const child of Object.values(value)) freeze(child);
  }
  return value;
}

export function liveState(game, store, now) {
  let row = store.load("state");
  function write(next) {
    if (!Number.isSafeInteger(next.revision) || !next.data || typeof next.data !== "object"
        || typeof next.data.then === "function") throw new Error("Invalid live state");
    const json = JSON.stringify(next);
    if (bytes(json) > 512 * 1024) throw refuse("world-full");
    const saved = freeze(JSON.parse(json));
    store.save("state", saved);
    row = saved;
  }
  if (row === null) {
    const at = now();
    write({ format: 1, revision: 0, updated: at, data: game.start(at), receipts: [] });
  } else {
    if (row.format !== 1 || !Number.isSafeInteger(row.revision) || !Array.isArray(row.receipts)
        || !row.data || !Number.isSafeInteger(row.updated)) throw new Error("Invalid live save");
    freeze(row);
  }
  return {
    get data() { return row.data; },
    get revision() { return row.revision; },
    advance() {
      const at = now();
      if (!game.advance || at <= row.updated) return false;
      const data = game.advance({ state: structuredClone(row.data), from: row.updated, now: at });
      if (data === null) return false;
      write({ ...row, data, updated: at, revision: row.revision + 1 });
      return true;
    },
    act(player, { id, revision, action }) {
      if (!actionId(id) || !Number.isSafeInteger(revision) || revision < 0 ||
          !action || typeof action !== "object" || Array.isArray(action)) throw refuse("bad-action");
      const input = JSON.stringify(action);
      if (bytes(input) > 1024) throw refuse("bad-action");
      const previous = row.receipts.find(r => r.handle === player.handle && r.id === id);
      if (previous) {
        if (previous.input !== input || previous.revision !== revision + 1) throw refuse("id-reused");
        return { revision: previous.revision, changed: false };
      }
      if (revision !== row.revision) throw refuse("stale-revision");
      const at = Math.max(now(), row.updated);
      const data = game.act({ state: structuredClone(row.data), player, action, now: at });
      const receipt = { handle: player.handle, id, revision: revision + 1, input };
      write({ ...row, revision: revision + 1, updated: at, data,
        receipts: [...row.receipts.slice(-63), receipt] });
      return { revision: row.revision, changed: true };
    },
  };
}
