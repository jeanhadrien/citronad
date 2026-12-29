# `client-session/` — headless client runtime

Root rules: `../../AGENTS.md`. Netcode spec: `docs/specs/netcode.md` (normative).

## Boundaries

- Headless (desktop + wasm32): zero GPU, audio or UI. Drives both `client` and
  `nettest`.

## Rules

- **Inputs vs messages:** a held state (brake, soldier walk and aim) is a
  `PlayerInput` field; a one-shot player action is a message on a channel,
  never a `PlayerInput` field.
- **On foot** (`docs/specs/gameplay/soldier.md`): while the own soldier lives,
  the keys and mouse are its own (dead rider's turn, spectate and respawn keys
  stand aside). Aim lives in `FirstPerson` at frame rate (camera reads it,
  never the tick's quantized `Aim`). The cursor is grabbed only while
  `FirstPerson::engaged`; `pointer_free` gates aiming and firing so a click
  that requests browser pointer lock never fires.
- **Rollback:** systems that consume keys, send or stamp turns skip while the
  `Rollback` resource exists (replays reuse Lightyear's recorded inputs).
- **Timeline resync** relabels ticks and re-simulates nothing. Anything holding
  a tick stamp (such as the turn outbox) must follow `LocalTimelineShift` or it
  drifts from prediction.
- **Stats:** each frame or network figure is computed once in `stats`; displays
  and exporters read the resource and compute nothing.
- **Local game:** `local::stop` is the sole exit and leaves the world as it
  found it. The "left clean" tests compare the resource set and entity count
  before start and after stop; a resource that legitimately stays goes in their
  `LAZY` list with a reason. The tutorial runs at 120 Hz only (the client switches
  back from any rate a server left it at).

## Test

- `tests/local_tutorial.rs` plays the solvable tutorial steps through real
  key presses, and a short practice match, headlessly. Online client behaviour
  is tested through `nettest`.
