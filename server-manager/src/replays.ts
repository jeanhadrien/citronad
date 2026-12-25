import { createHash, createHmac, randomBytes, timingSafeEqual } from 'crypto';
import { promises as fs } from 'fs';
import os from 'os';
import path from 'path';
import { Storage } from '@google-cloud/storage';
import { FixedWindow } from './rateLimit';
import type { ReplayDoc, Store } from './store/types';

/** Lowercase 16-char hex u64 match id (first 8 bytes of SHA-256 of the match secret). */
export const MATCH_ID_RE = /^[0-9a-f]{16}$/;
/** 32-byte per-match upload secret as 64 lowercase hex chars. */
export const SECRET_RE = /^[0-9a-f]{64}$/;

/** Magic bytes at the start of every `.ctrp` replay file (`crates/replay/src/file.rs`). */
const CTRP_MAGIC = Buffer.from('CTRP', 'ascii');

/** Size caps: official rooms match `MAX_FILE_BYTES` (33 MiB); community rooms are tighter. */
export const MAX_OFFICIAL_REPLAY_BYTES = 33 * 1024 * 1024;
export const MAX_COMMUNITY_REPLAY_BYTES = 16 * 1024 * 1024;

/** Signed URL lifetime for upload/download (5 minutes). */
const SIGNED_URL_TTL_MS = 5 * 60 * 1000;

const HOUR_MS = 60 * 60 * 1000;
const COMMUNITY_TTL_HOURS = Number(process.env.REPLAY_TTL_HOURS) || 24;
const OFFICIAL_TTL_HOURS = Number(process.env.REPLAY_OFFICIAL_TTL_HOURS) || 72;

export interface SignedUrl {
  url: string;
  expiresAt: number;
}

export interface SignedUpload extends SignedUrl {
  /** Headers the uploader MUST send with the PUT request (signed into the URL). */
  headers: Record<string, string>;
}

export interface ReplayObjectInfo {
  size: number;
  head: Uint8Array;
}

export interface ReplayStorage {
  readonly kind: 'local' | 'gcs';
  signedUpload(matchId: string, bytes: number, baseUrl: string): Promise<SignedUpload>;
  signedDownload(matchId: string, baseUrl: string): Promise<SignedUrl>;
  inspect(matchId: string): Promise<ReplayObjectInfo | undefined>;
  deleteObject(matchId: string): Promise<void>;
  /** Local-storage only: verify signed query token on `/api/replays/blob/:matchId`. */
  verifyLocalToken?(op: 'put' | 'get', matchId: string, query: Record<string, unknown>): { ok: true; bytes?: number } | { ok: false; error: string };
  /** Local-storage only: write raw bytes for `matchId`. */
  writeLocal?(matchId: string, bytes: Buffer): Promise<void>;
  /** Local-storage only: read raw bytes for `matchId`. */
  readLocal?(matchId: string): Promise<Buffer | undefined>;
  /** Local-storage only: remove expired blob files. */
  sweepLocal?(store: Store, now: number): Promise<number>;
}

/**
 * Local disk replay storage for development and tests. Uses the same signed-URL
 * contract as GCS by minting HMAC-signed `/api/replays/blob/:matchId` URLs.
 */
export class LocalReplayStorage implements ReplayStorage {
  readonly kind = 'local' as const;
  private dir: string;
  private secret: Buffer;

  constructor(dir = process.env.REPLAY_LOCAL_DIR || path.join(os.tmpdir(), 'citronad-replays')) {
    this.dir = dir;
    const configured = process.env.REPLAY_LOCAL_SIGNING_SECRET?.trim();
    this.secret = configured ? Buffer.from(configured, 'utf8') : randomBytes(32);
  }

  private filePath(matchId: string): string {
    return path.join(this.dir, `${matchId}.ctrp`);
  }

