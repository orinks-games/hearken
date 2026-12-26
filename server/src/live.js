// One authoritative world per instance. Adapters authenticate before open(),
// and serialize incoming frames. No tokens or voice data go into a save.
import { cleanText, isHandle, MAX_NAME_CHARS, MAX_CHAT_CHARS, MUTE_MODES } from "./room-state.js";
import { Refusal, refuse } from "./refusal.js";
import { liveState, memoryLiveStore, bytes, actionId } from "./live-state.js";

const radio = /^radio-(?:[1-9]|[1-3][0-9]|40)$/;
const MAX_FRAME = 8192;
const limits = { voice: [65, 1000], chat: [6, 5000], act: [20, 1000],
  claim: [10, 1000], release: [10, 1000],
  tune: [12, 1000], moderate: [10, 5000], ping: [5, 1000] };

function allowed(peer, type, now) {
  const [max, ms] = limits[type];
  const slot = peer.rates[type];
  if (!slot || now >= slot.start + ms) {
    peer.rates[type] = { start: now, count: 1 };
    return true;
  }
  return ++slot.count <= max;
}

function validPacket({ seq, opus }) {
  if (!Number.isInteger(seq) || seq < 0 || seq > 0xffffffff ||
      typeof opus !== "string" || opus.length < 4 || opus.length > 1700) return false;
  try {
    return btoa(atob(opus)) === opus;
  } catch {
    return false;
  }
}

function playerInfo({ handle, name, team = null, expires = null, talk = true }) {
  if (!isHandle(handle) || typeof name !== "string" || !cleanText(name, MAX_NAME_CHARS) ||
      !(team === null || (typeof team === "string" && team.length <= 64)) ||
      !(expires === null || Number.isSafeInteger(expires))) throw new Error("Invalid live player");
  return Object.freeze({ handle, name: cleanText(name, MAX_NAME_CHARS), team, expires, talk: talk === true });
}

/**
 * game.start, act, view and optional advance, nearby are synchronous.
 * visible and canHear let a host also apply lobby and room restrictions.
 * A transport implements send(text), close(code), and optionally save(attachment).
 */
