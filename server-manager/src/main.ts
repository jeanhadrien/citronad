import express from 'express';
import cors from 'cors';
import { randomUUID, randomBytes } from 'crypto';
import { Logger } from './logger';
import { registerRoom, removeRoom, getRoom, getAllRooms, evictStale, findByEndpoint, isAuthorized, isFull, MAX_ROOMS } from './roomStore';
import { rateLimit } from './rateLimit';
import type { RegisterPayload, RegisterResponse, RoomEntry } from './room';
import { authenticate, createAccount, sanitizeName } from './accounts';
import { checkRankedKey, forgetRankedRoom, getRankedRoom, markRanked, pruneRankedRooms, recordRoster } from './ranked';
import { checkIdentityToken } from './identity';
import { issueTicket, publicKeys } from './tickets';
import { applyResults, parseResults } from './results';
import {
  MATCH_ID_RE,
  MAX_OFFICIAL_REPLAY_BYTES,
  buildReplayDoc,
  checkCommunityUploadQuota,
  hasCtrpMagic,
  parseUploadRequest,
  replayTtlMs,
  replayStorage,
} from './replays';
import { store } from './store';
import { candidatesFor, forgetReservations, pickRoom, pruneReservations, reserve } from './placement';
import { humanRatingId } from './rating/pool';
import { RATING_CONFIG } from './rating/config';

const HEARTBEAT_INTERVAL = 30_000; // servers should heartbeat every 30s
const EVICT_GRACE = 10_000; // extra grace period => 40s idle eviction
const EVICT_SCAN_MS = 10_000;

const MAX_HOST_LEN = 253;
const MAX_NAME_LEN = 64;
const MAX_PLAYERS_LIMIT = 10_000;
const MAX_BOTS_LIMIT = 1_000;

// Register attempts per IP per minute. A healthy server registers once; the Rust
// announcer retries every 5s at worst (12/min), so 20 leaves headroom.
const REGISTER_LIMIT = Number(process.env.REGISTER_LIMIT_PER_MIN) || 20;

const logger = new Logger('ServerManager');
const startedAt = Date.now();

const app = express();
// Behind Cloud Run / a load balancer req.ip is the proxy unless told how many hops
// to trust (the Dockerfile sets 1). Default 0: never trust X-Forwarded-For.
app.set('trust proxy', Number(process.env.TRUST_PROXY) || 0);
// Account routes are called by the web client with a bearer credential, so they
// get an origin allow-list (WEB_ORIGINS, comma-separated; empty = no browser
// origin). Registered before the global CORS so their preflight is answered here.
const webOrigins = (process.env.WEB_ORIGINS ?? '').split(',').map((o) => o.trim()).filter(Boolean);
const accountCors = cors({
  origin: webOrigins,
  methods: ['GET', 'POST'],
  allowedHeaders: ['Authorization', 'Content-Type'],
});
app.use(['/api/accounts', '/api/tickets', '/api/me', '/api/play', '/api/replays'], accountCors);
// Everything else is read-only for browsers: they may list rooms but not mutate
// them (non-GET preflights fail). Game servers are not browsers and need no CORS.
app.use(cors({ methods: ['GET'] }));
// Result batches are larger than any other body; they get their own limit.
// Local-storage replay blobs use their own raw body parser on their route.
const smallJson = express.json({ limit: '16kb' });
const resultsJson = express.json({ limit: '256kb' });
app.use((req, res, next) => {
  if (req.path.startsWith('/api/replays/blob/')) return next();
  return (req.path.endsWith('/results') ? resultsJson : smallJson)(req, res, next);
});

app.get('/health', (_req, res) => {
  res.json({ ok: true, uptime: Math.floor((Date.now() - startedAt) / 1000) });
});

// SHA-256 as 64 hex digits, no separators (what browsers' serverCertificateHashes take).
const CERT_HASH = /^[0-9a-fA-F]{64}$/;

const isInt = (v: unknown, min: number, max: number): v is number =>
  typeof v === 'number' && Number.isInteger(v) && v >= min && v <= max;