  private sign(op: 'put' | 'get', matchId: string, exp: number, bytes?: number): string {
    const payload = `${op}:${matchId}:${exp}:${bytes ?? ''}`;
    return createHmac('sha256', this.secret).update(payload).digest('hex');
  }

  async signedUpload(matchId: string, bytes: number, baseUrl: string): Promise<SignedUpload> {
    const expiresAt = Date.now() + SIGNED_URL_TTL_MS;
    const sig = this.sign('put', matchId, expiresAt, bytes);
    const url = `${baseUrl}/api/replays/blob/${matchId}?op=put&bytes=${bytes}&exp=${expiresAt}&sig=${sig}`;
    return {
      url,
      headers: { 'content-type': 'application/octet-stream' },
      expiresAt,
    };
  }

  async signedDownload(matchId: string, baseUrl: string): Promise<SignedUrl> {
    const expiresAt = Date.now() + SIGNED_URL_TTL_MS;
    const sig = this.sign('get', matchId, expiresAt);
    const url = `${baseUrl}/api/replays/blob/${matchId}?op=get&exp=${expiresAt}&sig=${sig}`;
    return { url, expiresAt };
  }

  verifyLocalToken(op: 'put' | 'get', matchId: string, query: Record<string, unknown>): { ok: true; bytes?: number } | { ok: false; error: string } {
    if (!MATCH_ID_RE.test(matchId)) return { ok: false, error: 'Invalid matchId' };
    if (query.op !== op) return { ok: false, error: 'Wrong operation' };
    const exp = Number(query.exp);
    if (!Number.isFinite(exp) || exp < Date.now()) return { ok: false, error: 'Signed URL expired' };
    const sig = typeof query.sig === 'string' ? query.sig : '';
    const bytes = op === 'put' ? Number(query.bytes) : undefined;
    if (op === 'put' && (!Number.isInteger(bytes) || (bytes as number) <= 0)) {
      return { ok: false, error: 'Invalid bytes' };
    }
    const expected = this.sign(op, matchId, exp, bytes);
    const a = Buffer.from(sig, 'hex');
    const b = Buffer.from(expected, 'hex');
    if (a.length !== b.length || !timingSafeEqual(a, b)) {
      return { ok: false, error: 'Invalid signature' };
    }
    return { ok: true, bytes };
  }

  async writeLocal(matchId: string, data: Buffer): Promise<void> {
    await fs.mkdir(this.dir, { recursive: true });
    const target = this.filePath(matchId);
    const part = `${target}.part`;
    await fs.writeFile(part, data);
    await fs.rename(part, target);
  }

  async readLocal(matchId: string): Promise<Buffer | undefined> {
    try {
      return await fs.readFile(this.filePath(matchId));
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') return undefined;
      throw err;
    }
  }

  async inspect(matchId: string): Promise<ReplayObjectInfo | undefined> {
    try {
      const handle = await fs.open(this.filePath(matchId), 'r');
      try {
        const stat = await handle.stat();
        const head = Buffer.alloc(6);
        const { bytesRead } = await handle.read(head, 0, 6, 0);
        return { size: stat.size, head: head.subarray(0, bytesRead) };
      } finally {
        await handle.close();
      }
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') return undefined;
      throw err;
    }
  }

  async deleteObject(matchId: string): Promise<void> {
    try {
      await fs.unlink(this.filePath(matchId));
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') throw err;
    }
  }

  async sweepLocal(store: Store, now: number): Promise<number> {
    let entries: string[];
    try {
      entries = await fs.readdir(this.dir);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') return 0;
      throw err;
    }
    let removed = 0;
    for (const name of entries) {
      if (!name.endsWith('.ctrp')) continue;
      const matchId = name.slice(0, -5);
      if (!MATCH_ID_RE.test(matchId)) continue;
      const doc = await store.replay(matchId);
      if (!doc || doc.expiresAt <= now) {
        await this.deleteObject(matchId);
        if (doc) await store.deleteReplay(matchId);
        removed++;
      }
    }
    return removed;
  }
}

