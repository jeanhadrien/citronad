# Netcode and operations backlog

This file lists what is **open**, plus the measurements behind the current
netcode (at the end). The rules are `docs/specs/netcode.md`; the headless
harness is `crates/nettest` (`cargo nextest run -p citronad-nettest`; arrival
measurements with
`cargo test -p citronad-nettest --test measure -- --ignored --nocapture`).

## Needs a decision from JH

- [ ] **Approve the tuning values.** Nothing below has been signed off by a
  human playtest: the physics retune (`MAX_SPEED_MULT` 3.0, `GRIND_RANGE`
  72, `ARENA_WALL_GRIND` 0.4, inertia rates, rubber cost/regen, arena
  2000x2000, trail cap 2400), the 12-tick late window, the redundancy bounds
  (16 commands, 48 ticks) and the abuse budgets (600 batches/s, 60 rejections/s,
  10 requests/s). The netcode numbers are measured on loopback with a
  conditioner but untuned against real players.
- [ ] **Turn-delay design question.** The client uses no extra input delay
  (`InputDelayConfig::no_input_delay()`); a late turn (inside the window)
  costs one visible state rollback. Options: keep it, add a small fixed delay
  so fewer turns are late, or have the client patch its input history from the
  ack's `Applied { server_tick }` to avoid the snap. Needs real-player data.

## Open: transport and loss

- [ ] **Unauthenticated, unencrypted raw UDP (desktop path).** Any address that
  sends a packet becomes a link; spoofed-source floods are only bounded (32
  unadmitted links, 5 s hello timeout, no replicated state, one tiny ack and
  one empty replicon tick heartbeat per frame).
  Planned: Lightyear's netcode transport with connect tokens issued by the
  manager. The browser path already runs over WebTransport. Server authority is
  not a substitute for authenticated sessions.
- [ ] **Burst loss and outages over 400 ms.** A command is repeated for at
  most 48 ticks (400 ms) and the outbox holds 16, so a longer outage loses
  turns (rejected or never seen, never invented). The conditioner drops
  packets independently; bursts of consecutive loss, duplication and long
  outages are not measured.
- [ ] **Natural timeline resync under jitter.** A forced resync with turns in
  flight is covered by a nettest; a resync caused by real jitter has not been
  observed end to end.
- [ ] Not measured: client frame hitches and catch-up bursts, long sessions,
  server restart, two or more clients playing together under impairment, abuse
  budgets against real client traces.
- [ ] Keyboard queue behaviour on focus loss and long sync stalls (menu,
  death, respawn, disconnect/reconnect are verified).
- [ ] The conditioner is unseeded: runs are not reproducible and no
  seeds/traces are saved, so failures cannot yet become regression fixtures.

## Open: gameplay and fairness

- [x] **Bot self-trapping** (phase 1, step B). The old brain died almost only on
  its own trail (98-100% of deaths; 0.8-2.3 deaths per rider-match). The brain is
  now a planner (candidate maneuvers, flood-fill room, physics check) and the
  default roster dies 0.00-0.01 times per 1v1 match, 0.01 in ffa4, 0.15-0.29 in
  ffa8 (8 riders, lowered level of detail) and 0.005-0.02 per rider-round in
  rounds4 (`crates/lab/suites/`, release). Open: in `rounds4` no round ends
  by last standing any more (bots have fighting terms, grinding and rubber, but no boldness that grows with the round: stalls end on the time limit; evading bots are still rarely killed (about 6% of own-trail deaths in rounds are forced by an opponent, the rest are self-kills); see `docs/guides/dev.md` Lab), and a weak
  build (difficulty 500) still dies on its own trail by design. Tuning the
  planner changes the `bot_duel` and `rounds` goldens (bless after intent).
  Settled by JH: kills between evading bots stay rare, no rule change. The
  server seats four hard bots, one medium and the artist Escher (the official
  config only the first ones up to three riders, `server.min_riders`;
  `crates/bots/rosters/default.toml`, `bots.roster` in the server config to
  override; the generated ladder is `ladder.toml`). Open: in 6-rider rounds the artist wins about
  25% of rounds (it survives while fighters die in the crowd), the ladder was
  measured in full-detail duels while 5+ riders use a lower level of detail.
