// Smoke test for server-manager replay upload, validation, auth, and download.
import assert from 'node:assert/strict';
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

try {
  // 1. Register a community room.
  const reg = await json(`${base}/api/rooms`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ host: '127.0.0.1', port: 5000, displayName: 'Community', maxPlayers: 8 }),
  });
  assert.equal(reg.status, 200);
  const { id: roomId, token: roomToken } = reg.body as { id: string; token: string };

  // 2. Upload a valid CTRP payload.
  const matchId = '0123456789abcdef';
  const payload = Buffer.concat([Buffer.from('CTRP', 'ascii'), Buffer.from([3, 0]), Buffer.alloc(64, 0xaa)]);

  const start = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({ matchId, bytes: payload.length, ticks: 120, date: 1_700_000_000, room: 'Community', complete: true }),
  });
  assert.equal(start.status, 200);
  const { uploadUrl } = start.body as { uploadUrl: string };

  const put = await fetch(uploadUrl, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: payload,
  });
  assert.equal(put.status, 200);

  const complete = await json(`${base}/api/rooms/${roomId}/replays/${matchId}/complete`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: '{}',
  });
  assert.equal(complete.status, 200);

  // 3. Unauthenticated download is rejected.
  const unauth = await json(`${base}/api/replays/${matchId}`);
  assert.equal(unauth.status, 401);

  // 4. Create an anonymous player account and download the replay.
  const acct = await json(`${base}/api/accounts`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ displayName: 'Tester' }),
  });
  assert.equal(acct.status, 200);
  const { credential } = acct.body as { credential: string };

  const meta = await json(`${base}/api/replays/${matchId}`, {
    headers: { Authorization: `Bearer ${credential}` },
  });
  assert.equal(meta.status, 200);
  const dl = await fetch((meta.body as { downloadUrl: string }).downloadUrl);
  assert.equal(dl.status, 200);
  const downloaded = Buffer.from(await dl.arrayBuffer());
  assert.deepEqual(downloaded, payload);

  // 5. Reject non-CTRP garbage on complete and delete it.
  const badId = 'fedcba9876543210';
  const badPayload = Buffer.from('NOT_A_REPLAY_FILE_123456', 'ascii');
  const badStart = await json(`${base}/api/rooms/${roomId}/replays`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: JSON.stringify({ matchId: badId, bytes: badPayload.length, ticks: 10, date: 1_700_000_000, room: 'Community', complete: true }),
  });
  assert.equal(badStart.status, 200);
  const badPut = await fetch((badStart.body as { uploadUrl: string }).uploadUrl, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: badPayload,
  });
  assert.equal(badPut.status, 200);
  const badComplete = await json(`${base}/api/rooms/${roomId}/replays/${badId}/complete`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${roomToken}` },
    body: '{}',
  });
  assert.equal(badComplete.status, 400);
  const badGet = await json(`${base}/api/replays/${badId}`, {
    headers: { Authorization: `Bearer ${credential}` },
  });
  assert.equal(badGet.status, 404);

  console.log('replays smoke ok');
} finally {
  stopEviction();
  server.close();
  await fs.rm(process.env.REPLAY_LOCAL_DIR!, { recursive: true, force: true });
}