// Returns a clean payload or an error message. Unknown fields are dropped.
function parseRegister(raw: unknown): RegisterPayload | string {
  const b = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  if (b.host == null || b.port == null || b.displayName == null || b.maxPlayers == null) {
    return 'Missing fields: host, port, displayName, maxPlayers';
  }
  if (typeof b.host !== 'string' || !b.host.trim() || b.host.length > MAX_HOST_LEN) return 'Invalid host';
  if (!isInt(b.port, 1, 65535)) return 'Invalid port';
  if (typeof b.displayName !== 'string' || !b.displayName.trim()) return 'Invalid displayName';
  if (!isInt(b.maxPlayers, 1, MAX_PLAYERS_LIMIT)) return 'Invalid maxPlayers';
  if (b.secure != null && typeof b.secure !== 'boolean') return 'Invalid secure';
  if (b.webPort != null && !isInt(b.webPort, 1, 65535)) return 'Invalid webPort';
  if (b.certHash != null && (typeof b.certHash !== 'string' || !CERT_HASH.test(b.certHash))) return 'Invalid certHash';
  if (b.rankedKey != null && (typeof b.rankedKey !== 'string' || b.rankedKey.length > 200)) return 'Invalid rankedKey';
  // An ID token is a JWT of about 1.5 KB; the express body limit (16 kb) bounds the rest.
  if (b.identityToken != null && (typeof b.identityToken !== 'string' || b.identityToken.length > 8192)) {
    return 'Invalid identityToken';
  }
  if (b.rankedKey != null && b.identityToken != null) return 'Send either rankedKey or identityToken, not both';
  return {
    host: b.host,
    port: b.port,
    displayName: b.displayName.slice(0, MAX_NAME_LEN), // overlong names are truncated, not rejected
    maxPlayers: b.maxPlayers,
    ...(b.secure != null && { secure: b.secure }),
    ...(b.webPort != null && { webPort: b.webPort }),
    ...(typeof b.certHash === 'string' && { certHash: b.certHash.toLowerCase() }),
    ...(typeof b.rankedKey === 'string' && { rankedKey: b.rankedKey }),
    ...(typeof b.identityToken === 'string' && { identityToken: b.identityToken }),
  };
}

// `Authorization: Bearer <token>` => token, else undefined.
function bearerToken(header: string | undefined): string | undefined {
  return header?.match(/^Bearer\s+(\S+)\s*$/i)?.[1];
}

// Register a new game room. Re-registering a live host:port only works with that
// room's token (restart/re-register); otherwise 409, so nobody can evict a room.
app.post('/api/rooms', rateLimit(REGISTER_LIMIT, 60_000), async (req, res) => {
  const body = parseRegister(req.body);
  if (typeof body === 'string') {
    logger.warn('Register rejected:', body);
    res.status(400).json({ error: body });
    return;
  }
  const existing = findByEndpoint(body.host, body.port);
  if (existing && !isAuthorized(existing, bearerToken(req.header('authorization')))) {
    logger.warn(`Register conflict — ${body.host}:${body.port} is already registered (ip=${req.ip})`);
    res.status(409).json({ error: 'Endpoint already registered' });
    return;
  }
  if (isFull() && !existing) {
    logger.warn(`Room cap (${MAX_ROOMS}) reached`);
    res.status(503).json({ error: 'Room limit reached' });
    return;
  }

  // A credential is checked before anything is created, so a bad one leaves no room behind.
  // One that is presented and fails is refused (403), never silently listed as a plain room:
  // the server would then demand tickets nobody can get. If the check itself could not run
  // (e.g. Google's keys unreachable), 503 makes the server retry.
  const key = body.identityToken
    ? await checkIdentityToken(body.identityToken)
    : body.rankedKey
      ? await checkRankedKey(body.rankedKey)
      : undefined;
  if (key && !key.ok) {
    logger.warn(`Register rejected: ${key.reason} (ip=${req.ip})`);
    res.status(key.transient ? 503 : 403).json({ error: key.reason });
    return;
  }

  const id = randomUUID();
  const token = randomBytes(32).toString('hex');
  const entry = registerRoom(body, id, token);
  // The tier is always explicit, so a room's absence from /api/play is visible in /api/rooms.
  entry.ranked = !!key;
  entry.official = !!key?.official;
  if (key) markRanked(id, key.keyId, key.official);
  const response: RegisterResponse = { ...entry, token };
  if (key?.ok) {
    response.keyId = key.keyId;
    response.publicKeys = publicKeys();
  }
  logger.info(`Room registered — id=${id} name="${body.displayName}" host=${body.host}:${body.port} ranked=${!!key}`);
  res.json(response);
});

