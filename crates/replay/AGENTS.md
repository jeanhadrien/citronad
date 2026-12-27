# `replay/` — replay files

Format, writer, reader, truth recorder, playback into a world, and the
side-by-side reading of a match's two tracks (netcode debugging).
Root rules: `../../AGENTS.md`. Specs: `docs/specs/replay.md`; file transfer:
`docs/specs/netcode.md` (FILE rules).

## Boundaries

- Depends on `shared/` only. No Lightyear timelines, no disk, no network, no
  wall clock, no `rand`: the runner brings bytes, match id and date. Wasm-safe.
- A file holds its own types (`frame.rs`), never a game component, so a protocol
  change alone keeps old replays readable. `convert.rs` takes game structs apart
  field by field.
- Changing a file type bumps `FORMAT_VERSION`. The reader accepts only the exact
  version: a bump makes every saved replay incompatible.
- A file is untrusted input: every length, the total unpacked size and the work
  of applying it are bounded (`file.rs`), and `Replay::open` validates
  everything, so errors come from it alone. The writer must stay within the same
  limits.
- Playback never simulates. Unknown values read as unknown (`Option`,
  `DriveUnknown`), never as defaults.
- No chat and no network address in a file.

## Test

Size and cost measurements are ignored tests:
`cargo test -p citronad-replay --release -- --ignored --nocapture`.
End to end: `nettest`'s `replay`.
