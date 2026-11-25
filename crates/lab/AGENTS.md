# `lab/` — headless runner for scenarios and bot measurement

Root rules: `../../AGENTS.md`. Usage and metric definitions: `docs/guides/dev.md` § Lab.

## Purpose

Run the game (the real `simulate_players` and `game`'s systems) without a window
or a network, deterministically, and observe it. This is how an agent "plays" the game: edit a scenario, re-run
from tick 0, read the trace and the PNG. It also measures bots.

## Boundaries

- Depends on `shared/`, `bots/`, `scene/` and `game/`. Never on `server/` or `client/`.
- The lab is a runner of `game`; it observes, it does not define the game. Never
  re-implement here something the server also does (round flow, rider reset,
  spawn inputs, bot driving): call `game`, or move the logic down to `game/` /
  `shared/` / `bots/`. Matches already do: the round flow, the round-start
  placements and the bots' respawns are `game::round` and
  `game::bot::respawn_bots`, so a seeded `lab match` and a seeded server match
  draw their spots alike (`game::draws`, unchanged). The bots are driven by
  `game::bot::add_drive` (`bot_brain_input`), the server's code: the lab only
  inserts `BotValve::off()` (the valve's cap reads wall-clock cost), `BotPin`
  (a scenario's `tier`), `BotLooks` (the record it hashes and times) and, for
  `LAB_SERVER_PATH`, a `BotFan`. Scripted riders are `game::script`'s (the
  tutorial's script player: a `Script` per rider, one action per tick from
  placement on the bots' `DriveTick`, in `Input` before `BotDrive`); the lab
  only puts a `Script` on its riders. What stays here is a fixture, not a rule
  of the game: a scripted `respawn` action and a rider's `respawn_after` ("this
  rider comes back at tick N / N ticks after a death", outside a match, where
  the game has no respawn rule and no per-rider delay; in a match the rules'
  delay and `game` place everybody). The lab only decides *when*; the placement
  is `game`'s: `game::bot::place_bot` for a bot, `game::respawn::place_human`
  for a scripted stand-in (a rider whose script respawns is `Human` +
  `JoinOrder`, as a person asking), both drawing the spot (and a bot's new
  brain) from the seeded `Draws`, as a match does.
- Lab-only by nature and staying here: traces, metrics, forced-kill
  attribution, pattern score, tournaments, seeds, TOML file formats.
- Wall clock is allowed only for the decision-cost timing (`game`'s `BotLooks` clock and `BotTickCost`) and the
  `simulate_players` time of `Lab::sim_nanos` (from the end of `lab_looks` to the start of `lab_observe`), reported apart from the
  deterministic output. `rayon` results must not depend on the thread count.

## Commands (prefix with `cargo run --release -p tron-zero-lab --`)

- `<scenario.toml> [--seed N] [--png P] [--frames DIR] [--events P]` — one scenario: JSONL trace, PNG, summary.
- `tournament <suite.toml> --quick` — builds against each other, metric tables per build. `--quick` is the normal way to measure; full seed counts are for a rare final check.
- `tune <file>` — one-parameter-at-a-time sweep of knobs and weights by name; flags dead knobs.
- `ladder <file>` — degrade a build into difficulty rungs, write a roster file.
- `match <server-config.toml> [--humans R] [--idle N] [--matches X] [--seed S] [--threads T] [--bmf P] [--json P]` — the `perf` tool's `lab` target (`matches.rs`): X matches of the config's game tables (match k with seed S + k), its roster's bots plus the room's humans played by stand-ins (each build of roster file R, or N idle riders; they count as humans for the rules, `Lab::with_humans`, so `end_without_humans` ends a round as on the server; with no stand-in the rule is dropped), the bots on the server path with T threads; writes the per-tick bot time (whole `drive_with`) and `simulate_players` time as BMF, and the counts and decision hash as JSON. Built with `--features timing`, the BMF also has `kernel/<name>` (each timer's total and calls, each work counter's total).
- Every command has `--help`. Tournament, tune and ladder use half the cores unless `--threads N`.

## Map

- The lab runs at the compiled 120 Hz only (goldens, `decisions.expected` and the tutorial judge exist at 120); it has no `tick_hz` scenario key (the plan's optional item was not done). `Brain::new` gets `TICK_HZ`.
- `sim.rs` (the `Lab`: an `App` whose `FixedUpdate` is run by hand, `World::run_schedule` once per `step`, on the single-threaded executor and with no `App::update`: no frame, plugin or time to pay for; `game::configure_sets`' sets, `shared::simulate_players` in `Simulate`; with a `[match]` also `round::add_match_systems` and `respawn_bots`, a seeded `game::Draws`, `MatchState::in_round` (round 1 is the scene's tick-0 placement) with `intermission = 0`. The lab's own state is the `LabState` resource and its exclusive systems: `lab_respawns` (the fixture's respawns) and `lab_pre_tick` (the pre-tick state) in `Input` before `game`'s `BotDrive` (where `game::script` plays the scripts too), `lab_looks` (the tick's `BotLooks`: decision hash, looks per level, per-rider counts and times, then the `simulate_players` clock) in `Input` after it, `lab_observe` (the trace, from the state right after `simulate_players`, before the match retires anybody) in `Observe`, `lab_flow` (`MatchEvent`s into `RoundStart`/`RoundEnd`, `rounds()`, `done`) in `Break`. A bot respawned by `game` shows as a `Respawn` event; stand-in humans (`with_humans`) are `Human` + `JoinOrder` instead of `Seated`. Riders are `Seated` (with a `BotBrain` when bots), except a script-respawning stand-in, which is `Human`. The match retires survivors when a round ends and places everybody on the next tick, so rounds are two ticks apart and a scenario's `until` needs one more tick per round than the sum of the limits), `scenario.rs` (lab keys around a `scene::Scene`: `until`, `arena = [w, h]` (any size, not square), `[physics]` (a `shared::SimParams` table, unknown keys refused, the defaults when absent: the room's physics for the sim and the bots), `seed`, `[match]`, `tier`, per rider `respawn_after`; `Scenario::from_config(&scene::room::GameConfig, builds, seed, until)` plays a server config's game tables: its arena, physics and rules at 120 Hz with `needs_human: false`, one bot rider per build on a safe spawn; `tests/server_config.rs` loads every shipped server config, read as a file, never through the server crate), `render.rs` (PNG), `builds.rs` (resolving builds and parameters by name, for suites, tune and ladder files; the build format is `bots::spec`).
- `tournament.rs`, `bench.rs` (a candidate against a pool), `tune.rs`, `ladder.rs`.
- `stats.rs`, `forced.rs` (forced kills), `pattern.rs` (pattern score).
- `decisions.rs` — `DecisionHash`, a hash of every bot decision of a run (a report's target rider is hashed by the lab's rider index, not the entity bits, which move whenever the world gains a resource); a tournament report carries one per setup, and `tests/decisions.rs` checks them against `tests/decisions.expected` (the oracle for refactors that must keep the bots exact; `LAB_BLESS=1`, or `just bless`, re-blesses it, with a `bots::PLANNER_VERSION` bump when behaviour changed).
- `tutorial.rs` — plays a tutorial step with a player script and the step's `scene::step::Judge`, placed with `scene::step::SEED` (`tests/tutorial.rs`: every shipped step passes with its solution, not idle or with its `must_fail` scripts; the scene fixtures replay identically, with the same expectations as the server's tests). Starts come from `scene::Scene::place`, seeds from `scene::{rider_seed, brain_seed}`.
- A tournament report also has, per build and setup, the cadence looks and the share of them in a world with no news (`Decision::quiet`).
- Built with `--features tracy`: a Tracy zone per bot kernel (`bots/tracy`) and a frame mark per tick, a Tracy client started by `main` (`just profile <bench> --only lab --with tracy`).
- Built with `--features timing`, any command also prints a per-kernel table to stderr after the run (`bots::kernel`: atlas, evaluate, flood, race, rollout and its steps, with work counters; totals over all threads, inclusive; timing only, never in a normal build). Note the per-look and per-tick figures time `look.act()` only: the world snapshot and the atlas of a tick are built before it and are not in them.
- `LAB_SERVER_PATH=<threads>` (or `Lab::with_server_path`): the looks run on a `game::bot::BotFan` of that many rayon threads (none for 0 or 1: looks in order), as the server's, and the per-tick time is the whole of `bot_brain_input` (`BotTickCost`: snapshot, atlas, looks, the record), not the sum of the looks (the default; the figures above time `look.act()` only). Same decisions whatever the threads (`tests/server_path.rs`); use `--threads 1` so games do not compete. Per-look time is per thread there.
- A tournament report also has the bot cost per setup (per look and per tick: mean, p99, p99.9, worst), the looks per detail level (skip, reflex, tactical, full) and, for last-standing setups, the deaths after the round heat is full. Wall-clock parts are timing only.
- Data: `scenarios/` (+ `*.golden.jsonl`), `puzzles/` (pass/fail bot situations), `suites/` (`arena-sizes.toml`: 8 bots in 1000, 3000 x 2000, 6000 and 12000 arenas, `--quick` = 2 seeds; read the round lengths and the per-tick cost next to them), `tuning/`.

