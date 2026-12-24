// Players are known to each other by handle: a short stable id made from
// the account, never the account id itself. Mutes and blocks are kept per
// handle pair and never shown to the other side: a muted player's lines
// are left out of what the muter reads; a block does that both ways and
// keeps the two out of each other's direct rooms, Play-with-anyone games,
// open tables and (in a channel) joins, leaves and member lists. A block is
// never told: an invite across one is kept as sent and never delivered,
// and a code to a table with someone who blocked you is "no such game".
// Blocking also removes the friend and withdraws the blocker's invites.
//
// A kind may offer ready lines (`quick: { id: "fallback text" }`): sent as
// `{ type: "chat", quick: id }`, each client says them in its own words.
// `guest_chat` says what a guest may send: "all" (default), "quick" or
// "none". `chat_limit` takes `per_minute`, `gap` (seconds) and `max_chars`.
//
// The room's phase is an explicit state machine (`PHASES`, `transition`):
//   waiting   -> playing   start, or the last seat filled
//   waiting   -> closed    the last member left, or idle past the limit
//   playing   -> finished  the rules ended (a turn, a seat leaving, a forfeit)
//   playing   -> abandoned idle past the handler's idle_limit
//   open      -> closed    a channel emptied or idle past its limit (a named
//                          channel stays open), or a direct room left
// finished, closed and abandoned are final. An event on a room in the
// wrong phase is refused as 409 wrong-phase, naming the phase.
//
// docs/online.md in the Hearken repository is the protocol in full.

import { refuse } from "./refusal.js";
import { sha256Hex } from "./rules.js";

export const PHASES = ["waiting", "playing", "finished", "closed", "abandoned", "open"];
export const FINAL_PHASES = ["finished", "closed", "abandoned"];

/** The phase changes a room may make. Anything else is a bug, not a state. */
const TRANSITIONS = {
  waiting: ["playing", "closed"],
  playing: ["finished", "abandoned"],
  open: ["closed"],
  finished: [],
  closed: [],
  abandoned: [],
};

/** `room` moved to `phase`, or throws: a room never jumps a phase it cannot. */
export function transition(room, phase, now) {
  if (!TRANSITIONS[room.phase]?.includes(phase)) {
    throw new Error(`a room cannot go from ${room.phase} to ${phase}`);
  }
  room.phase = phase;
  room.updatedAt = now;
  if (phase === "playing") room.turnStartedAt = now;
  return room;
}

// Invite codes: six letters a voice does not blur (no O/0, I/1/L, S/5, Z/2),
// the alphabet the connect codes use.
export const ROOM_CODE_ALPHABET = "ABCDEFGHJKMNPQRTUVWXY346789";
export const ROOM_CODE_LENGTH = 6;

export function mintRoomCode() {
  const bytes = new Uint8Array(ROOM_CODE_LENGTH);
  crypto.getRandomValues(bytes);
  let code = "";
  for (const b of bytes) code += ROOM_CODE_ALPHABET[b % ROOM_CODE_ALPHABET.length];
  return code;
}

/** What a player typed, as a room code: any case, spaces and dashes dropped. */
export function normalizeRoomCode(text) {
  const raw = String(text ?? "").toUpperCase().replace(/[\s-]+/g, "");
  if (raw.length !== ROOM_CODE_LENGTH || [...raw].some((c) => !ROOM_CODE_ALPHABET.includes(c))) return "";
  return raw;
}

/** Seats in a match: the seat rides in the top four bits of each input code. */
export const MAX_SEATS = 16;
/** Members of a channel, which has no input codes to fit them in. */
export const MAX_CHANNEL_SEATS = 500;
export const MAX_SEATED_CODE = 0xffe;
export const MAX_INPUTS_PER_TURN = 256;
export const MAX_CHAT_CHARS = 200;
export const MAX_TAG_CHARS = 64;
export const MAX_NAME_CHARS = 32;
export const MAX_EVENTS = 65_536;
export const PAGE = 500;
/** How many lines a history read hands back at most. */
export const MAX_HISTORY = 100;
/** The lines a report carries: the reported member's most recent ones. */
export const REPORT_LINES = 20;
/** Lines from anyone kept either side of a reported line. */
export const REPORT_CONTEXT = 10;
export const GUEST_CHAT = ["all", "quick", "none"];
export const HANDLE_LENGTH = 16;
export const MUTE_MODES = ["mute", "block", "none"];