// Looks up the room and checks its token; sends the error response itself.
function authorizedRoom(req: express.Request<{ id: string }>, res: express.Response): RoomEntry | undefined {
  const room = getRoom(req.params.id);
  if (!room) {
    logger.warn(`Request for unknown room — id=${req.params.id}`);
    res.status(404).json({ error: 'Room not found' });
    return undefined;
  }
  if (!isAuthorized(room, bearerToken(req.header('authorization')))) {
    logger.warn(`Unauthorized request — id=${req.params.id} ip=${req.ip}`);
    res.status(401).json({ error: 'Invalid or missing room token' });
    return undefined;
  }
  return room.entry;
}

const isCount = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v);
const clampCount = (v: number, max: number): number => Math.min(Math.max(Math.trunc(v), 0), max);

const MAX_ROSTER = 1_000;

// Lenient on purpose: a malformed roster only means nobody is proven present.
function parseRoster(raw: unknown): { humans: string[]; tickets: string[] } | undefined {
  const r = (raw && typeof raw === 'object' ? raw : undefined) as Record<string, unknown> | undefined;
  const strings = (v: unknown): string[] =>
    Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string').slice(0, MAX_ROSTER) : [];
  return r ? { humans: strings(r.humans), tickets: strings(r.tickets) } : undefined;
}

app.post('/api/rooms/:id/heartbeat', (req, res) => {
  const room = authorizedRoom(req, res);
  if (!room) return;

  const { playerCount, botCount } = (req.body ?? {}) as { playerCount?: unknown; botCount?: unknown };
  if (playerCount != null && !isCount(playerCount)) {
    res.status(400).json({ error: 'Invalid playerCount' });
    return;
  }
  if (botCount != null && !isCount(botCount)) {
    res.status(400).json({ error: 'Invalid botCount' });
    return;
  }
  const ranked = getRankedRoom(req.params.id);
  if (ranked) {
    const roster = parseRoster((req.body as { roster?: unknown } | undefined)?.roster);
    if (roster) recordRoster(ranked, roster);
  }
  if (playerCount != null) room.playerCount = clampCount(playerCount, room.maxPlayers);
  if (botCount != null) room.botCount = clampCount(botCount, MAX_BOTS_LIMIT);
  room.lastHeartbeat = Date.now();
  res.json({ ok: true });
});

// Graceful unregister on server shutdown. Unknown ids stay a harmless 200.
app.delete('/api/rooms/:id', (req, res) => {
  if (getRoom(req.params.id) && !authorizedRoom(req, res)) return;
  const existed = removeRoom(req.params.id);
  forgetRankedRoom(req.params.id);
  forgetReservations(req.params.id);
  logger.info(`Room unregistered — id=${req.params.id} existed=${existed}`);
  res.json({ ok: true, existed });
});

app.get('/api/rooms', (_req, res) => {
  const rooms = getAllRooms();
  logger.debug(`Listed ${rooms.length} room(s)`);
  res.json(rooms);
});

// Anonymous account on first launch. The credential is shown once.
app.post('/api/accounts', rateLimit(10, 60_000), async (req, res) => {
  const displayName = sanitizeName((req.body as { displayName?: unknown } | undefined)?.displayName);
  const account = await createAccount(displayName);
  logger.info(`Account created — id=${account.id}`);
  res.json({ id: account.id, credential: account.credential });
});

