# `bots/` — the bot brain

Root rules: `../../AGENTS.md`. Open bot ideas: `../../TODO.md`.

## Purpose

Decide a bot's steering input from a read-only `WorldSnapshot`. One planner
serves every bot, whoever runs it.

## Boundaries

- Depends on `shared/` only. No runner types, no env, no logging: what a
  runner should log comes back as a value (`GridNote` through `Memory::take_note`).
- Deterministic: no `rand`, no wall clock (a runner may pass its own clock in
  `Run::clock`, for cost figures only), no unsorted `HashMap` iteration that
  affects a decision. Callers supply seeds. Decisions never depend on the
  thread count (`Run::fan`; rayon stays out of this crate).
- Bots act only through ordinary `PlayerInput`s. Never touch physics or sim state.
- Bots never tell people from bots.
- A teammate (`RiderSnapshot::allied`) is never an opponent: not a target, a
  cut-off victim or an engagement pull, and what it reaches first counts as the
  bot's. Its trail and predicted line stay obstacles, and a line that cuts it
  off is penalised (`[tuning.team]`), survival first. A teammate nearby is no
  fight for the level of detail either.
- A zone means only what the room's rules make of it (`zones::ZoneRole`,
  derived by `game`), never the mode's name. A lethal edge is a wall standing
  where it will be, for rays, rollouts, floods, the race and the strategic map.
  A `base` (team-owned) makes the team play for it (below). `destination` is
  carried, unused.

## Model

- **Difficulty = budget** (`config::BotKnobs`: reaction, horizon, variety,
  noise). A weak bot misjudges distances and room; it never acts at random.
- **Personality = weight vector** (`objective::Weights`) over named terms.
  A new measurement is one field in `Terms`, one in `Weights`, one line in the
  planner.
- **Intent sits between the brain and the planner.** One goal (`intent::Goal`)
  steers at a time: the coach's role, else the bot's own want (Draw for a
  build with style, else Fight). A goal change is news. The planner asks its
  guide for extra maneuvers and ratings and never looks at the goal's
  internals. Survival stays in the planner and comes first.
- **Teams with bases** are coached (`coach`): one set of orders per room gives
  each bot Hold, Guard or Breach, which then steers it. Teammates without a
  brain are counted by where they are, never ordered. A zone goal drops the
  fight terms (a guard keeps pressure on its intruder) and pulls towards a disc
  along the room grid, only among lines good enough for survival. An attack on
  a base, and a guard's intruder, hold until the opponent is past a wider
  radius than the one that raised them (`alarm`, `alarm_clear`), so roles do
  not flap. A zone goal never plans at Reflex unless the runner's cap says so.
  Without bases nothing of this runs.
- **A bot = `BotBuild`.** Rosters are TOML files: one `[tuning]` (the
  planner's global constants, every key required) shared by their `[[build]]`s.
- **Durations are seconds in files**; `Brain::new` converts them to ticks once
  (`tuning::DURATIONS`), so bots keep real-time behaviour at any tick rate.
  Counts, weights and distances are not durations.
- A tuned number of the planner lives in `Tuning`, never as a `const`. Consts
  are for structure only (grid and buffer sizes, `MAX_TURNS`, the reply set).
- The physics a bot models is the room's (`world.physics`), its grid follows
  `world.arena`. Never read `shared::constants` for them.

## Map

- `drive.rs` — one tick of decisions for a set of brains; the runners' entry point (through `game::bot`).
- `intent.rs` — the goals and phases, the pick, each goal's guide (cut point, target choice, figure, place to reach).
- `coach.rs` — the team roles in rooms with bases.
- `planner.rs`, `plan.rs` — candidates, scoring, the pick; maneuvers and the plan being followed.
- `objective.rs` — terms, weights. `config.rs` — knobs, personalities, the difficulty curve. `spec.rs` — a build in file vocabulary. `tuning.rs` — `[tuning]`. `roster.rs` — roster files, `builtin`.
- `atlas.rs` — the tick's read-only index: segments, rider facts, room grid.
- `strategy.rs` — the slower strategic map: territory, chokepoints, seals.
- `news.rs` — replan only when the world shows something new. `attention.rs` — detail level of a look (Reflex, Tactical, Full). `schedule.rs` — cadence and `Tier`.
- `space.rs` — the bot grid and the flood fill. `race.rs` — who reaches which territory first. `grind.rs` — grind speed. `forecast.rs` — best candidates checked with the real physics. `noise.rs` — seeded misjudgment. `style.rs` — the artist's figure. `world.rs` — the snapshot. `zones.rs` — zones in the snapshot, the lethal edge's geometry.
- `kernel.rs` — timers and work counters, empty unless feature `timing`; feature `tracy` opens zones. `tracy-client`/`tracy-client-sys` are pinned to the Tracy GUI they speak to (0.15.0).
- `lib.rs` — `PLANNER_VERSION`.

## Known limits (do not rediscover)

- The strategic map is stale by up to its cadence and sees cells, not lines.
  Cut points exist in about 3% of the looks, so kill intent changed little.
- Kills between evading riders are rare and bots never grow careless over a
  round: equal bots stall until the time limit (accepted).
- Arena size: a flood and a look do not grow with the arena; the per-tick room
  grid (the walls grid is cloned every tick) and the strategic map do. Both are
  cheap below 12000 units a side (`crates/lab/suites/arena-sizes.toml`); a
  dirty-cell reset would flatten the clone, not needed so far. Past
  `GRID_CELLS_CEILING` the cells grow coarser. Very large arenas may need more
  flood budget (`race_max_secs`, `strategy.max_secs`): quality, not correctness.
- The rollout radius assumes the 3x speed cap. `rollout_stepped` is the
  costliest knob in a crowded room: ghosts are cheap but never die or slow, so
  a bot can misjudge a crossing a stepped rider would have blocked.
- `[tuning.levels] fight_range` is large (700) because the `hunt` gate needs the
  hunter at Full from that far.
- At 5+ riders the `Tier` cuts horizon and variety of every build below
  `top_variety`; the ladder was measured at full detail. Top builds pay full
  price at 32 riders (the load valve is their only brake).
- `fill` and `hug` set the round length: a low `fill` leaves bots timid and most
  rounds end on the time limit. More `fill` ends rounds sooner, but through
  own-trail deaths, not kills.
- Not done: seeded reaction jitter and per-news misjudgment noise.

## Test and measure

- `cargo nextest run -p citronad-bots` for unit logic.
- Behaviour is measured in the lab, not asserted here: `lab tournament <suite> --quick`
  and the gates in `crates/lab/tests/gates.rs`. See `../lab/AGENTS.md`.
- Change a weight or constant for a measured reason, check the figure it should
  move, and stop after three attempts without a clear gain.
- Rating ids hash a build's knobs, weights and its roster's `[tuning]` plus
  `PLANNER_VERSION`: changing any of them makes a new rated bot.
- A refactor that keeps every decision leaves `crates/lab/tests/decisions.expected`
  unchanged. A behaviour change bumps `PLANNER_VERSION` and re-blesses it.
- A key added to `[tuning]` at the value it had as a constant goes in
  `config::LEGACY_KEYS`, so it stays out of the hash and no rated bot is renamed.
