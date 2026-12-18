// Loopback only. The launcher issues fresh credentials to two known players.
// No HTTP route creates accounts, returns tokens or exposes saved profiles.
import { randomBytes } from "node:crypto";
import { createLiveWorld, createService, memoryLimiter, memoryLiveStore, memoryPresence,
  memoryRooms, memoryRuns, publishedRules, sha256Hex } from "../src/index.js";
import { accountLogin, attachLive } from "../src/live-node.js";
import { serve } from "../src/node.js";
import { harbor } from "./harbor.js";
import { createHandlers } from "./handlers.js";

export async function localHarbor({ bytes, port = 0, openStore = memoryLiveStore }) {
  const build = await sha256Hex(bytes);
  const rules = publishedRules([{ bytes }]);
  await rules.builds();
  const rooms = memoryRooms(), presence = memoryPresence();
  const signedIn = new Map();
  const accounts = { player: async token => signedIn.get(token) ?? null };
  const service = createService({
    accounts, rooms, presence, rules, handlers: createHandlers(),
    limiter: memoryLimiter(), runs: memoryRuns(),
  });

  // Bind before opening a database. A second launch cannot replace an active session.
  const server = await serve(request => {
    const path = new URL(request.url).pathname;
    if (path !== "/rooms" && !path.startsWith("/rooms/")) return new Response(null, { status: 404 });
    return service.fetch(request);
  }, { host: "127.0.0.1", port });
  try {
    const world = createLiveWorld({ game: harbor, store: openStore(), ...rooms.livePolicy(presence) });
    const detach = attachLive(server, { path: "/live/harbor", world,
      authenticate: accountLogin({ accounts, rooms, team: () => "crew" }) });
    return {
      origin: "http://127.0.0.1:" + server.address().port,
      build,
      signIn(name) {
        const token = randomBytes(32).toString("hex");
        signedIn.set(token, { id: "pair-" + name.toLowerCase(), name });
        return token;
      },
      signOut(token) { signedIn.delete(token); },
      close() { signedIn.clear(); detach(); server.close(); },
    };
  } catch (err) {
    server.close();
    throw err;
  }
}