/**
 * Production replay storage backed by Google Cloud Storage V4 signed URLs.
 * Cloud Run never proxies replay bytes; game servers PUT directly to GCS and
 * clients GET directly from GCS.
 */
export class GcsReplayStorage implements ReplayStorage {
  readonly kind = 'gcs' as const;
  private storage: Storage;
  private bucketName: string;

  constructor(bucketName: string) {
    this.storage = new Storage();
    this.bucketName = bucketName;
  }

  private objectPath(matchId: string): string {
    return `replays/${matchId}.ctrp`;
  }

  async signedUpload(matchId: string, bytes: number): Promise<SignedUpload> {
    const expiresAt = Date.now() + SIGNED_URL_TTL_MS;
    const file = this.storage.bucket(this.bucketName).file(this.objectPath(matchId));
    const extensionHeaders = {
      'x-goog-content-length-range': `${bytes},${bytes}`,
      'x-goog-if-generation-match': '0',
    };
    const [url] = await file.getSignedUrl({
      version: 'v4',
      action: 'write',
      expires: expiresAt,
      contentType: 'application/octet-stream',
      extensionHeaders,
    });
    return {
      url,
      headers: {
        'content-type': 'application/octet-stream',
        ...extensionHeaders,
      },
      expiresAt,
    };
  }

  async signedDownload(matchId: string): Promise<SignedUrl> {
    const expiresAt = Date.now() + SIGNED_URL_TTL_MS;
    const file = this.storage.bucket(this.bucketName).file(this.objectPath(matchId));
    const [url] = await file.getSignedUrl({
      version: 'v4',
      action: 'read',
      expires: expiresAt,
    });
    return { url, expiresAt };
  }

  async inspect(matchId: string): Promise<ReplayObjectInfo | undefined> {
    const file = this.storage.bucket(this.bucketName).file(this.objectPath(matchId));
    const [exists] = await file.exists();
    if (!exists) return undefined;
    const [metadata] = await file.getMetadata();
    const size = Number(metadata.size);
    if (!Number.isFinite(size) || size < 4) return { size: 0, head: new Uint8Array() };
    const [head] = await file.download({ start: 0, end: Math.min(5, size - 1) });
    return { size, head };
  }

  async deleteObject(matchId: string): Promise<void> {
    const file = this.storage.bucket(this.bucketName).file(this.objectPath(matchId));
    await file.delete({ ignoreNotFound: true });
  }
}

function createReplayStorage(): ReplayStorage {
  const configured = process.env.REPLAY_STORAGE?.trim().toLowerCase();
  const storeMode = (process.env.STORE ?? 'memory').trim().toLowerCase();
  if (!configured && storeMode === 'firestore') {
    throw new Error(
      'STORE=firestore requires REPLAY_STORAGE to be set explicitly ("gcs" on Cloud Run, or "local" for dev)',
    );
  }
  const mode = configured || 'local';
  if (mode === 'gcs') {
    const bucket = process.env.REPLAY_BUCKET?.trim();
    if (!bucket) throw new Error('REPLAY_STORAGE=gcs requires REPLAY_BUCKET');
    return new GcsReplayStorage(bucket);
  }
  if (mode !== 'local') {
    throw new Error(`Unknown REPLAY_STORAGE=${mode} (expected "local" or "gcs")`);
  }
  return new LocalReplayStorage();
}

export const replayStorage: ReplayStorage = createReplayStorage();

export interface ReplayUploadRequest {
  matchId: string;
  secret: string;
  bytes: number;
  ticks: number;
  date: number;
  room: string;
  complete: boolean;
}

/** Verify that `matchId` is the first 8 bytes of SHA-256(`secret`). */
export function verifyMatchSecret(matchId: string, secret: string): boolean {
  if (!MATCH_ID_RE.test(matchId) || !SECRET_RE.test(secret)) return false;
  const expected = createHash('sha256')
    .update(Buffer.from(secret, 'hex'))
    .digest()
    .subarray(0, 8)
    .toString('hex');
  return timingSafeEqual(Buffer.from(expected, 'hex'), Buffer.from(matchId, 'hex'));
}

