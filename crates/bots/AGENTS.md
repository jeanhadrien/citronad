# `bots/` — the bot brain

Decides a bot's steering from a read-only `WorldSnapshot`; one planner serves
every bot. Root rules: `../../AGENTS.md`. Open ideas: `../../TODO.md`.

## Boundaries

- Depends on `shared/` only. No runner types, no env, no logging: what a runner
  should log comes back as a value (`GridNote` through `Memory::take_note`).
- Deterministic: no `rand`, no wall clock (a runner may pass its own clock in
  `Run::clock`, for cost figures only), no unsorted `HashMap` iteration that
  affects a decision. Callers supply seeds. Decisions never depend on the thread
  count (`Run::fan`; rayon stays out of this crate).
- Bots act only through ordinary `PlayerInput`s. Never touch physics or sim state.
- Bots never tell people from bots.
- A teammate (`RiderSnapshot::allied`) is never an opponent: not a target, a
  cut-off victim or an engagement pull, and what it reaches first counts as the
  bot's. Its trail and predicted line stay obstacles, and a line that cuts it off
  is penalised (`[tuning.team]`), survival first. A teammate nearby is no fight
  for the level of detail either.
- A zone means only what the room's rules make of it (`zones::ZoneRole`, derived
  by `game`), never the mode's name. A lethal edge is a wall standing where it
  will be, for rays, rollouts, floods, the race and the strategic map.
  `destination` is carried, unused.

## Model

- **Difficulty = budget** (`config::BotKnobs`). A weak bot misjudges distances
  and room; it never acts at random.
- **Personality = weight vector** (`objective::Weights`) over named terms. A new
  measurement is one field in `Terms`, one in `Weights`, one line in the planner.
- **One goal steers at a time** (`intent::Goal`): the coach's role, else the
  bot's own want (Draw for a build with style, else Fight). The planner asks its
  guide for extra maneuvers and ratings and never looks at the goal's internals.
  Survival stays in the planner and comes first.
- **Teams with bases** are coached (`coach`). Teammates without a brain are
  counted by where they are, never ordered. A zone goal drops the fight terms (a
  guard keeps pressure on its intruder) and pulls towards a disc, only among
  lines good enough for survival. Alarms clear at a wider radius than the one
  that raised them, so roles do not flap. A zone goal plans at Reflex only if
  the runner's cap says so.
- **Durations are seconds in roster files**; `Brain::new` converts them to ticks
  once, so bots keep real-time behaviour at any tick rate.
- A tuned number of the planner lives in `Tuning`, never as a `const`. Consts are
  for structure only (grid and buffer sizes, `MAX_TURNS`, the reply set).
- The physics a bot models is the room's (`world.physics`), its grid follows
  `world.arena`. Never read `shared::constants` for them.

## Known limits (do not rediscover)

- The strategic map is stale by up to its cadence and sees cells, not lines. Cut
  points exist in about 3% of the looks, so kill intent changed little.
- Kills between evading riders are rare and bots never grow careless over a
  round: equal bots stall until the time limit (accepted).
- Arena size: a flood and a look do not grow with the arena; the per-tick room
  grid (the walls grid is cloned every tick) and the strategic map do. Both are
  cheap below 12000 units a side (`crates/lab/suites/arena-sizes.toml`); a
  dirty-cell reset would flatten the clone, not needed so far. Past
  `GRID_CELLS_CEILING` the cells grow coarser. Very large arenas may need more
  flood budget (`race_max_secs`, `strategy.max_secs`): quality, not correctness.
- The rollout radius (`room.rollout_reach_per_sec`) is sized for the default 3x
  speed cap, not read from the room's.
- `room.rollout_stepped` is the costliest knob in a crowded room: ghosts are
  cheap but never die or slow, so a bot can misjudge a crossing a stepped rider
  would have blocked.
- `[tuning.levels] fight_range` is large because the `hunt` gate needs the
  hunter at Full from that far.
- From `t1_riders` alive, the `Tier` cuts horizon and variety of every build
  below `top_variety` (and of artists); the ladder was measured at full detail.
  Top builds pay full price at 32 riders (the load valve is their only brake).
- `fill` and `hug` set the round length: a low `fill` leaves bots timid and most
  rounds end on the time limit. More `fill` ends rounds sooner, but through
  own-trail deaths, not kills.
- Not done: seeded reaction jitter and per-news misjudgment noise.

## Test and measure

- Behaviour is measured in the lab, not asserted here: `lab tournament <suite>
  --quick` and `crates/lab/tests/gates.rs`. See `../lab/AGENTS.md`.
- Change a weight or constant for a measured reason, check the figure it should
  move, and stop after three attempts without a clear gain.
- Rating ids hash a build's personality, weights, knobs, its roster's `[tuning]`
  and `PLANNER_VERSION`: changing any of them makes a new rated bot.
- A refactor that keeps every decision leaves `crates/lab/tests/decisions.expected`
  unchanged. A behaviour change bumps `PLANNER_VERSION` and re-blesses it.
- A key added to `[tuning]` at the value it had as a constant goes in
  `config::LEGACY_KEYS`, so it stays out of the hash and no rated bot is renamed.
