# `server-manager/` — lobby service (Bun + TypeScript)

Root rules: `../AGENTS.md`. API, env vars and deployment: `README.md`. Rating design: `docs/to_handle/matchmaking-elo.md`.

## Boundaries

- Separate from the Rust workspace: it shares no code with it, only the HTTP
  contract. A change to that contract is made on both sides in the same change
  (`crates/server/src/announce.rs`, `ranked.rs`, `replay.rs`; `crates/client-lobby/src/browser.rs`, `account.rs`, `replays.rs`).
- It knows nothing about the simulation. It rates the elimination events the
  game server reports; it never re-derives who killed whom.
- Rooms are in memory. Accounts, ratings, keys and tickets go through the store
  interface (`src/store/`: memory or Firestore); no direct Firestore calls elsewhere.

## Dev loop

- `bun run dev` (watch mode, `:3001`), `bun run typecheck` before committing,
  `bun run smoke` for the smoke scripts.
- A bot's rating id comes from its build (name and fingerprint of its values
  and its roster's tuning): a retuned or renamed bot is a new rated identity.
