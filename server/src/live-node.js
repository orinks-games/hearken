// Optional Node adapter. A browser WebSocket cannot set this bearer header.
// Do not move the token to a URL, where proxies and access logs would see it.
import { WebSocketServer } from "ws";
import { handleOf } from "./room-state.js";

export function accountLogin({ accounts, rooms, handleKey = "", allowGuest = false, team = () => null }) {
  return async token => {
    const player = await accounts.player(token);
    if (!player || (player.guest && !allowGuest)) return null;
    const handle = await handleOf(player.id, handleKey);
    if (rooms) await rooms.rememberPlayer({ ...player, handle });
    return { handle, name: player.name, team: await team(player), talk: !player.guest };
  };
}

export function attachLive(server, { path, world, authenticate, maxPending = 32 }) {
  if (!path?.startsWith("/") || !world || !authenticate) throw new Error("Missing live configuration");
  const sockets = new WebSocketServer({ noServer: true, maxPayload: 8192, perMessageDeflate: false });
  let pending = 0;
  const reject = (socket, status) => socket.end(`HTTP/1.1 ${status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);

  async function upgrade(req, socket, head) {
    socket.on("error", () => socket.destroy());
    if (req.url !== path || req.method !== "GET") return reject(socket, "404 Not Found");
    const token = /^Bearer ([^\s]{1,2048})$/i.exec(req.headers.authorization ?? "")?.[1];
    if (!token) return reject(socket, "401 Unauthorized");
    if (pending >= maxPending) return reject(socket, "503 Unavailable");
    pending++;
    const timer = setTimeout(() => socket.destroy(), 5000);
    try {
      const player = await authenticate(token);
      if (!player) return reject(socket, "401 Unauthorized");
      if (socket.destroyed) return;
      if (!world.canJoin(player.handle)) return reject(socket, "429 Too Many Requests");
      sockets.handleUpgrade(req, socket, head, ws => {
        const transport = {
          send(text) {
            if (ws.bufferedAmount > 256 * 1024) throw new Error("Slow receiver");
            ws.send(text);
          },
          close: code => ws.close(code),
        };
        // Do not process queued frames from a replaced session. Re-check
        // authorization on a short lease even while the client is idle.
        let busy = false;
        let last = Date.now();
        const check = setInterval(async () => {
          if (busy || Date.now() - last > 60_000) return ws.terminate();
          busy = true;
          try {
            const fresh = await authenticate(token);
            if (!fresh || fresh.handle !== player.handle || fresh.team !== player.team ||
                fresh.talk !== player.talk) world.close(transport, 4001);
          } catch {
            world.close(transport, 4011);
          } finally {
            busy = false;
          }
        }, 30_000);
        ws.on("close", () => {
          clearInterval(check);
          world.close(transport);
        });
        ws.on("error", () => ws.terminate());
        ws.on("message", (data, binary) => {
          last = Date.now();
          try { world.message(transport, binary ? null : data.toString()); }
          catch { world.close(transport, 4011); }
        });
        try { world.open(transport, player); }
        catch { ws.close(4011); }
      });
    } catch {
      if (!socket.destroyed) reject(socket, "503 Unavailable");
    } finally {
      clearTimeout(timer);
      pending--;
    }
  }
  server.on("upgrade", upgrade);
  return () => {
    server.off("upgrade", upgrade);
    for (const ws of sockets.clients) ws.terminate();
    sockets.close();
  };
}