/** A line as it may be spoken: no control or invisible characters, one space between words. */
export function cleanText(text, max = MAX_CHAT_CHARS) {
  let out = "";
  for (const ch of String(text ?? "")) {
    const cp = ch.codePointAt(0);
    const control = cp < 0x20 || (cp >= 0x7f && cp <= 0x9f);
    const invisible =
      (cp >= 0x200b && cp <= 0x200f) ||
      (cp >= 0x202a && cp <= 0x202e) ||
      (cp >= 0x2060 && cp <= 0x2064) ||
      cp === 0xfeff ||
      (cp >= 0xfff9 && cp <= 0xfffb);
    if (control || invisible) continue;
    out += ch;
  }
  out = out.replace(/\s+/g, " ").trim();
  return [...out].slice(0, max).join("");
}

/** A channel name as the store keys it: lower case, one space between words. */
export function normalizeChannelName(text) {
  return cleanText(text, MAX_NAME_CHARS).toLowerCase();
}

/**
 * A player's handle: what other players know them by. Stable for the
 * account, short enough to compare, and not the account id, which never
 * leaves the server.
 */
export async function handleOf(playerId, key = "") {
  // With a key, a handle cannot be worked out from an account id someone
  // has seen elsewhere (a public profile page, say).
  const input = key ? `hearken-handle:${key}:${playerId}` : `hearken-handle:${playerId}`;
  const hex = await sha256Hex(new TextEncoder().encode(input));
  return hex.slice(0, HANDLE_LENGTH);
}

export function isHandle(text) {
  return typeof text === "string" && new RegExp(`^[0-9a-f]{${HANDLE_LENGTH}}$`).test(text);
}

// One identity for rooms and shared maps. Public handles can be blocked or
// reported without handing another player the underlying account id.
export async function onlinePlayer(request, { bearer, accounts, handleKey, rooms }) {
  const token = bearer(request);
  const player = token ? await accounts.player(token) : null;
  if (!player) return null;
  const known = { ...player, handle: await handleOf(player.id, handleKey) };
  if (rooms) await rooms.rememberPlayer(known);
  return known;
}

export function randomId() {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}

/**
 * Rooms in memory: for the dev server, tests, and as the reference for a
 * real store. What a store backed by Convex, SQL or a key-value store must
 * do the same way:
 *
 * - `append` is atomic: one `seq` per event, in order, with no gaps. Two
 *   appends to one room at once get different seqs and both are kept.
 * - `create` gives the room an id and keeps its code unique among rooms
 *   that are not in a final phase, and a named channel unique for its kind.
 * - `save` writes the room record as a whole; the service reads, changes
 *   and saves a room within one request, and a store that can should do
 *   that under the room's lock (a Convex mutation does).
 * - `prune` drops a room's events older than a moment, keeping `seq`
 *   numbering as it was: a client's `after` cursor still means the same.
 * - Players are remembered by handle (`rememberPlayer`, `playerByHandle`)
 *   so a direct room can seat someone who is not in the room yet, and
 *   `relations` answers who a player has muted or blocked, and who has
 *   blocked them, in one read.
 * - The lobby keeps invites (`saveInvite`, `getInvite`, `invitesFor`,
 *   `dropInvite`) and one-sided friends (`setFriend`, `friendsOf`). Presence
 *   is not stored: it lives in memory (lobby.js `memoryPresence`).
 */