export function createLiveWorld({ game, store = memoryLiveStore(), now = Date.now,
  maxPlayers = 32, visible = () => true, canHear = () => true, screen = () => true,
  log = () => {} }) {
  if (!Number.isInteger(maxPlayers) || maxPlayers < 1 || maxPlayers > 128) throw new RangeError("Invalid capacity");
  const state = liveState(game, store, now);
  const peers = new Map();
  const online = new Map();

  // Empty means no audience. Never fall back to public or let a new
  // connection inherit the other party's microphone consent.
  function endDirect(peer) {
    peer.channel = "";
    try { remember(peer); } catch { return drop(peer, 4011); }
    send(peer, { type: "error", code: "direct-ended" });
  }

  function drop(peer, code) {
    if (!peers.delete(peer.socket)) return;
    online.delete(peer.player.handle);
    if (code) {
      try { peer.socket.close(code); } catch { /* already closed */ }
    }
    for (const other of peers.values()) {
      if (other.channel === "dm-" + peer.player.handle) endDirect(other);
    }
  }

  function send(peer, message) {
    try {
      const text = JSON.stringify(message);
      if (bytes(text) > 65536) throw new Error("Snapshot too large");
      peer.socket.send(text);
    } catch {
      drop(peer, 4011);
    }
  }

  function policy(peer, other) {
    return peer.entries.find(e => e.handle === other.player.handle)?.mode;
  }

  function sees(peer, other) {
    return peer !== other && policy(peer, other) !== "block" && policy(other, peer) !== "block" &&
      visible(peer.player, other.player) === true;
  }

  function view(peer, welcome = false) {
    const players = [];
    for (const other of peers.values()) {
      if (sees(peer, other)) players.push({ handle: other.player.handle, name: other.player.name });
    }
    if (peer.channel.startsWith("dm-") && !players.some(p => peer.channel === "dm-" + p.handle)) {
      endDirect(peer);
    }
    const data = game.view({ state: state.data, player: peer.player, players });
    if (data === undefined || typeof data?.then === "function") throw new Error("Invalid live view");
    send(peer, { ...(welcome ? { type: "welcome", handle: peer.player.handle, channel: peer.channel }
      : { type: "snapshot" }), players, revision: state.revision, state: data });
  }

  function refresh(except) {
    for (const peer of peers.values()) {
      if (peer === except) continue;
      try { view(peer); } catch { drop(peer, 4011); log("view-failed"); }
    }
  }

  function remember(peer) {
    const { player, channel, rates } = peer;
    // Only the Cloudflare hibernation adapter needs this attachment. Exclude
    // moderation lists and anything from chat, audio or authentication headers.
    peer.socket.save?.({ player, channel, rates, floor: peer.floor });
  }

  function expire() {
    let removed = false;
    for (const peer of peers.values()) {
      if (peer.player.expires !== null && peer.player.expires <= now()) {
        drop(peer, 4001);
        removed = true;
      }
    }
    return removed;
  }

  function add(socket, info, saved) {
    const player = playerInfo(info);
    const prior = online.get(player.handle);
    if (player.expires !== null && player.expires <= now()) return socket.close(4001);
    if (!prior && peers.size >= maxPlayers) return socket.close(4008);
    const entries = store.load("moderation:" + player.handle) ?? [];
    if (prior) drop(prior, 4009);
    const peer = { player, socket, entries, rates: saved?.rates ?? {}, channel: saved?.channel ?? "public",
      floor: saved?.floor ?? null };
    peers.set(socket, peer);
    online.set(player.handle, peer);
    if (saved) return;
    try {
      remember(peer);
      view(peer, true);
      send(peer, { type: "moderation", entries });
    } catch {
      drop(peer, 4011);
      log("open-failed");
    }
    refresh(peer);
  }

  function moderate(peer, { handle, mode }) {
    const other = online.get(handle);
    const old = peer.entries.find(e => e.handle === handle);
    if (!isHandle(handle) || !MUTE_MODES.includes(mode) ||
        (!old && (!other || !sees(peer, other)))) throw refuse("unknown-player");
    const entries = peer.entries.filter(e => e.handle !== handle);
    if (mode !== "none") entries.push({ handle, name: old?.name ?? other.player.name, mode });
    if (entries.length > 128) throw refuse("list-full");
    store.save("moderation:" + peer.player.handle, entries);
    peer.entries = entries;
    send(peer, { type: "moderated", handle, mode });
    send(peer, { type: "moderation", entries });
    if (mode !== "none" && peer.channel === "dm-" + handle) endDirect(peer);
    refresh();
  }

  function tune(peer, channel) {
    if (typeof channel !== "string") return false;
    if (channel === "public" || radio.test(channel)) return true;
    if (channel === "team") return Boolean(peer.player.team);
    if (channel === "nearby") return typeof game.nearby === "function";
    if (!channel.startsWith("dm-")) return false;
    const other = online.get(channel.slice(3));
    return Boolean(other && !policy(peer, other) && sees(peer, other) && sees(other, peer));
  }

  function receives(peer, other) {
    if (!sees(other, peer) || policy(other, peer) === "mute" ||
        canHear(other.player, peer.player) !== true) return false;
    if (peer.channel.startsWith("dm-")) {
      return peer.channel === "dm-" + other.player.handle && other.channel === "dm-" + peer.player.handle
        && sees(peer, other);
    }
    if (other.channel !== peer.channel) return false;
    if (peer.channel === "team") return peer.player.team && other.player.team === peer.player.team;
    if (peer.channel === "nearby") {
      return game.nearby({ state: state.data, from: peer.player, to: other.player }) === true;
    }
    return true;
  }

  // Numbered CB channels permit one speaker. No timer keeps an idle world
  // awake. A missing release expires after 1.5 seconds without audio.
  function validFloor(peer, at) {
    return peer.floor && peer.floor.until > at && peer.floor.end > at;
  }

  function claim(peer, key) {
    if (!Number.isInteger(key) || key < 0 || key > 0xffffffff ||
        !radio.test(peer.channel) || !peer.player.talk) throw refuse("floor-unavailable");
    const at = now();
    for (const speaker of peers.values()) {
      if (speaker.channel === peer.channel && validFloor(speaker, at)) {
        const status = speaker === peer && speaker.floor.key === key ? "granted" : "busy";
        send(peer, { type: "floor", key, status });
        return;
      }
    }
    peer.floor = { key, until: at + 1500, end: at + 60_000 };
    send(peer, { type: "floor", key, status: "granted" });
  }

  function relay(peer, frame) {
    if (!peer.player.talk) throw refuse("talk-disabled");
    if (!peer.channel) {
      if (frame.type === "chat") throw refuse("direct-ended");
      return;
    }
    const { handle, name } = peer.player;
    let out;
    if (frame.type === "chat") {
      const text = typeof frame.text === "string" ? cleanText(frame.text, MAX_CHAT_CHARS + 1) : "";
      if (!text || [...text].length > MAX_CHAT_CHARS) throw refuse("bad-chat");
      if (screen({ text, player: peer.player, channel: peer.channel }) !== true) throw refuse("screened");
      out = { type: "chat", handle, name, text };
    } else {
      if (!validPacket(frame)) throw refuse("bad-voice");
      if (radio.test(peer.channel)) {
        const at = now();
        if (!validFloor(peer, at)) {
          if (peer.floor) send(peer, { type: "floor", key: peer.floor.key, status: "expired" });
          peer.floor = null;
          return;
        }
        peer.floor.until = at + 1500;
      }
      out = { type: "voice", handle, seq: frame.seq, opus: frame.opus };
    }
    let delivered = false;
    for (const other of peers.values()) {
      if (!receives(peer, other)) continue;
      send(other, { ...out, channel: other.channel });
      delivered = true;
    }
    if (out.type === "chat") {
      if (!delivered && peer.channel.startsWith("dm-")) throw refuse("dm-unavailable");
      send(peer, { ...out, channel: peer.channel });
    }
  }

  function dispatch(peer, frame) {
    switch (frame.type) {
      case "act": {
        const result = state.act(peer.player, frame);
        send(peer, { type: "ack", id: frame.id, revision: result.revision });
        if (result.changed) refresh();
        else view(peer);
        break;
      }
      case "tune":
        peer.floor = null;
        if (!tune(peer, frame.channel)) throw refuse("tune-rejected");
        if (peer.channel !== frame.channel && peer.channel.startsWith("dm-")) {
          const partner = online.get(peer.channel.slice(3));
          if (partner?.channel === "dm-" + peer.player.handle) endDirect(partner);
        }
        peer.channel = frame.channel;
        send(peer, { type: "tuned", channel: peer.channel });
        break;
      case "claim": claim(peer, frame.key); break;
      case "release":
        if (peer.floor?.key === frame.key) peer.floor = null;
        break;
      case "moderate": moderate(peer, frame); break;
      case "ping": send(peer, { type: "pong" }); break;
      case "chat":
      case "voice": relay(peer, frame); break;
    }
  }

  function message(socket, raw) {
    if (expire()) refresh();
    const peer = peers.get(socket);
    if (!peer) return;
    let frame;
    try {
      if (typeof raw !== "string" || raw.length > MAX_FRAME || bytes(raw) > MAX_FRAME) throw new Error();
      frame = JSON.parse(raw);
      if (!frame || typeof frame.type !== "string" || !Object.hasOwn(limits, frame.type)) throw new Error();
    } catch {
      drop(peer, 4002);
      refresh();
      return;
    }
    try {
      if (!allowed(peer, frame.type, now())) {
        // Stop floods instead of queuing an error for every packet.
        drop(peer, 4008);
        refresh();
        return;
      }
      if ((frame.type === "act" || frame.type === "ping") && state.advance()) refresh();
      dispatch(peer, frame);
    } catch (err) {
      const code = err instanceof Refusal ? err.code : "unavailable";
      if (!(err instanceof Refusal)) log("operation-failed");
      if (frame.type === "tune" && code !== "tune-rejected") {
        drop(peer, 4011);
        refresh();
        return;
      }
      const id = frame.type === "act" && actionId(frame.id) ? frame.id : undefined;
      send(peer, { type: "error", code, id });
      if (code === "stale-revision") view(peer);
    }
    if (peers.has(socket)) remember(peer);
  }

  return {
    // Refuse an excess client during HTTP upgrade. Closing a socket before
    // its 101 response reaches the client can lose the close frame. The
    // check in add() is still authoritative for concurrent admissions.
    canJoin(handle) {
      if (expire()) refresh();
      return online.has(handle) || peers.size < maxPlayers;
    },
    open(socket, player) {
      const removed = expire();
      if (state.advance() || removed) refresh();
      add(socket, player);
    },
    resume(socket, saved) { add(socket, saved.player, saved); },
    message,
    close(socket, code) {
      const peer = peers.get(socket);
      if (peer) {
        drop(peer, code);
        refresh();
      }
    },
    refresh,
    get size() { return peers.size; },
  };
}