- [ ] Collision fairness follow-ups (`crates/shared/src/systems/player.rs`):
  same-tick crossings, head-on meetings and endpoint tolerances are resolved.
  Left: client prediction reads an opponent's newest confirmed trail, about
  one RTT behind the predicted tick, so the own rider can locally drive
  through that stretch until corrected (extrapolating the opponent head is
  the candidate fix); x86_64/wasm32 bit-identity is argued (scalar `+ - * /`,
  correctly rounded sqrt, no FMA), not measured (run the lab goldens on
  wasm32-wasip1 to verify).
- [ ] **Per-tick replication.** `Trail` carries corners only and
  `simulate_riders` writes every component with `set_if_neq`, so only real
  changes replicate: 58 → 13 KB/s per client with two riders
  (`measure.rs::downlink_bandwidth_with_long_trails`). What is left changes
  every tick (`Pose`, and `Drive` (rubber, target speed) and `SpeedMult` while
  they move); `Velocity` was removed (nothing read it). `Trail` goes out as
  diffs (`TrailDiff`: push/drop-front), so turn spam no longer resends the
  whole corner list: with `local.toml` (6 bots + 1 client, 120 Hz, 20 ms
  RTT), `Trail` 31 → 0.55 kB/s and the link 55 → 19 kB/s. Needs the vendored
  replicon fixes (`vendor/README.md`). Left: `Pose` (17 B per rider per
  tick) and `Drive`/`SpeedMult` (change nearly every tick) dominate;
  no nettest yet of trail convergence under turn spam and loss.
- [ ] Diagnostics (a single client's ticks, turn fates and rollback ranges
  against the server are covered by the replay viewer's netcode drawer, spec
  `replay.md` DBG; left: structured tracing and metrics): structured tracing correlating session, command, intended
  tick, applied/rejected and rollback range (the server `TurnLog` and harness
  traces exist; client side and rollback ranges do not); RTT/jitter/loss,
  correction and bandwidth metrics. The client computes RTT, jitter, uplink
  loss, rollback rate/depth, late turns and frame p99/hitches and shows them
  in the F3 overlay (`crates/client/src/stats.rs`, `docs/guides/dev.md`). The
  server exports over OTLP (`crates/server/src/stats.rs`): per-link RTT and jitter histograms, turn
  fates by outcome, Lightyear's bytes and packet counters (`transport/*`,
  `packets/lost` vs `packets/send`), per-link loss (`server.link.loss`). The
  `full` overlay level also shows the server's tick percentiles, overruns,
  rider counts and the link's loss and bytes/s as the server sees them
  (`ServerFigures`, `crates/server/src/figures.rs`). The client exports its
  figures too (`crates/client/src/telemetry.rs`:
  frame time and hitches, RTT/jitter/loss histograms, rollbacks and depth,
  turn verdicts, connect results, time to admission, session length,
  disconnect reasons; fields in `PRIVACY.md`). Still open: the structured
  tracing above.
- [ ] Presentation and capacity: render smoothing exists
  (`crates/client/src/render/smooth.rs`), but its feel under real jitter and loss is
  unmeasured and opponent trail tails still step at snapshot rate. Still to do:
  rollback cost and brute-force collision
  scans at the intended player count; declared player cap, bandwidth and
  correction targets. Server tick-time percentiles against the 8.33 ms budget
  exist (`ServerStats`, `server.tick.duration`, `server.tick.overrun.total`);
  real-player numbers do not yet.

## Open: UI, deployment and operations

- [ ] **Chat moderation.** Chat has sanitizing and rate limits only: no mute
  or block, no profanity filter, no per-IP limit, no history for late joiners,
  no private or team channels.

