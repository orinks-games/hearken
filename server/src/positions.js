// Only the last accepted tile and the movement clock survive a disconnect.
// No session ids, names, tokens, or lists of other players go to disk.
// One world owns its position store. Both operations are synchronous so
// a move cannot be overtaken between checking the destination and saving it.

export function memoryPositions() {
  const rows = new Map();
  return {
    load(id) {
      const row = rows.get(id);
      return row ? { ...row } : null;
    },
    save(id, row) {
      rows.set(id, { ...row });
    },
  };
}

/**
 * Persistent positions for a single world on a Node server. Pass an open
 * node:sqlite DatabaseSync. The host owns the connection and closes it.
 * A namespace keeps independent worlds in one database apart.
 */
export function sqlitePositions(db, namespace = "default") {
  if (typeof namespace !== "string" || !namespace.trim()) throw new Error("Missing world name");
  db.exec(`CREATE TABLE IF NOT EXISTS hearken_positions (
    world TEXT NOT NULL, player TEXT NOT NULL, zone TEXT NOT NULL,
    x INTEGER NOT NULL, y INTEGER NOT NULL, ready INTEGER NOT NULL,
    PRIMARY KEY (world, player)
  ) WITHOUT ROWID`);
  const read = db.prepare(`SELECT zone, x, y, ready FROM hearken_positions
    WHERE world = ? AND player = ?`);
  const write = db.prepare(`INSERT INTO hearken_positions (world, player, zone, x, y, ready)
    VALUES (?, ?, ?, ?, ?, ?)
    ON CONFLICT(world, player) DO UPDATE SET
      zone = excluded.zone, x = excluded.x, y = excluded.y, ready = excluded.ready`);
  return {
    load(id) {
      return read.get(namespace, String(id)) ?? null;
    },
    save(id, { zone, x, y, ready }) {
      write.run(namespace, String(id), zone, x, y, ready);
    },
  };
}