export function memoryRooms() {
  const rooms = new Map(); // id -> room
  const logs = new Map(); // id -> events
  const players = new Map(); // handle -> { id, name, guest, handle }
  const mutes = new Map(); // player id -> Map(handle -> "mute" | "block")
  const blockedBy = new Map(); // player id -> Set(handle of who blocked them)
  const invites = new Map(); // id -> invite
  const friends = new Map(); // player id -> Set(handle)
  return {
    // Live relays need synchronous checks on each packet. Use the same
    // maps as the HTTP routes so a changed block takes effect immediately.
    livePolicy(presence) {
      return {
        visible(viewer, subject) {
          const me = players.get(viewer.handle);
          const them = players.get(subject.handle);
          if (!me || !them || mutes.get(me.id)?.get(them.handle) === "block" ||
              mutes.get(them.id)?.get(me.handle) === "block") return false;
          const show = presence?.get(them.id)?.show;
          return show !== "nobody" && (show !== "friends" || friends.get(them.id)?.has(me.handle) === true);
        },
        canHear(viewer, subject) {
          const me = players.get(viewer.handle);
          return Boolean(me) && !mutes.get(me.id)?.has(subject.handle);
        },
      };
    },
    async create(room) {
      const id = randomId();
      let code = room.code;
      while (!code || [...rooms.values()].some((r) => r.code === code && !FINAL_PHASES.includes(r.phase))) {
        code = mintRoomCode();
      }
      const made = { ...room, id, code, seq: 0 };
      rooms.set(id, made);
      logs.set(id, []);
      return made;
    },
    async get(id) {
      return rooms.get(id) ?? null;
    },
    async save(room) {
      rooms.set(room.id, room);
    },
    async byCode(code) {
      for (const room of rooms.values()) {
        if (room.code === code && !FINAL_PHASES.includes(room.phase)) return room;
      }
      return null;
    },
    /** The named channel of `kind` that is not over, if any. */
    async byName(kind, name) {
      for (const room of rooms.values()) {
        if (room.kind === kind && room.name === name && !FINAL_PHASES.includes(room.phase)) return room;
      }
      return null;
    },
    /** The room of `kind` between exactly these two players that is not over. */
    async directBetween(kind, a, b) {
      for (const room of rooms.values()) {
        if (room.kind !== kind || FINAL_PHASES.includes(room.phase) || !room.direct) continue;
        const ids = room.members.map((m) => m.id);
        if (ids.length === 2 && ids.includes(a) && ids.includes(b)) return room;
      }
      return null;
    },
    /** Every room `playerId` has a seat in, newest first. */
    async listFor(playerId) {
      return [...rooms.values()]
        .filter((r) => r.members.some((m) => m.id === playerId))
        .sort((a, b) => b.updatedAt - a.updatedAt);
    },
    /** Open rooms of `kind` still waiting, with a free seat, oldest first. */
    async openRooms(kind) {
      return [...rooms.values()]
        .filter((r) => r.kind === kind && r.open && r.phase === "waiting")
        .sort((a, b) => a.createdAt - b.createdAt);
    },
    async append(id, event) {
      const room = rooms.get(id);
      const log = logs.get(id);
      if (!room || !log) throw new Error("no such room");
      const seq = room.seq + 1;
      room.seq = seq;
      log.push({ ...event, seq });
      return seq;
    },
    async eventsAfter(id, seq, limit = PAGE) {
      const log = logs.get(id) ?? [];
      const out = [];
      for (const e of log) {
        if (e.seq <= seq) continue;
        out.push(e);
        if (out.length >= limit) break;
      }
      return out;
    },
    /** The last `limit` events with a seq below `seq` (or the last ones at all), oldest first. */
    async eventsBefore(id, seq, limit = PAGE) {
      const log = logs.get(id) ?? [];
      const out = [];
      for (let i = log.length - 1; i >= 0 && out.length < limit; i -= 1) {
        if (seq !== null && log[i].seq >= seq) continue;
        out.push(log[i]);
      }
      return out.reverse();
    },
    async prune(id, beforeAt) {
      const log = logs.get(id);
      if (!log) return;
      let keep = 0;
      while (keep < log.length && log[keep].at < beforeAt) keep += 1;
      if (keep > 0) log.splice(0, keep);
    },
    async rememberPlayer(player) {
      players.set(player.handle, { id: player.id, name: player.name, guest: Boolean(player.guest), handle: player.handle });
    },
    async playerByHandle(handle) {
      return players.get(handle) ?? null;
    },
    async relations(playerId) {
      const mine = mutes.get(playerId) ?? new Map();
      return {
        muted: new Set([...mine].filter(([, mode]) => mode === "mute").map(([h]) => h)),
        blocked: new Set([...mine].filter(([, mode]) => mode === "block").map(([h]) => h)),
        blockedBy: new Set(blockedBy.get(playerId) ?? []),
      };
    },
    /** `mode` is "mute", "block" or "none" (forget). `them` is the other player, if known. */
    async setMute(player, handle, mode, them) {
      const mine = mutes.get(player.id) ?? new Map();
      mutes.set(player.id, mine);
      if (mode === "none") mine.delete(handle);
      else mine.set(handle, mode);
      if (them) {
        const set = blockedBy.get(them.id) ?? new Set();
        blockedBy.set(them.id, set);
        if (mode === "block") set.add(player.handle);
        else set.delete(player.handle);
      }
    },
    // The lobby (lobby.js): invites and friends.
    /** Writes an invite as a whole, new or changed. */
    async saveInvite(invite) {
      invites.set(invite.id, structuredClone(invite));
    },
    async getInvite(id) {
      const invite = invites.get(id);
      return invite ? structuredClone(invite) : null;
    },
    /** Every invite `playerId` sent or was sent, newest first. */
    async invitesFor(playerId) {
      return [...invites.values()]
        .filter((i) => i.from.id === playerId || i.to.id === playerId)
        .sort((a, b) => b.at - a.at)
        .map((i) => structuredClone(i));
    },
    async dropInvite(id) {
      invites.delete(id);
    },
    /** Adds (`on`) or removes the player with `handle` from `playerId`'s friends. */
    async setFriend(playerId, handle, on) {
      const set = friends.get(playerId) ?? new Set();
      friends.set(playerId, set);
      if (on) set.add(handle);
      else set.delete(handle);
    },
    /** The handles `playerId` has added as friends. */
    async friendsOf(playerId) {
      return [...(friends.get(playerId) ?? [])];
    },
  };
}

