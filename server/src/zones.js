// A world runs on one service instance. Only the host defines walkable tiles
// and gates. Clients ask to take a step and receive the server's view.
import { onlinePlayer } from "./rooms.js";
import { VISIBILITY, visibleTo } from "./lobby.js";
import { memoryPositions } from "./positions.js";

const key = (x, y) => `${x},${y}`;
const invalid = (status, error) => ({ status, error });
const actions = new Set(["enter", "look", "move", "leave"]);

function integer(value, min, max, label) {
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    throw new RangeError(`Invalid ${label}`);
  }
  return value;
}

function mapZone(id, spec, size) {
  if (!/^[a-z0-9][a-z0-9-]{0,31}$/.test(id)) throw new Error(`Invalid zone name: ${id}`);
  const width = integer(spec.width, 1, 1_000_000, "width");
  const height = integer(spec.height, 1, 1_000_000, "height");
  const capacity = integer(spec.capacity ?? 1024, 1, 100_000, "capacity");
  const inside = ({ x, y }) => Number.isInteger(x) && x >= 0 && x < width
    && Number.isInteger(y) && y >= 0 && y < height;
  const walls = new Set();
  for (const tile of spec.walls ?? []) {
    if (!inside(tile)) throw new Error(`Wall outside ${id}`);
    walls.add(key(tile.x, tile.y));
  }
  const open = (tile) => inside(tile) && !walls.has(key(tile.x, tile.y));
  if (!spec.spawn || !open(spec.spawn)) throw new Error(`Invalid spawn for ${id}`);
  const spawn = { zone: id, x: spec.spawn.x, y: spec.spawn.y };
  const gates = new Map();
  for (const gate of spec.gates ?? []) {
    const tile = key(gate.x, gate.y);
    if (!open(gate) || gates.has(tile) || tile === key(spawn.x, spawn.y)) {
      throw new Error(`Invalid gate in ${id}`);
    }
    gates.set(tile, gate.to);
  }

  // Buckets are wider than the sight radius. Looking around visits at most
  // nine buckets, including when a player stands on a boundary.
  const cells = new Map();
  const cell = (n) => Math.floor(n / size);
  const bucket = ({ x, y }) => key(cell(x), cell(y));
  let count = 0;
  return {
    id, gates, open, spawn,
    full: () => count >= capacity,
    add(actor) {
      const k = bucket(actor);
      if (!cells.has(k)) cells.set(k, new Set());
      cells.get(k).add(actor);
      count++;
    },
    remove(actor) {
      const k = bucket(actor);
      const group = cells.get(k);
      if (!group?.delete(actor)) throw new Error("Missing player in zone index");
      if (group.size === 0) cells.delete(k);
      count--;
    },
    *neighbors(actor) {
      const cx = cell(actor.x);
      const cy = cell(actor.y);
      for (let y = cy - 1; y <= cy + 1; y++) {
        for (let x = cx - 1; x <= cx + 1; x++) {
          const group = cells.get(key(x, y));
          if (group) yield* group;
        }
      }
    },
  };
}

function comesBefore(distance, handle, other) {
  return distance < other.distance || (distance === other.distance && handle < other.handle);
}

// Keep only the closest few even when a crowd meets at the same gate.
function visible(zone, actor, hidden, radius, limit) {
  const recipients = [];
  const range = radius * radius;
  let more = false;
  for (const neighbor of zone.neighbors(actor)) {
    if (neighbor === actor) continue;
    const distance = (neighbor.x - actor.x) ** 2 + (neighbor.y - actor.y) ** 2;
    if (distance > range) continue;
    const { handle, name, x, y } = neighbor;
    // Only a visible player can establish overflow. After that, a player
    // behind the cutoff cannot change the list or the overflow flag.
    if (more && !comesBefore(distance, handle, recipients[limit - 1])) continue;
    if (hidden(neighbor)) continue;
    if (recipients.length === limit) more = true;
    let lo = 0;
    let hi = recipients.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (comesBefore(distance, handle, recipients[mid])) hi = mid;
      else lo = mid + 1;
    }
    if (lo < limit) recipients.splice(lo, 0, { handle, name, x, y, distance });
    if (recipients.length > limit) recipients.pop();
  }
  return { nearby: recipients.map(({ handle, name, x, y }) => ({ handle, name, x, y })), more };
}

/**
 * One authoritative world. Sessions and the neighborhood index are live
 * state. Only the account's last accepted position survives a restart.
 */
