# Vendored crates

Patched copies of crates.io dependencies, wired in through `[patch.crates-io]`
in the root `Cargo.toml`. The first commit touching each directory is the
pristine upstream release; later commits are our edits (`git log -- vendor/<crate>`),
and every edit is marked `// CITRONAD PATCH:`.

| Crate | Upstream | Why | Drop when |
|-------|----------|-----|-----------|
| `xwt-web` | 0.22.1 | Sets `outgoingHighWaterMark = 32` and `outgoingMaxAge`/`incomingMaxAge = 100 ms` on `transport.datagrams()` because Chromium's default HWM of 1 blocks every `writer.write()` on a 7-25 ms Network Service IPC round-trip, saturating `aeronet_webtransport`'s serial `send_loop` into a 300-500 ms uplink FIFO backlog. | Upstream `xwt-web` configures/pipelines datagram writes without serializing on Chromium's HWM=1. |
| `lightyear_transport` | 0.31.0 | Adds `Transport::packet_loss()`, a read-only accessor for the loss it already computes (all `pub(crate)` upstream), for the client's performance overlay; no wire change. | Lightyear exposes packet loss publicly. |
| `lightyear_prediction` | 0.31.0 | `handle_local_timeline_shift_history_diff_receiver` shifts `HistoryDiffReceiver<C>` by `LocalTimelineShift::delta` for every entity in `ReplicationStorage` (including `Interpolated` remote entities), even though `HistoryDiffReceiver` stores authoritative server ticks (matching `ConfirmedHistory`), not `LocalTimeline` ticks. On initial sync to a running server, `base_tick` jumps far into the future and all subsequent diffs (`TrailDiff`) stay stuck in `pending` forever. Removed the observer (`plugin.rs`, `predicted_history.rs`). Also, `effective_max_rollback_ticks` no longer caps the rollback depth at `maximum_predicted_ticks` (`manager.rs`): with a small prediction budget the client ignored every server correction. No wire change. | Lightyear stops shifting `HistoryDiffReceiver` on `LocalTimelineShift`, and its prediction limit no longer drops state rollbacks. |
| `lightyear_prediction` | 0.31.0 | Prune confirmed history for predicted diff components in `Update`, after the fixed loop but before replication advances its diff cursor in `PostUpdate`. With both systems unordered in `PostUpdate`, a turn after a long straight could reference a discarded trail base and block all state rollbacks until the next full snapshot. | Lightyear orders cursor cleanup after history pruning or otherwise keeps the base usable. |
