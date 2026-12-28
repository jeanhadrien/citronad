# `lab/` — headless runner for scenarios and bot measurement

Root rules: `../../AGENTS.md`. Usage and metric definitions: `docs/guides/dev.md` § Lab.

This is how an agent "plays" the game: edit a scenario, re-run from tick 0, read
the trace and the PNG. It also measures bots.

## Boundaries

- Never depends on `server/` or `client/`.
- The lab is a runner of `game`: it observes, it does not define the game.
  Round flow, placements, bot respawns, bot driving and scripts are `game`'s;
  never re-implement here something the server also does. Move it down instead.
- What stays here is a fixture, not a rule: a scripted `respawn` and a rider's
  `respawn_after` decide *when* a rider comes back outside a match; the
  placement is still `game`'s.
- `tutorial.rs` is the exception to the lab's own world: it drives the shipped
  script through `game::experience`, as the client does (`tests/tutorial.rs`).
- Lab-only by nature: traces, metrics, forced-kill attribution, pattern score,
  tournaments, seeds, TOML file formats.
- Wall clock is allowed only for cost timing, reported apart from the
  deterministic output. `rayon` results must not depend on the thread count.
- The lab runs at 120 Hz only (goldens, `decisions.expected` and the tutorial's
  solutions exist at 120).

## Commands

`cargo run --release -p citronad-lab -- <command>`; every command has `--help`.

- `<scenario.toml>` — one scenario: JSONL trace, PNG, summary.
- `tournament <suite.toml> --quick` — builds against each other. `--quick` is the normal way to measure; full seed counts are for a rare final check.
- `tune <file>` — one-parameter-at-a-time sweep; flags dead knobs.
- `ladder <file>` — degrade a build into difficulty rungs, write a roster file.
- `match <server-config.toml>` — matches of a server config's game tables; `perf`'s `lab` target.
- Tournament, tune and ladder use half the cores unless `--threads N`.
- Feature `timing`: a per-kernel cost table. Feature `tracy`: Tracy zones. `LAB_SERVER_PATH=<threads>`: bots on a thread fan, as on the server.

## Tests

- `cargo nextest run -p citronad-lab`: mechanics, golden traces, bot gates with loose thresholds.
- `tests/decisions.rs` checks every bot decision against `tests/decisions.expected`: the oracle for refactors.
- An intended change of behaviour re-blesses goldens: `LAB_BLESS=1` or `just bless`
  (add `LAB_BLESS_NO_BUMP=1` when the protocol version did not change; a
  behaviour change of the bots also bumps `bots::PLANNER_VERSION`). Review the golden diff.
- A gate threshold is loosened only with a measured before/after in the commit
  message. The artist gate is statistical: its figures are in the test.
- `tests/fortress.rs` has the measurements as ignored tests: `cargo nextest run
  --release -p citronad-lab --test fortress --run-ignored all --no-capture`.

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