export function createWorld({
  zones, start, positions = memoryPositions(), radius = 8, limit = 32,
  leaseMs = 30_000, stepMs = 200,
}) {
  integer(radius, 1, 10_000, "sight radius");
  integer(limit, 1, 128, "nearby limit");
  integer(leaseMs, 1000, 3_600_000, "lease duration");
  integer(stepMs, 1, leaseMs, "step interval");
  const map = new Map(Object.entries(zones).map(([id, spec]) => [id, mapZone(id, spec, radius + 1)]));
  if (!map.has(start)) throw new Error("Unknown starting zone");
  for (const zone of map.values()) {
    for (const to of zone.gates.values()) {
      if (!map.has(to)) throw new Error(`Unknown gate destination in ${zone.id}`);
    }
  }
  const active = new Map(); // ordered by last successful action
  function remove(actor) {
    active.delete(actor.id);
    map.get(actor.zone).remove(actor);
  }
  function expire(now) {
    for (const actor of active.values()) {
      if (actor.expires > now) break;
      remove(actor);
    }
  }
  function view(actor, now, hidden) {
    active.delete(actor.id);
    actor.expires = now + leaseMs;
    active.set(actor.id, actor);
    const { session, seq, zone, x, y } = actor;
    return { body: { session, seq, zone, x, y, ...visible(map.get(zone), actor, hidden, radius, limit) } };
  }
  function save(id, tile, ready) {
    const result = positions.save(id, { zone: tile.zone, x: tile.x, y: tile.y, ready });
    if (result?.then) throw new Error("A position store must save synchronously");
  }
  function enter(player, old, now, hidden) {
    const saved = old ?? positions.load(player.id);
    if (saved?.then) throw new Error("A position store must load synchronously");
    const previous = saved && map.get(saved.zone);
    const tile = previous?.open(saved) && !previous.gates.has(key(saved.x, saved.y))
      ? saved : map.get(start).spawn;
    const zone = map.get(tile.zone);
    if (old?.zone !== tile.zone && zone.full()) return invalid(409, "zone-full");
    const ready = Number.isSafeInteger(tile.ready) ? Math.min(tile.ready, now + stepMs) : now;
    const actor = {
      id: player.id, handle: player.handle, name: player.name,
      show: player.show, friends: player.friends,
      zone: tile.zone, x: tile.x, y: tile.y, ready,
      session: crypto.randomUUID(), seq: 0,
    };
    if (tile !== saved) save(player.id, tile, ready);
    if (old) remove(old);
    zone.add(actor);
    return view(actor, now, hidden);
  }
  function move(actor, { dx, dy, seq }, now, hidden) {
    if (!Number.isInteger(dx) || !Number.isInteger(dy) || Math.abs(dx) + Math.abs(dy) !== 1
        || !Number.isInteger(seq) || seq < 1 || seq > 0xffffffff) return invalid(400, "bad-request");
    if (seq === actor.seq && dx === actor.dx && dy === actor.dy) return view(actor, now, hidden);
    if (seq !== actor.seq + 1) return invalid(409, "stale-sequence");
    if (now < actor.ready) return invalid(429, "too-fast");
    const here = map.get(actor.zone);
    const tile = { zone: actor.zone, x: actor.x + dx, y: actor.y + dy };
    if (!here.open(tile)) return invalid(409, "blocked");
    const next = map.get(here.gates.get(key(tile.x, tile.y)));
    if (next && next !== here && next.full()) return invalid(409, "zone-full");
    const destination = next?.spawn ?? tile;
    const ready = now + stepMs;
    // No await between checking capacity, committing the move and indexing
    // the new tile. A failed write leaves the old tile and sequence intact.
    save(actor.id, destination, ready);
    here.remove(actor);
    Object.assign(actor, destination, { seq, dx, dy, ready });
    (next ?? here).add(actor);
    return view(actor, now, hidden);
  }
  return {
    act(player, action, body, now, hidden) {
      expire(now);
      const actor = active.get(player.id);
      if (action === "enter") return enter(player, actor, now, hidden);
      if (!actor || actor.session !== body.session) return invalid(409, "stale-session");
      actor.show = player.show;
      actor.friends = player.friends;
      if (action === "move") return move(actor, body, now, hidden);
      if (action === "look") return view(actor, now, hidden);
      if (action !== "leave") return invalid(400, "bad-request");
      remove(actor);
      return { body: { ok: true } };
    },
  };
}

export function zoneRoutes(deps) {
  const { world, rooms, limiter, readJson, now, json, error } = deps;
  const limit = deps.limits?.zoneActionsPerMinute ?? 600;
  return async (request, method, parts) => {
    const action = parts[1];
    if (method !== "POST" || parts.length !== 2 || !actions.has(action)) return error(404, "not-found");
    const player = await onlinePlayer(request, deps);
    if (!player) return error(401, "signed-out");
    if (!(await limiter.allow(`zones:${player.id}`, limit, 60_000))) return error(429, "rate-limited");
    const body = await readJson(request, 1024);
    if (!body || typeof body !== "object" || Array.isArray(body)) return error(400, "bad-request");
    player.show = body.show ?? "everyone";
    if (!VISIBILITY.includes(player.show)) return error(400, "bad-request");
    player.friends = new Set(player.show === "friends" && rooms ? await rooms.friendsOf(player.id) : []);
    const relations = rooms ? await rooms.relations(player.id)
      : { blocked: new Set(), blockedBy: new Set(), muted: new Set() };
    // Apply both the zone client's setting and the current lobby setting,
    // even if the lobby changes between two steps. Filter before counting.
    const hidden = (other) => {
      if (relations.muted.has(other.handle) || !visibleTo(other, player, relations)) return true;
      const live = deps.presence?.get(other.id);
      return live && !visibleTo(live, player, relations);
    };
    const result = world.act(player, action, body, now(), hidden);
    return result.error ? error(result.status, result.error) : json(result.body);
  };
}