## Tests

- `cargo nextest run -p tron-zero-lab` (about 20 s): mechanics, golden traces, and the bot gates (`tests/gates.rs`, `tests/roster.rs`) with loose thresholds.
- `scenarios/goldens.protocol` is stamped at protocol version 23 (exact contacts, the converging rubber approach, f64 geometry; the scenarios re-authored for the retuned physics: 200 u/s, flat grind within 10 u); `small_arena.toml` is the golden of a non-square 800 x 600 arena. A `Lab` has `params()` (the scenario's `[physics]`, else the defaults), which the stats and the PNG read; `tests/arena.rs` plays bots in 6000 x 3000, 12000 and small or wide arenas and reads a scenario's `[physics]`.
- An intended change of behaviour re-blesses goldens: `LAB_BLESS=1` (add `LAB_BLESS_NO_BUMP=1` when the protocol version did not change). Review the golden diff.
- The artist gate (`tests/gates.rs`) is a statistical one: its own-death rate went from 0.200 to 0.229 per match over 60 seeds when matches moved onto `game`'s draws (48 and 55 deaths, the same bot), so it sits at 0.3; the numbers are in the test.
- A gate threshold is loosened only with a measured before/after in the commit message.

## Pitfalls

- `scenarios/goldens.protocol` must stay LF. On Windows a CRLF copy makes the stamp test fail until a re-bless.
- Compare variants on the same seeds; chase big differences, not small ones.
- Never leave a run in the background and stop; never take all cores.
