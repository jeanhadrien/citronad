# `client-audio/` — client audio (`bevy_seedling`)

Root rules: `../../AGENTS.md`. Audio design: `docs/to_handle/audio.md`.

## Rules

- Only `crates/client/src/main.rs` calls `add_audio`; tests and `nettest` stay
  silent.
- Reads the drawn world and messages in `Update`, never the sim or
  `FixedUpdate`.
- A new sound moment is one `Sfx`, one `Events` field, one cue.
- `crates/client/assets/audio/sounds.toml` is content (like a roster): its
  values are the tuning and the Rust defaults are neutral, an exception to the
  client `Params` rule (`../client-workbench/AGENTS.md`).
- Schedule on seedling's clock (`play_at`, `fade_at`) only what is never taken
  back: a scheduled event cannot be cancelled (pool nodes copy the timeline),
  so music fades evaluate per frame on the audio clock.
- A workbench edit marks `Bank` changed and the director re-applies its state
  at once; the panel must write only on an edit.
- A playing loop keeps its sample and spatial node from spawn: a reload reaches
  it only by despawning it (voices and stems compare their sample with the
  bank's and watch `Modified`).
- A drawn death outside a round is a retirement unless a kill line names it.
