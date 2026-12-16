# `lab/` — headless runner for scenarios and bot measurement

Root rules: `../../AGENTS.md`. Usage and metric definitions: `docs/guides/dev.md` § Lab.

## Purpose

Run the game (the real `simulate_players` and `game`'s systems) without a
window or a network, deterministically, and observe it. This is how an agent
"plays" the game: edit a scenario, re-run from tick 0, read the trace and the
PNG. It also measures bots.

## Boundaries

- Depends on `shared/`, `bots/`, `scene/` and `game/`. Never on `server/` or `client/`.
- The lab is a runner of `game`: it observes, it does not define the game.
  Round flow, placements, bot respawns, bot driving and scripts are `game`'s;
  never re-implement here something the server also does. Move it down instead.
- What stays here is a fixture, not a rule: a scripted `respawn` and a rider's
  `respawn_after` decide *when* a rider comes back outside a match; the
  placement is still `game`'s.
- Lab-only by nature: traces, metrics, forced-kill attribution, pattern score,
  tournaments, seeds, TOML file formats.
- Wall clock is allowed only for cost timing, reported apart from the
  deterministic output. `rayon` results must not depend on the thread count.
- The lab runs at 120 Hz only (goldens, `decisions.expected` and the tutorial
  judge exist at 120).

## Commands

`cargo run --release -p citronad-lab -- <command>`; every command has `--help`.

- `<scenario.toml>` — one scenario: JSONL trace, PNG, summary.
- `tournament <suite.toml> --quick` — builds against each other, metric tables per build. `--quick` is the normal way to measure; full seed counts are for a rare final check.
- `tune <file>` — one-parameter-at-a-time sweep of knobs and weights; flags dead knobs.
- `ladder <file>` — degrade a build into difficulty rungs, write a roster file.
- `match <server-config.toml>` — the `perf` tool's `lab` target: matches of a server config's game tables, with BMF and JSON output.
- Tournament, tune and ladder use half the cores unless `--threads N`.
- Feature `timing`: a per-kernel cost table after any command. Feature `tracy`: Tracy zones. `LAB_SERVER_PATH=<threads>`: bots on a thread fan, as on the server.

## Map

- `sim.rs` — the `Lab`: an `App` whose `FixedUpdate` is run by hand, `game`'s sets plus the lab's observing systems.
- `scenario.rs` — scenario files around a `scene::Scene`; `Scenario::from_config` plays a server config's game tables.
- `render.rs` (PNG), `builds.rs` (builds and parameters by name), `matches.rs` (`match`).
- `tournament.rs`, `bench.rs` (a candidate against a pool), `tune.rs`, `ladder.rs`.
- `stats.rs`, `forced.rs` (forced kills), `pattern.rs` (pattern score).
- `decisions.rs` — `DecisionHash` of every bot decision of a run; the refactor oracle.
- `tutorial.rs` — plays a tutorial step with a player script and the step's judge.
- Data: `scenarios/` (+ `*.golden.jsonl`), `puzzles/` (pass/fail bot situations), `suites/`, `tuning/`.

## Tests

- `cargo nextest run -p citronad-lab` (about 20 s): mechanics, golden traces, bot gates (`tests/gates.rs`, `tests/roster.rs`) with loose thresholds.
- `tests/decisions.rs` checks every bot decision against `tests/decisions.expected`.
- An intended change of behaviour re-blesses goldens: `LAB_BLESS=1` or `just bless`
  (add `LAB_BLESS_NO_BUMP=1` when the protocol version did not change; a
  behaviour change of the bots also bumps `bots::PLANNER_VERSION`). Review the golden diff.
- A gate threshold is loosened only with a measured before/after in the commit
  message. The artist gate is statistical: its figures are in the test.

- `tests/sumo.rs` (the lethal edge).
- `tests/fortress.rs`: how bots play for bases, teammate kills included; its
  ignored `fortress_figures` and `fortress_cost` are the measurements (`cargo
  nextest run --release -p citronad-lab --test fortress --run-ignored all
  --no-capture`).

## Pitfalls

- `scenarios/goldens.protocol` must stay LF. A CRLF copy makes the stamp test fail until a re-bless.
- Between rounds a match spends a break, a placement and a one-tick countdown
  (the sim and the bots' clock skip it): a scenario's `until` needs three more
  ticks per round than the sum of the limits.
- Only `Lab::in_room` plays a room's mode tables (teams, zones, walls, rules);
  scenarios, `match` and tournaments play the match rules alone.
- Hash riders by the lab's rider index, never entity bits: they move whenever the world gains a resource.
- Compare variants on the same seeds; chase big differences, not small ones.
- Never leave a run in the background and stop; never take all cores.
