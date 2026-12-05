# Vendored crates

Patched copies of crates.io dependencies, wired in through `[patch.crates-io]`
in the root `Cargo.toml`. The first commit touching each directory is the
pristine upstream release; later commits are our edits (`git log -- vendor/<crate>`),
and every edit is marked `// CITRONAD PATCH:`.

| Crate | Upstream | Why | Drop when |
|-------|----------|-----|-----------|
| `xwt-web` | 0.15.0 | Firefox's `datagrams.readable` is not a byte stream, so BYOB `getReader` throws and the browser connection never completes. Falls back to a default reader. | The Bevy bump brings xwt-web >= 0.22 (has the same fallback). |
| `lightyear_transport` | 0.28.0 | `MAX_PACKET_SIZE` is a hard-coded 1200; Firefox reports `maxDatagramSize` 1024 and silently drops larger datagrams. Lowered to 1024. Changes the wire format: bump `PROTOCOL_VERSION`. Also adds `Transport::packet_loss()`, a read-only accessor for the loss it already computes (all `pub(crate)` upstream), for the client's performance overlay; no wire change. | Lightyear makes the packet size configurable (and exposes packet loss). |
| `bevy_replicon` | 0.41.1 | Diff replication never sends diffs: a client's diff cursor is not recorded from snapshots (insertions and mutations), so every send stays a full snapshot; and `DiffHistory::diffs_after` uses `<=` where it needs `<`, so the first diff after a snapshot is another snapshot. Backport of upstream 5ee7397d (cursor tracking, touches `server.rs`, `serialized_data.rs`, `updates.rs`, `client_ticks.rs`) and ece9f607 (off by one in `diff.rs`, with its unit tests). Lightyear 0.28 pins 0.41. No wire change. Also backports the change-collection speedups of upstream 0.45 in `collect_changes` (`server.rs`): client lookups (visibility, entity ticks, priority) happen once per entity and client instead of per component, unchanged and `Once` components skip before any priority lookup, component pointers are fetched once per entity; same messages. Not ported: the archetype scan skipping (needs 0.45 visibility lifetimes). | Lightyear moves to bevy_replicon >= 0.44.3. |
