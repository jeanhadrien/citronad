# TODO

Free-to-edit list of things to do or keep in mind. Agents may write here.

- One section per scope or task, each a list of bullets.
- Every bullet starts with a status:
  - `AGREED:` JH confirmed it, to do later.
  - `AGENT:` an agent judged it worth remembering. Not confirmed.
- Remove a bullet when it is done or dropped. Promote `AGENT:` to `AGREED:` only when JH says so.

## Profiling

- JH: headless mode for profiling client
- AGENT: micro-benchmark
- AGENT: Server CPU: in a server profile (8 humans + 1 bot, 120 Hz, Windows), `RtlQueryPerformanceCounter` / `Instant::now` was the #1 self-time symbol, about 11% of active CPU. The known per-frame callers (Bevy time, the runner, Lightyear `TimerGauge` with the `metrics` feature, ping/pong, UDP receive, `stats.rs`) look too few to explain it. Find the real callers with samply's inverted call tree.

## Bots: design rules to keep

- AGENT: Difficulty is limiting the bot (reaction, horizon, inference, noise), never fudging outcomes. The sim is deterministic and a bot sees everything, so every extra capability is a deliberate budget item.
- AGENT: Inference (predicting an opponent's turn) is the most unfair-feeling lever. Keep it an explicit budget item.
- AGENT: Perception, if added, is defined in grid units, not the camera view. Zooming out must not give bots more.
- AGENT: Every knob is a surface to validate and balance. Decide which are player-facing, dev-only or derived before adding one.

## Bots: ideas not built

- AGENT: Tells (visible wind-up before a move). They conflict with optimal play, so disable them above a difficulty threshold.
- AGENT: Mood layer: a transient state on top of the base personality that decays back (grudges, reactions).
- AGENT: Habit tracking: model one opponent's repeated patterns to bait them. Budget item, not for low tiers.
- AGENT: Coalitions beyond teams: alliances in free for all, coordinated pincers. Needs an anti-dogpile bias so bots do not all target the human.
- AGENT: Chat as templated narration of the planner's intent ("Cutting left."). Bots may lie. Bots stay tagged as bots by name.
- AGENT: Decaying occupancy memory of seen trails, as a difficulty knob.
- AGENT: Account for the bot's own input delay (reaction + ping) in the planner.
- AGENT: Spawn behavior: hunt on respawn, grace window or leave spawn. Must not insta-kill fresh spawns.
- AGENT: FFA target selection: nearest, most dangerous, random or coalition-aware.
- AGENT: Artist bot: take free kills (no detour, no added risk); nested figures at several scales.
- AGENT: Symmetry breaking for mirror matches (identical bots on symmetric spawns can loop forever).
- AGENT: Explicit list of intended degeneracies versus bugs; anti-clump and anti-suicide smoke checks.
- AGENT: Adaptive difficulty from the player's win rate (may feel like rubber-banding).
- AGENT: Persistent bot identity across matches (stats, grudges).
- AGENT: Offline self-play to evolve personality weights.

## Bots: team play

- AGENT: Fortress rounds average 25 s against bots: defence (Hold, Guard) may be weak.
- AGENT: The lab's match runner (`lab match`) and tournaments cannot play a room's zones, so team play is measured only in `crates/lab/tests/fortress.rs`.

## Bots: CPU budget

- AGENT: The load tiers (`[tuning.tiers]`) and the search budget (`verify_top`, `race_top`, `reply_top`) are CPU budgets, yet they sit in the roster's tuning, hashed into every bot's rating id.
- AGENT: Extract them into one budget piece: a cost model per decision and a per-tick budget the server owns (it knows its hardware), separate from what defines a bot.
- AGENT: A single 18 ms bot tick was seen in a fortress run. Cause not looked into.
- AGENT: Open question: a budget that changes with the machine makes the same rated bot play differently across servers. Decide whether ratings should care.

## Hosted server (sidecar), from the code review

Code: `crates/server/src/embedded.rs`, `crates/client-host/src/host.rs`.

- AGENT: Error handler. `embedded.rs` sets `set_error_handler(warn)`, so ECS errors in the hosted server only log and the match runs on in a broken state (the server binary keeps the default). Fix: keep the default handler, detect the bind failure by the port pre-check or `catch_unwind` → `Failed`. Alternative: keep `warn` and show "server degraded" in the menu.
- AGENT: Executor. `SingleThreadedExecutor` is set only on schedules that exist at build time; later ones may keep the multi-threaded executor and compete with the client's task pool. Unverified. Fix: list the schedules' executors after the first `update()` and set the rest. Alternative: build without the `multi_threaded` bevy feature for the server.
- AGENT: Probe reach. The busy-port probe only reaches `127.0.0.1`; a server bound to one LAN IP on the same port is missed, and on Windows `bind(0.0.0.0:p)` can succeed next to it. Fix: document the limit and require our own probe reply after the bind before reporting `Running`. Alternative: probe every local interface and bind exclusively (`SO_EXCLUSIVEADDRUSE`).
- AGENT: LAN exposure. "Host a server" opens an unauthenticated, unencrypted UDP server on all interfaces with no sign in the UI (the bind itself is JH's decision). Fix: show "Visible to your network" and the address next to `Running`. Alternative: a "LAN" toggle, default `127.0.0.1`, `0.0.0.0` only when on.

## Hosted server: next steps

- AGENT: Measure the cost of embedding the server: client binary size, client build time, frame time with the server and bots running. Check that the client's `multi_threaded` and the server's `webtransport` features don't leak into each other.
- AGENT: Server lifetime independent of the client session (it keeps running when the client leaves its game). Today it stops when the client exits.
- AGENT: Tag the hosted server's row "yours" in the local server list.
- AGENT: `CITRONAD_HOST=1` autostart in `just play`, to replace the server window.
- AGENT: Notice to remote players when the host stops (needs a protocol bump). Today they time out after `SESSION_TIMEOUT_SECS`.

## Settings

- AGREED: Consider moving `client.json` persistence to Bevy's official `bevy-settings` crate (TOML file, browser localStorage). The migration must keep the ranked account credentials.

## Tests

- AGENT: `sim_preserves_gameplay_invariants` (`crates/shared/tests/properties.rs`) fails on its saved regression seed at HEAD; suspected geometry slack too tight. Fix it, or skip it in nextest until then.
- AGENT: These tests fail (checked 2026-12-27), likely from `BASE_SPEED` 200 -> 150 (inferred): `space a_trail_blocks_until_its_tail_passes` (bots); lab scenarios `turning_away_escapes`, `the_rim_grinds`, `full_speed_rubber`; tutorial `every_shipped_step`; gates `a_bot_builds_speed_to_run_a_rider_down`, `strong_bots_solve_the_puzzles`; `citronad-scene step::tests::files_are_checked_where_a_runner_would_fail_late` (speed cap assert).

## Brake: follow-ups

Spec: `docs/specs/gameplay/brake.md`.

- AGREED: Bots brake. Their copies of the cruise law (`bots/src/forecast.rs`, `bots/src/grind.rs`) lack the brake term and the minimum-speed floor, and the forecast assumes opponents never brake: read their `Braking`. Needs its own plan.
- AGREED: Tutorial step that teaches the brake.
- AGREED: Lab scenarios with a brake event, so a golden covers a braking rider.
- AGREED: Brake sound (client only, see `docs/to_handle/audio.md`).

## Spectator mode

- AGENT: A true spectator that joins without a rider needs a protocol change (admission without spawning, capacity rules). Decide whether it is wanted.

## Bevy 0.20 / Lightyear 0.31: follow-ups

- AGREED: Direct UDP connect / hello timeout should report `"Incompatible game version"` even when Lightyear's own packet framing changes across versions (e.g. via the Lightyear-independent raw-UDP `probe` in `shared/src/probe.rs` + `server/src/probe.rs` when `SessionHello` times out or before dialing).
- AGREED: Silence the Bevy 0.20 `Tonemapping::None` + `DebandDither::Enabled` warning by adding `DebandDither::Disabled` next to `Tonemapping::None` in `crates/client-render/src/camera.rs` and `crates/client-render/src/preview.rs`.

## Lightcycle model & trail visual coherency

- AGENT: Grinding / rubber yaw speed: `turn_yaw_rate` currently scales with world distance travelled, so yaw easing slows down when rubber pins displacement near zero; consider driving it from nominal speed instead.
- AGENT: Short spawn trails: when `head_fade < 1` (opaque head), warping a trail shorter than `trail_blend_length` right after spawn can slightly slide the spawn origin; pin the first point if needed.
- AGENT: Side-wall lean clamping: cap roll away from nearby walls while grinding so the bike never leans into a wall.
- AGENT: Polish ideas for later: custom rider shader (`Material`), flat blob shadow under the bike (yaw-only, not lean), orientation-based wall brightness contrast (~30% X vs Y), and camera coupling to smoothed visual yaw/roll.
- AGENT: Asset hygiene: trim `lightcycle.glb` vertex count (~11k verts currently) via Blender's `Skin Roundness` / `Wheel Segments` sliders once the silhouette is finalized.

## Spec compliance & follow-ups

- AGREED: Menu keyboard navigation (`docs/specs/menu.md` `NAV-3`..`NAV-19`, `INPUT-1`, `INPUT-2`): menu-wide keyboard focus/selection (currently only `HISTORY` handles Up/Down/Enter/Delete; elsewhere only Q/E tabs + pointer).
- AGREED: Menu text-edit key guard bug (`docs/specs/menu.md` `KEYS-6`): mute (`crates/client-audio/src/lib.rs`) and performance overlay (`crates/client-ui/src/dev/perf.rs`) still act while typing in a menu text field.
- AGREED: Minimum window size (`docs/specs/menu.md` `SIZE-4`): enforce a usable minimum window size on desktop.
- AGREED: Investigate crossing death cause (`docs/specs/gameplay/mechanics.md` `DEATH-6`/`DEATH-7`): a rider stopped at a crossing on another's new trail takes its death cause from start-of-tick contact, which can misattribute as a wall death or credit the wrong rider (`crates/shared/src/physics.rs`, `crates/shared/src/systems/rider.rs`).
- AGREED: Investigate grind source selection (`docs/specs/gameplay/mechanics.md` `GRIND-2`): spec picks nearest obstacle beside the rider while code picks strongest grind source in range (`crates/shared/src/physics.rs`; diverges when wall grind share != 1).
- AGREED: Late turn window baseline (`docs/specs/netcode.md` `TURN-18`/`TURN-22`): late window is measured from the scheduled tick instead of the intended tick (`crates/server/src/turns.rs`).
- AGREED: Turn report delivery (`docs/specs/netcode.md` `TURN-29`/`TURN-32`): turn reports only carry the newest outcome unreliably, so individual turns aren't all reported one-by-one (`crates/server/src/turns.rs`).
- AGREED: Replay auto-recording setting (`docs/specs/replay.md` `REC-1`/`REC-2`): add a player toggle for automatic replay recording (currently always on).
- AGREED: History row metadata (`docs/specs/replay.md` `REC-9`): show replay title and explicit format-compatibility status in History rows (`crates/client-ui/src/menu/replays.rs`).