- [ ] **In-game UI never run by a human.** Menu, settings/rebinding, server
  browser, HUD, death overlay, quit and autoconnect are covered by unit tests
  and nettest only. The manual checks in `docs/guides/dev.md` still need a person at
  the window.
- [ ] Deployment recipes exist (`docs/guides/release.md`, `deploy/gce/`), but
  diagnostics collection and operational limits are not documented for public
  hosting.
- [ ] **Official capacity is fixed.** One VM runs a fixed number of rooms
  (`citronad-rooms`); nothing adds rooms or VMs when they fill. The rooms of a
  VM export telemetry as one service, so their metrics blend.

## Candidate tooling (not adopted)

Linux `tc netem` and Windows clumsy/WinDivert for real-socket impairment,
Wireshark for packet shape, `proptest` for command sequences, and a CI
workflow running the bounded nettest matrix. A broader scheduled matrix
(RTT 30-250 ms, jitter 0-50 ms, loss 0-5%, outages 100-500 ms, 30-144 FPS)
should be a small representative set, not the Cartesian product.

## Measurements

### Turn arrival margin

Server tick at receipt minus the client's intended tick, for the first copy
to arrive. A command is on time while this is <= -1 (the receipt tick is
already simulated), so -4 means 4 ticks of slack. 40 presses per profile
(`tests/measure.rs`, staircase of 16-tick steps), 120 Hz, real UDP loopback,
Lightyear's receive-side conditioner on both ends (RTT split evenly, jitter
uniform +/- per direction), redundant turn batches:

| Profile (RTT / jitter / loss) | min | p50 | p95 | max | Late (>= 0) | Rejected | Rollbacks |
|-------------------------------|-----|-----|-----|-----|-------------|----------|-----------|
| 0 ms / 0 / 0%                 | -4  | -4  | -3  | -3  | 0 of 40     | 0        | 0         |
| 0 ms / +-5 / 0%               | -4  | -4  | -3  | -3  | 0 of 40     | 0        | 0         |
| 50 ms / +-10 / 0%             | -7  | -6  | -5  | -4  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 0%            | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 3% (3 runs)   | -9  | -7  | -5  | -3..-4 | 0 of 40  | 0        | 0         |
| 100 ms / +-30 / 5%            | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 250 ms / +-50 / 0%            | -11 | -8  | -5  | -3  | 0 of 40     | 0        | 0         |

Every command ran exactly on its intended tick in every row. One run per row,
unseeded conditioner, independent drops (no burst loss). The CI test
`redundant_turns_keep_every_press_on_time_at_150ms_and_3_percent_loss`
asserts no rejection and at most 2 late turns of 40 at that profile.

Before redundant batches, the ordered-reliable channel gave at 150 ms / +-20 /
3%: max +23 ticks, 4 late, 2 rejected `TooLate`. A lost packet delayed every
later turn by one resend round (13-23 ticks at 150 ms RTT).

### Server loop wait

The server wakes once per fixed tick (`run_per_tick`). Release server, bots,
no players, Windows dev box, 20 s sample (`NETTEST_SERVER_WAIT_US` sets the
harness server's wait; `0` gives the old 1 ms loop):

| Wait | Idle CPU (% of a core) | 0 ms RTT margin min / p50 | 250 ms RTT min / p50 |
|------|------------------------|---------------------------|----------------------|
| none (flat out) | 98 | as 1 ms | as 1 ms |
| 1 ms (old) | 2.2 | -4 / -4 | -12 / -8 |
| 2 ms | 2.7 | -4 / -4 | -11 / -8 |
| 1 tick (8.33 ms) | 1.3 | -5 / -4 | -13 / -9 |

### Bandwidth

- `set_if_neq` on every sim write: 58 -> 13 KB/s per client downlink with two
  staircasing riders (`measure.rs::downlink_bandwidth_with_long_trails`).
- `Trail` as diffs, 7 riders at 120 Hz: 31 -> 0.55 kB/s for `Trail`.
