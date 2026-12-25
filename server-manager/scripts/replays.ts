// Smoke test for server-manager replay upload, commitment, validation, auth, and download.
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { promises as fs } from 'node:fs';

process.env.REPLAY_STORAGE = 'local';
process.env.REPLAY_LOCAL_DIR = path.join(os.tmpdir(), `citronad-replay-smoke-${process.pid}`);

const { default: app, stopEviction } = await import('../src/main');

const server = http.createServer(app);
await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
const addr = server.address();
assert(addr && typeof addr === 'object');
const base = `http://127.0.0.1:${addr.port}`;

async function json(url: string, init?: RequestInit) {
  const res = await fetch(url, init);
  const body = await res.json().catch(() => undefined);
  return { status: res.status, body };
}

function makeMatch(): { matchId: string; secret: string } {
  const secretBytes = randomBytes(32);
  const matchId = createHash('sha256').update(secretBytes).digest().subarray(0, 8).toString('hex');
  return { matchId, secret: secretBytes.toString('hex') };
}

try {
  // 1. Register a community room.
  const reg = await json(`${base}/api/rooms`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ host: '127.0.0.1', port: 5000, displayName: 'Community', maxPlayers: 8 }),
  });
  assert.equal(reg.status, 200);
  const { id: roomId, token: roomToken } = reg.body as { id: string; token: string };

  // 2. Forged secret for a known matchId is rejected (prevents matchId squatting).
  const { matchId, secret } = makeMatch();
  const payload = Buffer.concat([Buffer.from('CTRP', 'ascii'), Buffer.from([3, 0]), Buffer.alloc(64, 0xaa)]);

  const forged = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({
      matchId,
      secret: '0'.repeat(64),
      bytes: payload.length,
      ticks: 120,
      date: 1_700_000_000,
      room: 'Community',
      complete: true,
    }),
  });
  assert.equal(forged.status, 400);

  // 3. Create an anonymous player account.
  const acct = await json(`${base}/api/accounts`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ displayName: 'Tester' }),
  });
  assert.equal(acct.status, 200);
  const { credential } = acct.body as { credential: string };

  // 4. Start a valid upload; while pending, GET returns 409 (not 404).
  const start = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({ matchId, secret, bytes: payload.length, ticks: 120, date: 1_700_000_000, room: 'Community', complete: true }),
  });
  assert.equal(start.status, 200);
  const { uploadUrl, uploadHeaders } = start.body as { uploadUrl: string; uploadHeaders: Record<string, string> };

  const whilePending = await json(`${base}/api/replays/${matchId}`, {
    headers: { Authorization: `Bearer ${credential}` },
  });
  assert.equal(whilePending.status, 409);

  // An unfinished upload can be retried by the same room.
  const retry = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({ matchId, secret, bytes: payload.length, ticks: 120, date: 1_700_000_000, room: 'Community', complete: true }),
  });
  assert.equal(retry.status, 200);
  const retryBody = retry.body as { uploadUrl: string; uploadHeaders: Record<string, string> };

  // Signature is checked before reading the body.
  const unsigned = await fetch(`${base}/api/replays/blob/${matchId}?op=put&bytes=1&exp=${Date.now() + 60_000}&sig=00`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: Buffer.alloc(1),
  });
  assert.equal(unsigned.status, 403);

  const put = await fetch(retryBody.uploadUrl, {
    method: 'PUT',
    headers: retryBody.uploadHeaders,
    body: payload,
  });
  assert.equal(put.status, 200);

  const complete = await json(`${base}/api/rooms/${roomId}/replays/${matchId}/complete`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: '{}',
  });
  assert.equal(complete.status, 200);

  // 5. Overwriting after /complete is refused (412).
  const overwrite = await fetch(uploadUrl, {
    method: 'PUT',
    headers: uploadHeaders,
    body: payload,
  });
  assert.equal(overwrite.status, 412);

  // 6. Unauthenticated download is rejected.
  const unauth = await json(`${base}/api/replays/${matchId}`);
  assert.equal(unauth.status, 401);

  // 7. Authenticated download succeeds and returns exact bytes.
  const meta = await json(`${base}/api/replays/${matchId}`, {
    headers: { Authorization: `Bearer ${credential}` },
  });
  assert.equal(meta.status, 200);
  const dl = await fetch((meta.body as { downloadUrl: string }).downloadUrl);
  assert.equal(dl.status, 200);
  const downloaded = Buffer.from(await dl.arrayBuffer());
  assert.deepEqual(downloaded, payload);

  // 8. Reject non-CTRP garbage on complete and delete it.
  const bad = makeMatch();
  const badPayload = Buffer.from('NOT_A_REPLAY_FILE_123456', 'ascii');
  const badStart = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({
      matchId: bad.matchId,
      secret: bad.secret,
      bytes: badPayload.length,
      ticks: 10,
      date: 1_700_000_000,
      room: 'Community',
      complete: true,
    }),
  });
  assert.equal(badStart.status, 200);
  const badBody = badStart.body as { uploadUrl: string; uploadHeaders: Record<string, string> };
  const badPut = await fetch(badBody.uploadUrl, {
    method: 'PUT',
    headers: badBody.uploadHeaders,
    body: badPayload,
  });
  assert.equal(badPut.status, 200);
  const badComplete = await json(`${base}/api/rooms/${roomId}/replays/${bad.matchId}/complete`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: '{}',
  });
  assert.equal(badComplete.status, 400);
  const badGet = await json(`${base}/api/replays/${bad.matchId}`, {
    headers: { Authorization: `Bearer ${credential}` },
  });
  assert.equal(badGet.status, 404);

  console.log('replays smoke ok');
} finally {
  stopEviction();
  server.close();
  await fs.rm(process.env.REPLAY_LOCAL_DIR!, { recursive: true, force: true });
}