export function json(body, status = 200, headers = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...headers },
  });
}

export function error(status, code, message, extra) {
  return json({ error: code, ...(message ? { message } : {}), ...extra }, status);
}

/** A room as a client sees it: no player ids, seats and handles instead. */
export function publicRoom(room, player, now, presentMs, hidden = null) {
  const mine = room.members.find((m) => m.id === player.id);
  // In a channel, a blocked player (either way) is left out of the list.
  const listed = hidden ? room.members.filter((m) => m.id === player.id || !hidden.has(m.handle)) : room.members;
  return {
    id: room.id,
    kind: room.kind,
    code: room.code,
    name: room.name ?? null,
    direct: Boolean(room.direct),
    phase: room.phase,
    open: room.open,
    seats: room.seats,
    host: room.members.find((m) => m.host)?.seat ?? 0,
    members: listed.map((m) => ({
      seat: m.seat,
      name: m.name,
      handle: m.handle ?? null,
      guest: Boolean(m.guest),
      here: m.state === "taken" && now - m.lastSeen < presentMs,
      left: m.state === "left",
    })),
    you: mine?.seat ?? null,
    seed: room.seed ?? null,
    context: room.context ?? null,
    seq: room.seq,
    snapshot: room.snapshot ?? null,
    result: room.result ?? null,
    updated_at: room.updatedAt,
    turn_started_at: room.turnStartedAt ?? null,
  };
}