// Join ticket for a ranked room. The latest display name travels with the request.
app.post('/api/tickets', rateLimit(60, 60_000), async (req, res) => {
  const account = await authenticate(bearerToken(req.header('authorization')));
  if (!account) {
    res.status(401).json({ error: 'Invalid or missing account credential' });
    return;
  }
  const body = (req.body ?? {}) as { roomId?: unknown; displayName?: unknown };
  const room = typeof body.roomId === 'string' ? getRoom(body.roomId) : undefined;
  const ranked = room && getRankedRoom(room.entry.id);
  if (!room || !ranked) {
    res.status(404).json({ error: 'Ranked room not found' });
    return;
  }
  const displayName = sanitizeName(body.displayName ?? account.displayName);
  if (displayName !== account.displayName) await store.setDisplayName(account.id, displayName);
  const ticket = issueTicket({ accountId: account.id, displayName, serverKeyId: ranked.keyId, roomId: room.entry.id });
  res.json({ ticket: ticket.toString('base64') });
});

// "Play now": the manager picks an official ranked room for the caller (spec:
// Placement) and returns it with a ticket. `exclude` lists rooms the client
// already failed to join. Always places someone when any official room has a slot.
app.post('/api/play', rateLimit(30, 60_000), async (req, res) => {
  const account = await authenticate(bearerToken(req.header('authorization')));
  if (!account) {
    res.status(401).json({ error: 'Invalid or missing account credential' });
    return;
  }
  const body = (req.body ?? {}) as { exclude?: unknown; displayName?: unknown };
  const exclude = new Set(Array.isArray(body.exclude) ? body.exclude.filter((v): v is string => typeof v === 'string') : []);
  const rating = (await store.rating(humanRatingId(account.id)))?.rating ?? RATING_CONFIG.startRating;
  const chosen = pickRoom(rating, await candidatesFor(getAllRooms(), exclude));
  const ranked = chosen && getRankedRoom(chosen.entry.id);
  if (!chosen || !ranked) {
    res.status(404).json({ error: 'No ranked server has a free slot right now' });
    return;
  }
  const displayName = sanitizeName(body.displayName ?? account.displayName);
  if (displayName !== account.displayName) await store.setDisplayName(account.id, displayName);
  reserve(chosen.entry.id, account.id, rating);
  const ticket = issueTicket({ accountId: account.id, displayName, serverKeyId: ranked.keyId, roomId: chosen.entry.id });
  logger.info(`Placed account ${account.id} (${Math.round(rating)}) in room ${chosen.entry.id}`);
  res.json({ room: chosen.entry, ticket: ticket.toString('base64') });
});

// Verification keys for game servers (they also get them at register).
app.get('/api/keys', (_req, res) => {
  res.json(publicKeys());
});

app.get('/api/me', async (req, res) => {
  const account = await authenticate(bearerToken(req.header('authorization')));
  if (!account) {
    res.status(401).json({ error: 'Invalid or missing account credential' });
    return;
  }
  const rating = await store.rating(`acct:${account.id}`);
  if (!rating) {
    res.status(404).json({ error: 'No rating' });
    return;
  }
  const rank = rating.eligible ? (await store.countEligibleAbove(rating.rating)) + 1 : null;
  res.json({ id: rating.id, displayName: rating.displayName, rating: Math.round(rating.rating), ratedEvents: rating.ratedEvents, rank });
});

const MAX_LEADERBOARD = 100;

app.get('/api/leaderboard', async (req, res) => {
  const limit = Math.min(Math.max(Number(req.query.limit) || 50, 1), MAX_LEADERBOARD);
  const rows = await store.leaderboard(limit);
  res.json(rows.map((r, i) => ({ rank: i + 1, id: r.id, kind: r.kind, displayName: r.displayName, rating: Math.round(r.rating) })));
});

// Elimination results from a ranked room (room token auth, like heartbeats).
app.post('/api/rooms/:id/results', async (req, res) => {
  const room = authorizedRoom(req, res);
  if (!room) return;
  const ranked = getRankedRoom(req.params.id);
  if (!ranked) {
    res.status(403).json({ error: 'Room is not ranked' });
    return;
  }
  const body = parseResults(req.body);
  if (typeof body === 'string') {
    res.status(400).json({ error: body });
    return;
  }
  const outcome = await applyResults(store, ranked, body);
  if (!outcome.duplicate) logger.debug(`Results — room=${req.params.id} applied=${outcome.applied} skipped=${outcome.skipped}`);
  res.json({ ok: true, ...outcome });
});

