// Private Harbor demonstration. Only validated players reach the Durable
// Object. No fallback guest, URL token or unauthenticated provisioning route.
import { DurableObject } from "cloudflare:workers";
import { createLiveWorld } from "../../src/live.js";
import { sha256Hex } from "../../src/rules.js";
import { isHandle } from "../../src/room-state.js";
import { harbor } from "../harbor.js";

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname !== "/live/harbor" || url.search || request.method !== "GET") {
      return new Response(null, { status: 404 });
    }
    const token = /^Bearer ([a-zA-Z0-9_-]{32,128})$/.exec(request.headers.get("Authorization") ?? "")?.[1];
    if (!token || !env.HEARKEN_PLAYERS) return new Response(null, { status: 401 });
    const digest = await sha256Hex(new TextEncoder().encode(token));
    const players = JSON.parse(env.HEARKEN_PLAYERS);
    const player = players[digest];
    if (!player || !isHandle(player.handle) || !Number.isSafeInteger(player.expires) || player.expires <= Date.now()) {
      return new Response(null, { status: 401 });
    }
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response(null, { status: 426 });
    }
    // Build new headers rather than forwarding the bearer or trusting
    // client-provided identity fields. One stable object owns this world.
    const headers = new Headers({ Upgrade: "websocket",
      "X-Hearken-Player": encodeURIComponent(JSON.stringify(player)) });
    return env.WORLDS.getByName("harbor").fetch(new Request(request.url, { headers }));
  },
};

function durableStore(sql) {
  sql.exec("CREATE TABLE IF NOT EXISTS live_state (name TEXT PRIMARY KEY, value TEXT NOT NULL)");
  return {
    load(key) {
      const row = sql.exec("SELECT value FROM live_state WHERE name = ?", key).toArray()[0];
      return row ? JSON.parse(row.value) : null;
    },
    save(key, value) {
      sql.exec("INSERT INTO live_state VALUES (?, ?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        key, JSON.stringify(value));
    },
  };
}

function transport(ws) {
  return {
    send: text => ws.send(text),
    close: code => ws.close(code),
    save: data => ws.serializeAttachment(data),
  };
}

export class HarborWorld extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.clients = new Map();
    this.world = createLiveWorld({ game: harbor, store: durableStore(ctx.storage.sql) });
    for (const ws of ctx.getWebSockets()) {
      const data = ws.deserializeAttachment();
      if (!data || ws.readyState !== WebSocket.OPEN) continue;
      const client = transport(ws);
      this.clients.set(ws, client);
      this.world.resume(client, data);
    }
  }

  fetch(request) {
    const player = JSON.parse(decodeURIComponent(request.headers.get("X-Hearken-Player")));
    if (!this.world.canJoin(player.handle)) return new Response(null, { status: 429 });
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server);
    const port = transport(server);
    this.clients.set(server, port);
    this.world.open(port, player);
    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(ws, message) {
    this.world.message(this.clients.get(ws), message);
  }

  webSocketClose(ws, code) {
    this.world.close(this.clients.get(ws));
    this.clients.delete(ws);
    if (code !== 1006 && ws.readyState !== WebSocket.CLOSED) ws.close(1000);
  }

  webSocketError(ws) {
    this.world.close(this.clients.get(ws), 4011);
    this.clients.delete(ws);
  }
}
