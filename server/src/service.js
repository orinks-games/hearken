// The service a Hearken game talks to, as one web-standard
// `fetch(Request) -> Response` function. Mount it under the game's base URL
// on any host that speaks Request and Response: a Vercel or Next.js route,
// Netlify, a Cloudflare Worker, Deno, Bun, or Node through `./node.js`.
//
// Routes, relative to the base URL:
//   POST start?kind=<kind>    what to play: the handler's seed and context
//   POST runs?kind=<kind>     a run file; replies with the handler's result
//   POST activate/start       begins connecting an account
//   POST activate/poll        { device_code }: whether the player approved it
//   GET  <kind>/<path...>     a handler's own read route, when it has one
//   rooms, rooms/...          matches and chat between players (see rooms.js),
//                             when the service is given a `rooms` store
//   saves/<name>[/head]       a copy of the player's save kept with their
//                             account (see saves.js), when given `saves`
//
// docs/online.md in the Hearken repository is the protocol in full.

import { BUILD_OFFSET, buildOf, MAX_RUN_BYTES, RulesError, sha256Hex } from "./rules.js";
import { Refusal, refuse } from "./refusal.js";
import { roomRoutes } from "./rooms.js";
import { zoneRoutes } from "./zones.js";
import { memoryPresence } from "./lobby.js";
import { saveRoutes } from "./saves.js";

export const KIND_PATTERN = /^[a-z0-9][a-z0-9-]{0,31}$/;

// Thrown by a handler to refuse a run: becomes 422 { error: code, message }.
export { Refusal, refuse };

function json(body, status = 200, headers = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...headers },
  });
}

function error(status, code, message, headers) {
  return json(message ? { error: code, message } : { error: code }, status, headers);
}

function bearer(request) {
  const header = request.headers.get("authorization") ?? "";
  const match = /^Bearer ([A-Za-z0-9._~+/=-]{16,512})$/.exec(header);
  return match ? match[1] : null;
}

