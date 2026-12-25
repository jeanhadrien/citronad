# `replay/` — replay files

Root rules: `../../AGENTS.md`. Spec: `docs/specs/replay.md`; the file transfer:
`docs/specs/netcode.md` (FILE rules).

## Purpose

What a match looked like, tick by tick, and how to show it again: the file
format, its writer and reader, the truth recorder (server and local practice),
playback into a world, and netcode debugging's reading of a match's two tracks.

## Boundaries

- Depends on `shared/` only. No Lightyear timelines, no disk, no network, no
  wall clock, no `rand`: the runner brings bytes, match id and date. Wasm-safe.
- A file holds its own types (`frame.rs`), never a game component, so a
  protocol change keeps old replays readable. Changing a file type bumps
  `FORMAT_VERSION` (new `NetEntry` variants go last, so older files stay
  readable). `convert.rs` takes game structs apart field by field.
- A file is untrusted input: every length, the total unpacked size and the
  work of applying it are bounded (`file.rs`), and
  `Replay::open` validates everything, so errors come from it alone. The
  writer must stay within the same limits.
- Playback never simulates. Unknown values read as unknown (`Option`,
  `DriveUnknown`), never as defaults.
- No chat and no network address in a file.

## Map

- `frame.rs` (state, events, netcode entries), `change.rs` (deltas; a keyframe
  is the delta from nothing), `file.rs` (layout, limits), `writer.rs`,
  `reader.rs` (`Replay`, `Cursor`, markers).
- `bounds.rs` — where a match's recording starts and ends, for both recorders.
- `capture.rs` (world to frame), `truth.rs`, `playback.rs`.
- `compare.rs` (spec DBG rules): which entry each timeline shows, ghosts and
  problems. Its UI: `client-session/src/viewer/netdebug.rs`,
  `client-ui/src/dev/netdebug.rs`, `client-render/src/ghosts.rs`.
- Who calls it: `server/src/replay.rs` (record, upload),
  `client-session/src/replay.rs` (client track) and `local/replay.rs`
  (practice), `client-core/src/replays.rs` (disk), `client-lobby/src/replays.rs` (download).

## Test

`cargo nextest run -p citronad-replay` (a real match of `game`, played back).
Size and cost: `cargo test -p citronad-replay --release -- --ignored --nocapture`.
End to end: `nettest`'s `replay`.
