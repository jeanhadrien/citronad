# `replay/` — replay files

Root rules: `../../AGENTS.md`. Spec: `docs/specs/replay.md`; the file transfer:
`docs/specs/netcode.md` (FILE rules).

## Purpose

What a match looked like, tick by tick, and how to show it again: the file
format, its writer and reader, the truth recorder (server and local practice)
and playback into a world.

## Boundaries

- Depends on `shared/` only. No Lightyear timelines, no disk, no network, no
  wall clock, no `rand`: the runner brings bytes, match id and date. Wasm-safe.
- A file holds its own types (`frame.rs`), never a game component, so a
  protocol change keeps old replays readable. Changing a file type bumps
  `FORMAT_VERSION`. `convert.rs` takes game structs apart field by field.
- A file is untrusted input: every length is bounded before allocating, and
  `Replay::open` validates everything, so errors come from it alone.
- Playback never simulates. Unknown values read as unknown (`Option`,
  `DriveUnknown`), never as defaults.
- No chat and no network address in a file.

## Map

- `frame.rs` (state, events, netcode entries), `change.rs` (deltas; a keyframe
  is the delta from nothing), `file.rs` (layout, limits), `writer.rs`,
  `reader.rs` (`Replay`, `Cursor`, markers).
- `bounds.rs` — where a match's recording starts and ends, for both recorders.
- `capture.rs` (world to frame), `truth.rs`, `playback.rs`.
- Who calls it: `server/src/replay.rs` (record, send),
  `client-session/src/replay.rs` (client track, receive) and `local/replay.rs`
  (practice), `client-core/src/replays.rs` (disk).

## Test

`cargo nextest run -p citronad-replay` (a real match of `game`, played back).
Size and cost: `cargo test -p citronad-replay --release -- --ignored --nocapture`.
End to end: `nettest`'s `replay`.