function requestBaseUrl(req: express.Request): string {
  const configured = process.env.PUBLIC_URL?.trim().replace(/\/+$/, '');
  if (configured) return configured;
  return `${req.protocol}://${req.get('host')}`;
}

// Start a replay upload from a registered game server (official or community).
app.post('/api/rooms/:id/replays', async (req, res) => {
  const room = authorizedRoom(req, res);
  if (!room) return;
  const official = !!room.official;
  if (!official) {
    const quotaError = checkCommunityUploadQuota(req.params.id, req.ip ?? 'unknown');
    if (quotaError) {
      logger.warn(`Replay upload rejected (${quotaError}) — room=${req.params.id} ip=${req.ip}`);
      res.status(429).json({ error: quotaError });
      return;
    }
  }
  const parsed = parseUploadRequest(req.body, official);
  if (typeof parsed === 'string') {
    res.status(400).json({ error: parsed });
    return;
  }
  const existing = await store.replay(parsed.matchId);
  // The room that started an upload may start it again until it is complete.
  const retry = existing?.status === 'pending' && existing.roomId === req.params.id;
  if (existing && !retry && existing.expiresAt > Date.now()) {
    res.status(409).json({ error: 'Replay already exists for this matchId' });
    return;
  }
  const doc = buildReplayDoc(parsed, req.params.id, official);
  await store.putReplay(doc);
  const signed = await replayStorage.signedUpload(parsed.matchId, parsed.bytes, requestBaseUrl(req));
  logger.info(`Replay upload issued — match=${parsed.matchId} room=${req.params.id} bytes=${parsed.bytes} official=${official}`);
  res.json({ uploadUrl: signed.url, uploadHeaders: signed.headers, expiresAt: doc.expiresAt });
});

// Confirm a replay upload after the game server PUTs the bytes to storage.
app.post('/api/rooms/:id/replays/:matchId/complete', async (req, res) => {
  const room = authorizedRoom(req, res);
  if (!room) return;
  const matchId = String(req.params.matchId);
  if (!MATCH_ID_RE.test(matchId)) {
    res.status(400).json({ error: 'Invalid matchId' });
    return;
  }
  const doc = await store.replay(matchId);
  if (!doc || doc.roomId !== req.params.id) {
    res.status(404).json({ error: 'Replay upload not found' });
    return;
  }
  if (doc.status === 'ready') {
    res.json({ ok: true, expiresAt: doc.expiresAt });
    return;
  }
  const info = await replayStorage.inspect(matchId);
  if (!info || info.size !== doc.bytes || !hasCtrpMagic(info.head)) {
    await replayStorage.deleteObject(matchId).catch(() => undefined);
    await store.deleteReplay(matchId).catch(() => undefined);
    logger.warn(`Replay upload failed validation — match=${matchId} room=${req.params.id} size=${info?.size ?? 'missing'}`);
    res.status(400).json({ error: 'Uploaded object is missing, wrong size, or not a replay' });
    return;
  }
  doc.status = 'ready';
  doc.expiresAt = Date.now() + replayTtlMs(doc.official);
  await store.putReplay(doc);
  logger.info(`Replay ready — match=${matchId} room=${req.params.id} bytes=${doc.bytes}`);
  res.json({ ok: true, expiresAt: doc.expiresAt });
});