// Keep the match lifecycle independent of HTTP dispatch and lobby polling.
export function roomState({ rooms, handlers, rules, limiter, log, handleKey = "" }, now, limits) {
  function roomHandler(kind) {
    if (!Object.hasOwn(handlers, kind)) return null;
    const handler = handlers[kind];
    if (!handler.seats) return null;
    return handler;
  }

  /** A channel: seats, but no rules to play. */
  function isChannel(handler) {
    return Boolean(handler) && typeof handler.rules !== "string";
  }

  function seatsOf(handler) {
    const cap = isChannel(handler) ? MAX_CHANNEL_SEATS : MAX_SEATS;
    const min = Math.max(1, Number(handler.seats.min ?? 2));
    const max = Math.min(cap, Math.max(min, Number(handler.seats.max ?? min)));
    return { min, max };
  }

  function historyMsOf(handler) {
    return handler?.history === undefined ? limits.historyMs : Math.max(0, Number(handler.history)) * 1000;
  }

  /** A turn's inputs as the rules module takes them, from the whole log. */
  async function turnsOf(room) {
    const turns = [];
    let after = 0;
    for (;;) {
      const page = await rooms.eventsAfter(room.id, after, PAGE);
      for (const e of page) {
        if (e.type === "turn") turns.push({ seat: e.seat, inputs: e.inputs });
        if (e.type === "left") turns.push({ seat: e.seat, left: true });
      }
      if (page.length < PAGE) break;
      after = page.at(-1).seq;
    }
    return turns;
  }

  /** Replays the match so far; finishes the room when the rules have ended. */
  async function settle(room, handler, { finish = false } = {}) {
    const published = await rules.get(room.build);
    if (!published) throw refuse("unknown-build", "This match's rules are no longer on the server.");
    const turns = await turnsOf(room);
    const played = published.play({ rules: handler.rules, seed: room.seed, context: room.context, turns, finish });
    if (!played.ok) throw refuse(played.error);
    room.snapshot = { ticks: played.ticks, finished: played.finished, outcome: played.outcome };
    if (played.finished) {
      transition(room, "finished", now());
      const verified = {
        rules: handler.rules,
        seed: String(room.seed),
        build: room.build,
        ticks: played.ticks,
        outcome: played.outcome,
      };
      try {
        room.result =
          (await handler.accept({ kind: room.kind, room: publicRoom(room, { id: null }, now(), limits.presentMs), players: room.members, verified })) ??
          null;
      } catch (e) {
        log({ error: String(e?.stack ?? e), note: "a match finished but its handler failed" });
        room.result = null;
      }
    }
    return played;
  }

  /** Idle and turn limits, applied when a room is read. */
  async function sweep(room, handler) {
    const t = now();
    if (room.phase === "open") {
      // A channel forgets lines past its history, and a channel nobody
      // named closes once idle. A named channel stays, however quiet.
      const history = historyMsOf(handler);
      if (history > 0) await rooms.prune(room.id, t - history);
      // Members who stopped listening give up their seats. A direct room
      // keeps both: it stays on each player's list until one leaves.
      if (!room.direct && limits.channelAwayMs > 0) {
        const away = room.members.filter((m) => t - m.lastSeen > limits.channelAwayMs);
        for (const m of away) {
          await rooms.append(room.id, { type: "leave", seat: m.seat, name: m.name, handle: m.handle, at: t, reason: "away", phase: room.phase });
        }
        if (away.length > 0) {
          const wasHost = away.some((m) => m.host);
          room.members = room.members.filter((m) => !away.includes(m));
          if (wasHost && room.members.length > 0 && !room.members.some((m) => m.host)) room.members[0].host = true;
          if (room.members.length === 0 && !room.name) transition(room, "closed", t);
          await rooms.save(room);
          if (room.phase !== "open") return;
        }
      }
      // A named channel never closes, whatever the kind's idle limit.
      if (room.name) return;
      const idle = handler?.idle_limit !== undefined ? handler.idle_limit * 1000 : limits.idleMs;
      if (idle > 0 && t - room.updatedAt > idle) {
        transition(room, "closed", t);
        await rooms.save(room);
      }
      return;
    }
    const idle = handler?.idle_limit ? handler.idle_limit * 1000 : limits.idleMs;
    if (room.phase === "waiting" && t - room.updatedAt > idle) {
      transition(room, "closed", t);
      await rooms.save(room);
      return;
    }
    if (room.phase === "playing" && t - room.updatedAt > idle) {
      transition(room, "abandoned", t);
      await rooms.save(room);
      return;
    }
    if (room.phase === "playing" && handler?.turn_limit && handler.progress) {
      const next = room.snapshot?.outcome?.next_seat;
      if (Number.isInteger(next) && t - room.turnStartedAt > handler.turn_limit * 1000) {
        const member = room.members.find((m) => m.seat === next && m.state === "taken");
        if (member) {
          member.state = "left";
          await rooms.append(room.id, { type: "left", seat: next, player: member.id, at: t, reason: "turn-limit" });
          room.updatedAt = t;
          room.turnStartedAt = t;
          await settle(room, handler);
          await rooms.save(room);
        }
      }
    }
  }

  async function seat(room, player, { host = false } = {}) {
    const taken = new Set(room.members.filter((m) => m.state !== "open").map((m) => m.seat));
    let seatNo = 0;
    while (taken.has(seatNo)) seatNo += 1;
    room.members.push({
      id: player.id,
      name: player.name,
      handle: player.handle ?? (await handleOf(player.id, handleKey)),
      guest: Boolean(player.guest),
      seat: seatNo,
      state: "taken",
      host,
      lastSeen: now(),
      lastRead: 0,
      lastChat: 0,
    });
    return seatNo;
  }

  function taken(room) {
    return room.members.filter((m) => m.state === "taken").length;
  }

  async function begin(room, handler) {
    const published = await rules.forRules(handler.rules);
    if (!published) throw refuse("no-rules", "This server has no rules for that game yet.");
    const players = room.members.map((m) => ({ id: m.id, name: m.name, seat: m.seat, guest: m.guest }));
    const plan = await handler.start({ kind: room.kind, room: publicRoom(room, { id: null }, now(), limits.presentMs), players, context: room.context });
    if (!plan || plan.seed === undefined) throw new Error(`the handler for "${room.kind}" started no seed`);
    room.seed = String(plan.seed);
    room.context = plan.context ?? room.context ?? null;
    room.build = published.build;
    transition(room, "playing", now());
    await rooms.append(room.id, { type: "start", at: now(), seed: room.seed, context: room.context, build: room.build, phase: "playing" });
    if (handler.progress) await settle(room, handler);
  }

  /** Whether `a` and `b` have blocked each other, either way. */
  function blockedPair(relationsA, memberB) {
    return relationsA.blocked.has(memberB.handle) || relationsA.blockedBy.has(memberB.handle);
  }

  /** Every handle on either side of a block with the player whose `relations` these are. */
  function blockedEither(relations) {
    return new Set([...relations.blocked, ...relations.blockedBy]);
  }

  /** A new room of `kind` for `player`, hosted by them; a channel is open at once. */
  async function makeRoom(kind, handler, player, { open = false, context = null, name = null, direct = false, members = [] } = {}) {
    const seats = seatsOf(handler);
    const t = now();
    const room = await rooms.create({
      kind,
      phase: isChannel(handler) ? "open" : "waiting",
      open: Boolean(open),
      seats,
      members: [],
      context,
      name,
      direct,
      createdAt: t,
      updatedAt: t,
    });
    const seatNo = await seat(room, player, { host: true });
    // In a channel, members come and go, so everyone's coming is logged.
    if (room.phase === "open") {
      await rooms.append(room.id, { type: "join", seat: seatNo, name: player.name, handle: player.handle, at: t, phase: room.phase });
    }
    for (const other of members) {
      const seatNo = await seat(room, other);
      await rooms.append(room.id, { type: "join", seat: seatNo, name: other.name, handle: other.handle, at: t, phase: room.phase });
    }
    await rooms.save(room);
    return { room, seat: seatNo };
  }

  async function allowedToMake(player) {
    if (!(await limiter.allow(`rooms:${player.id}`, limits.roomsPerHour, 3_600_000))) return error(429, "rate-limited");
    const mine = (await rooms.listFor(player.id)).filter((r) => !FINAL_PHASES.includes(r.phase));
    if (mine.length >= limits.openRoomsPerPlayer) return error(422, "too-many-rooms", "You have too many open games.");
    return null;
  }
  return {
    roomHandler, isChannel, seatsOf, settle, sweep,
    seat, taken, begin, blockedPair, blockedEither,
    makeRoom, allowedToMake,
  };
}