/** Reads at most `limit` bytes of the body; null when it is longer. */
async function readBody(request, limit) {
  const length = Number(request.headers.get("content-length") ?? "0");
  if (length > limit) return null;
  if (!request.body) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > limit) {
      await reader.cancel().catch(() => {});
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

async function readJson(request, limit = 4096) {
  const body = await readBody(request, limit);
  if (body === null) return undefined;
  if (body.length === 0) return {};
  try {
    return JSON.parse(new TextDecoder().decode(body));
  } catch {
    return undefined;
  }
}

// A seed is a u64 written in decimal. A JavaScript number past 2^53 has
// already lost digits, so such a seed must come as a string or a BigInt.
function isSeed(seed) {
  if (typeof seed === "number" && !Number.isSafeInteger(seed)) return false;
  const text = String(seed);
  return /^(0|[1-9][0-9]{0,19})$/.test(text) && BigInt(text) < 2n ** 64n;
}

/**
 * Makes the service for one game.
 *
 * @param {object} options
 * @param {{ get(build: string): Promise<import("./rules.js").Rules | null> }} options.rules
 *   The published rules modules, by build ID (see `publishedRules`).
 * @param {object} options.accounts  Players and their tokens (see `memoryAccounts`).
 * @param {object} options.runs      Where run IDs are claimed (see `memoryRuns`).
 * @param {object} options.limiter   Rate limits (see `memoryLimiter`).
 * @param {Record<string, object>} options.handlers  The game's handler for each kind.
 * @param {string} [options.basePath]  The path the service is mounted at.
 * @param {(rules, run, expected) => Promise<object>} [options.replay]
 *   Runs a verification; the default runs it inline. Node can pass
 *   `workerReplay()` from `./node.js` for a hard time limit.
 * @param {(request: Request) => string} [options.clientKey]
 *   Who is asking, for the activation rate limit; the last
 *   X-Forwarded-For address (the one the nearest proxy saw) by default.
 * @param {(event: object) => void} [options.log]
 *   Where unexpected errors go; `console.warn` by default.
 * @param {({ guest, player }) => Promise<void>} [options.onLink]
 *   Called once when a guest connects an account: `guest` is the guest's
 *   id, `player` the account. Move the guest's scores here.
 * @param {object} [options.rooms]  Where rooms and their events live (see
 *   `memoryRooms`). Without it the rooms routes answer 404.
 * @param {object} [options.world] A shared map built with `createWorld`.
 *   Leave it out to keep the existing routes and storage unchanged.
 * @param {object} [options.saves]  Synced files: `{ store, files, guests?,
 *   onSave? }` (see `saveRoutes` in saves.js). Without it the saves routes
 *   answer 404.
 * @param {({ text, tag, quick, player, room }) => Promise<boolean | string | { code, message } | undefined>} [options.screen]
 *   Looks at each chat line before it is stored: `false` or a string (a
 *   line for the player) refuses it as `screened`; `{ code, message }`
 *   refuses it with the game's own code (`muted`, say). A ready line comes
 *   with `quick` set to its id, so a word list can pass it while a chat
 *   ban still holds.
 * @param {({ reporter, about, room, lines, context, marked, note }) => Promise<void>} [options.report]
 *   Takes a player's report of another: who, where (null for a name met
 *   outside a room), the reported player's last lines there, the lines
 *   from anyone around the marked one, and that line. Without it reports
 *   are only logged.
 * @param {(player) => Promise<{ chat?: string, until?: number, message?: string } | null>} [options.standing]
 *   The player's chat standing, carried on each pulse as `standing`: for
 *   a host that keeps warnings and chat bans. A `message` is for the
 *   player to hear once; the host clears it when it has been carried.
 * @param {string} [options.handleKey]  A secret mixed into every player's
 *   handle, so a handle cannot be worked out from an account id seen
 *   elsewhere. Set it once and keep it: changing it changes every handle,
 *   and mutes and blocks are kept by handle.
 * @param {object} [options.limits]
 */
export function createService(options) {
  const {
    rules,
    accounts,
    runs,
    limiter,
    handlers,
    basePath = "",
    replay = async (published, run, expected) => published.verify(run, expected),
    // The last X-Forwarded-For address is the one the nearest proxy saw;
    // earlier ones are whatever the client sent. Hosts that name the client
    // another way (Cloudflare's CF-Connecting-IP) should pass their own.
    clientKey = (request) =>
      (request.headers.get("x-forwarded-for") ?? "").split(",").pop().trim() || "unknown",
    log = (event) => console.warn("hearken-online", event),
    // Called once when a guest connects an account: move the guest's scores.
    onLink = async () => {},
    rooms: roomStore = null,
    saves = null,
    screen,
    report,
    standing,
    handleKey = "",
    now = () => Date.now(),
  } = options;
  const limits = {
    runsPerMinute: 20,
    activationsPerMinute: 10,
    // A game polls every 5 seconds; this leaves room for several players
    // connecting behind one address.
    pollsPerMinute: 120,
    // New guests from one address in a day, and new names one guest can ask for.
    guestsPerDay: 5,
    renamesPerHour: 20,
    ...options.limits,
  };
  for (const kind of Object.keys(handlers)) {
    if (options.world && kind === "zones") throw new Error('The world uses the "zones" route');
    if (!KIND_PATTERN.test(kind)) throw new Error(`"${kind}" cannot name a kind of run`);
    const handler = handlers[kind];
    if (handler.seats) {
      if (kind === "rooms") throw new Error(`"rooms" cannot name a kind: it is the rooms route`);
      // A channel: seats and chat, nothing to play.
      if (handler.rules === undefined) continue;
      // A kind played in rooms: the server starts it and takes the outcome.
      if (typeof handler.rules !== "string" || typeof handler.start !== "function" || typeof handler.accept !== "function") {
        throw new Error(`the room handler for "${kind}" needs rules, start() and accept()`);
      }
      continue;
    }
    if (kind === "saves") throw new Error(`"saves" cannot name a kind: it is the saves route`);
    if (typeof handler.expect !== "function" || typeof handler.accept !== "function") {
      throw new Error(`the handler for "${kind}" needs expect() and accept()`);
    }
  }
  const base = basePath.replace(/\/+$/, "");
  const presence = options.presence ?? (roomStore ? memoryPresence() : null);
  const zones = options.world
    ? zoneRoutes({ world: options.world, rooms: roomStore, accounts, limiter,
        presence, handleKey, bearer, readJson, now, json, error, limits: options.limits })
    : null;
  const rooms = roomStore
    ? roomRoutes({ rooms: roomStore, accounts, limiter, rules, handlers, log, bearer, readJson, now, screen, report, standing, handleKey, limits: options.limits, presence, lobbyLimits: options.lobbyLimits })
    : null;
  const savesRoute = saves
    ? saveRoutes({ saves, accounts, limiter, bearer, readBody, json, error, log, now, limits: options.limits })
    : null;

  async function submit(request, url) {
    const kind = url.searchParams.get("kind") ?? "";
    if (!KIND_PATTERN.test(kind) || !Object.hasOwn(handlers, kind)) {
      return error(404, "unknown-kind");
    }
    const handler = handlers[kind];
    const token = bearer(request);
    if (!token) return error(401, "signed-out");
    const player = await accounts.player(token);
    if (!player) return error(401, "signed-out");
    if (!(await limiter.allow(`runs:${player.id}`, limits.runsPerMinute, 60_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "60" });
    }
    const body = await readBody(request, MAX_RUN_BYTES);
    if (body === null) return error(413, "too-large");
    const build = buildOf(body);
    if (!build) return error(422, "not-a-run");
    const published = await rules.get(build);
    if (!published) return error(422, "unknown-build");

    const runId = await sha256Hex(body);
    // Copies are told apart by what was played, not by which published
    // module the file names: the same run stamped with another build of the
    // same rules is the same run.
    const played = body.slice();
    played.fill(0, BUILD_OFFSET, BUILD_OFFSET + 32);
    const playId = await sha256Hex(played);
    const info = published.inspect(body);
    if (!info.ok) return error(422, info.error);

    // The run is claimed before any work, so a repeat is answered from what
    // was stored and two copies sent at once cannot both be accepted. A run
    // is claimed once per kind: another player sending the same run file
    // (a copied ghost, say) is refused, unless the handler allows copies.
    const key = handler.copies === "allow" ? `${kind}:${player.id}:${playId}` : `${kind}:${playId}`;
    const claim = await runs.claim(key, { player: player.id, kind });
    if (!claim.claimed) {
      const prior = claim.existing ?? {};
      if (prior.player !== player.id) return error(409, "already-submitted");
      if (prior.reply === undefined) return error(409, "in-progress");
      return json({ ok: true, run_id: runId, repeat: true, result: prior.reply });
    }

    try {
      const expected = await handler.expect({ kind, player, run: info });
      if (!expected || typeof expected.rules !== "string") {
        throw new Error(`the handler for "${kind}" expected nothing`);
      }
      const verified = await replay(published, body, expected);
      if (!verified.ok) {
        await runs.release(key, claim);
        return error(422, verified.error);
      }
      const reply = await handler.accept({ kind, player, verified, run: info, expected });
      try {
        await runs.complete(key, claim, reply ?? null);
      } catch (e) {
        // The handler has counted the run, so the claim is kept rather than
        // released: releasing it would let the same run count again.
        log({ error: String(e?.stack ?? e), note: "the run counted but its reply was not stored" });
      }
      return json({ ok: true, run_id: runId, result: reply ?? null });
    } catch (e) {
      await runs.release(key, claim);
      if (e instanceof Refusal || e instanceof RulesError) return error(422, e.code, e.message);
      throw e;
    }
  }

  // What a player should play for a kind, when its handler hands out seeds:
  // a seed made from a secret and revealed only when its day begins, or one
  // of the player's own, so a run another player made cannot be passed off.
  async function begin(request, url) {
    const kind = url.searchParams.get("kind") ?? "";
    if (!KIND_PATTERN.test(kind) || !Object.hasOwn(handlers, kind) || typeof handlers[kind].start !== "function") {
      return error(404, "unknown-kind");
    }
    const token = bearer(request);
    const player = token ? await accounts.player(token) : null;
    if (!player) return error(401, "signed-out");
    if (!(await limiter.allow(`start:${player.id}`, limits.runsPerMinute, 60_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "60" });
    }
    try {
      const plan = await handlers[kind].start({ kind, player });
      if (!plan || !isSeed(plan.seed)) {
        throw new Error(`the handler for "${kind}" started no seed`);
      }
      return json({ ok: true, ...plan, seed: String(plan.seed), context: plan.context ?? null });
    } catch (e) {
      if (e instanceof Refusal) return error(422, e.code, e.message);
      throw e;
    }
  }

  async function start(request) {
    if (!(await limiter.allow(`activate:${clientKey(request)}`, limits.activationsPerMinute, 60_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "60" });
    }
    const body = await readJson(request);
    // A guest connecting an account says so with its own token, so its
    // scores can follow it.
    const token = bearer(request);
    const guest = token ? await accounts.player(token) : null;
    const started = await accounts.startActivation({
      clientKey: clientKey(request),
      machine: typeof body?.machine === "string" ? body.machine.slice(0, 64) : undefined,
      guest: guest?.guest ? guest : undefined,
    });
    return json(started);
  }

  // A player with no account: the server names it, from word lists, so no
  // name a player typed ever reaches a board.
  async function guest(request) {
    if (typeof accounts.createGuest !== "function") return error(404, "not-found");
    if (!(await limiter.allow(`guest:${clientKey(request)}`, limits.guestsPerDay, 86_400_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "3600" });
    }
    const made = await accounts.createGuest({ clientKey: clientKey(request) });
    return json({ status: "ready", token: made.token, name: made.name, guest: true });
  }

  async function rename(request) {
    if (typeof accounts.renameGuest !== "function") return error(404, "not-found");
    const token = bearer(request);
    const player = token ? await accounts.player(token) : null;
    if (!player) return error(401, "signed-out");
    if (!player.guest) return error(422, "not-a-guest");
    if (!(await limiter.allow(`rename:${player.id}`, limits.renamesPerHour, 3_600_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "600" });
    }
    const name = await accounts.renameGuest(player);
    if (!name) return error(422, "not-a-guest");
    return json({ ok: true, name });
  }

  async function poll(request) {
    const body = await readJson(request);
    const code = body?.device_code;
    if (typeof code !== "string" || !/^[0-9a-f]{64}$/.test(code)) {
      return error(400, "bad-request");
    }
    // Counted by address, not by device code: a caller picks the code, and
    // a count per code is a stored row per made-up code.
    if (!(await limiter.allow(`poll:${clientKey(request)}`, limits.pollsPerMinute, 60_000))) {
      return error(429, "rate-limited", undefined, { "retry-after": "10" });
    }
    const result = await accounts.pollActivation(code);
    if (result.status === "expired") return json({ status: "expired" }, 410);
    if (result.status === "ready") {
      if (result.linked) {
        try {
          await onLink({ guest: result.linked, player: await accounts.player(result.token) });
        } catch (e) {
          log({ error: String(e?.stack ?? e), note: "a guest's scores were not moved to its account" });
        }
      }
      return json({ status: "ready", token: result.token, name: result.name ?? null });
    }
    return json({ status: "pending" });
  }

  async function read(request, kind, rest) {
    const handler = Object.hasOwn(handlers, kind) ? handlers[kind] : null;
    if (!handler || typeof handler.read !== "function") return error(404, "not-found");
    const token = bearer(request);
    const player = token ? await accounts.player(token) : null;
    const answer = await handler.read({ request, kind, path: rest, player });
    if (answer instanceof Response) return answer;
    if (answer === undefined) return error(404, "not-found");
    return json(answer);
  }

  async function route(request) {
    const url = new URL(request.url);
    let path = url.pathname;
    if (base) {
      if (path !== base && !path.startsWith(`${base}/`)) return error(404, "not-found");
      path = path.slice(base.length);
    }
    const parts = path.split("/").filter(Boolean);
    const method = request.method.toUpperCase();
    if (rooms && parts[0] === "rooms") return rooms(request, method, parts, url);
    if (zones && parts[0] === "zones") return zones(request, method, parts);
    if (parts[0] === "saves") return savesRoute ? savesRoute(request, method, parts) : error(404, "not-found");
    if (method === "POST" && parts.length === 1 && parts[0] === "runs") return submit(request, url);
    if (method === "POST" && parts.length === 1 && parts[0] === "start") return begin(request, url);
    if (method === "POST" && parts.length === 2 && parts[0] === "activate") {
      if (parts[1] === "start") return start(request);
      if (parts[1] === "poll") return poll(request);
      if (parts[1] === "guest") return guest(request);
      if (parts[1] === "rename") return rename(request);
    }
    if (method === "GET" && parts.length >= 1 && KIND_PATTERN.test(parts[0])) {
      return read(request, parts[0], parts.slice(1));
    }
    return error(404, "not-found");
  }

  return {
    async fetch(request) {
      try {
        return await route(request);
      } catch (e) {
        log({ error: String(e?.stack ?? e) });
        return error(503, "unavailable");
      }
    },
  };
}