// Download a truth replay (authenticated registered players only).
app.get('/api/replays/:matchId', rateLimit(30, 60_000), async (req, res) => {
  const account = await authenticate(bearerToken(req.header('authorization')));
  if (!account) {
    res.status(401).json({ error: 'Invalid or missing account credential' });
    return;
  }
  const matchId = String(req.params.matchId);
  if (!MATCH_ID_RE.test(matchId)) {
    res.status(400).json({ error: 'Invalid matchId' });
    return;
  }
  const doc = await store.replay(matchId);
  const now = Date.now();
  if (!doc || doc.expiresAt <= now) {
    res.status(404).json({ error: 'Server replay not available (expired or not recorded)' });
    return;
  }
  if (doc.status === 'pending') {
    res.status(409).json({ error: 'Server replay is still uploading — try again in a moment.', pending: true });
    return;
  }
  const signed = await replayStorage.signedDownload(matchId, requestBaseUrl(req));
  res.json({
    downloadUrl: signed.url,
    bytes: doc.bytes,
    ticks: doc.ticks,
    date: doc.date,
    room: doc.room,
    complete: doc.complete,
    expiresAt: doc.expiresAt,
  });
});

// Local disk blob endpoints (used only when REPLAY_STORAGE=local).
if (replayStorage.kind === 'local') {
  // The signature is checked before the body is read into memory.
  const signedPut: express.RequestHandler = (req, res, next) => {
    const check = replayStorage.verifyLocalToken!('put', String(req.params.matchId), req.query as Record<string, unknown>);
    if (!check.ok) {
      res.status(403).json({ error: check.error });
      return;
    }
    res.locals.bytes = check.bytes;
    next();
  };
  const rawReplay = express.raw({ type: '*/*', limit: MAX_OFFICIAL_REPLAY_BYTES });
  app.put('/api/replays/blob/:matchId', signedPut, rawReplay, async (req, res) => {
    const matchId = String(req.params.matchId);
    const existing = await store.replay(matchId);
    if (existing?.status === 'ready') {
      res.status(412).json({ error: 'Replay already finalized' });
      return;
    }
    const body = Buffer.isBuffer(req.body) ? req.body : Buffer.alloc(0);
    if (body.length !== res.locals.bytes) {
      res.status(400).json({ error: `Expected ${res.locals.bytes} bytes, got ${body.length}` });
      return;
    }
    await replayStorage.writeLocal!(matchId, body);
    res.status(200).end();
  });

  app.get('/api/replays/blob/:matchId', async (req, res) => {
    const matchId = String(req.params.matchId);
    const check = replayStorage.verifyLocalToken!('get', matchId, req.query as Record<string, unknown>);
    if (!check.ok) {
      res.status(403).json({ error: check.error });
      return;
    }
    const bytes = await replayStorage.readLocal!(matchId);
    if (!bytes) {
      res.status(404).json({ error: 'Replay blob not found' });
      return;
    }
    res.setHeader('Content-Type', 'application/octet-stream');
    res.setHeader('Content-Length', String(bytes.length));
    res.send(bytes);
  });
}

// Malformed JSON bodies etc. => JSON error instead of an HTML stack page.
app.use((err: { status?: number; statusCode?: number }, _req: express.Request, res: express.Response, _next: express.NextFunction) => {
  const status = err.status ?? err.statusCode ?? 500;
  if (status >= 500) logger.error('Unhandled error', err);
  res.status(status).json({ error: status >= 500 ? 'Internal error' : 'Bad request' });
});

let lastReplaySweep = 0;
const REPLAY_SWEEP_MS = 5 * 60_000;

const evictionInterval = setInterval(() => {
  const removed = evictStale(HEARTBEAT_INTERVAL + EVICT_GRACE);
  const liveIds = new Set(getAllRooms().map((room) => room.id));
  pruneRankedRooms(liveIds);
  pruneReservations(liveIds);
  if (removed > 0) {
    logger.warn(`Evicted ${removed} stale room(s)`);
  }
  const now = Date.now();
  if (replayStorage.sweepLocal && now - lastReplaySweep >= REPLAY_SWEEP_MS) {
    lastReplaySweep = now;
    replayStorage.sweepLocal(store, now).then((swept) => {
      if (swept > 0) logger.info(`Swept ${swept} expired local replay(s)`);
    }).catch((err) => logger.warn('Local replay sweep failed:', err));
  }
}, EVICT_SCAN_MS);

export function stopEviction(): void {
  clearInterval(evictionInterval);
}

export default app;