export function parseUploadRequest(raw: unknown, official: boolean): ReplayUploadRequest | string {
  const b = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  if (typeof b.matchId !== 'string' || !MATCH_ID_RE.test(b.matchId)) {
    return 'Invalid matchId (expected 16 lowercase hex chars)';
  }
  if (typeof b.secret !== 'string' || !SECRET_RE.test(b.secret)) {
    return 'Invalid secret (expected 64 lowercase hex chars)';
  }
  if (!verifyMatchSecret(b.matchId, b.secret)) {
    return 'secret does not match matchId';
  }
  const maxBytes = official ? MAX_OFFICIAL_REPLAY_BYTES : MAX_COMMUNITY_REPLAY_BYTES;
  if (typeof b.bytes !== 'number' || !Number.isInteger(b.bytes) || b.bytes < 16 || b.bytes > maxBytes) {
    return `Invalid bytes (16..${maxBytes})`;
  }
  if (typeof b.ticks !== 'number' || !Number.isInteger(b.ticks) || b.ticks < 0 || b.ticks > 10_000_000) {
    return 'Invalid ticks';
  }
  if (typeof b.date !== 'number' || !Number.isInteger(b.date) || b.date < 0) {
    return 'Invalid date';
  }
  if (typeof b.room !== 'string' || b.room.length > 64) {
    return 'Invalid room';
  }
  if (typeof b.complete !== 'boolean') {
    return 'Invalid complete';
  }
  return {
    matchId: b.matchId,
    secret: b.secret,
    bytes: b.bytes,
    ticks: b.ticks,
    date: b.date,
    room: b.room,
    complete: b.complete,
  };
}

// Upload quotas of non-official rooms (high enough for multi-room hosts).
const COMMUNITY_ROOM_LIMIT_PER_MIN = Number(process.env.REPLAY_ROOM_LIMIT_PER_MIN) || 4;
const COMMUNITY_IP_LIMIT_PER_HOUR = Number(process.env.REPLAY_IP_LIMIT_PER_HOUR) || 40;
const roomUploads = new FixedWindow(COMMUNITY_ROOM_LIMIT_PER_MIN, 60_000);
const ipUploads = new FixedWindow(COMMUNITY_IP_LIMIT_PER_HOUR, HOUR_MS);

/** Counts an upload of a non-official room; the reason when it is refused. */
export function checkCommunityUploadQuota(roomId: string, ip: string): string | undefined {
  if (roomUploads.hit(roomId) > 0) return 'Room replay upload rate limit exceeded';
  if (ipUploads.hit(ip) > 0) return 'IP replay upload quota exceeded';
  return undefined;
}

export function replayTtlMs(official: boolean): number {
  return (official ? OFFICIAL_TTL_HOURS : COMMUNITY_TTL_HOURS) * HOUR_MS;
}

export function hasCtrpMagic(head: Uint8Array): boolean {
  return head.length >= 4
    && head[0] === CTRP_MAGIC[0]
    && head[1] === CTRP_MAGIC[1]
    && head[2] === CTRP_MAGIC[2]
    && head[3] === CTRP_MAGIC[3];
}

/**
 * A pending upload only lives as long as its signed URL, so one that failed does
 * not hold the match id; `/complete` starts the real lifetime.
 */
export function buildReplayDoc(req: ReplayUploadRequest, roomId: string, official: boolean, now = Date.now()): ReplayDoc {
  return {
    matchId: req.matchId,
    roomId,
    official,
    bytes: req.bytes,
    ticks: req.ticks,
    date: req.date,
    room: req.room,
    complete: req.complete,
    status: 'pending',
    createdAt: now,
    expiresAt: now + SIGNED_URL_TTL_MS,
  };
}
