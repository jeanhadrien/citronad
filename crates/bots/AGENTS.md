# `bots/` — the bot brain

Root rules: `../../AGENTS.md`. Open bot ideas: `../../TODO.md`.

## Purpose

Decide a bot's steering input from a read-only `WorldSnapshot`. One planner
serves every bot. Used by the server (real games) and the lab (measurement).

## Boundaries

- Depends on `shared/` only. It never knows which runner calls it: no server
  or lab types, no env, no logging of game events.
- Deterministic: no `rand`, no wall clock, no unsorted `HashMap` iteration that
  affects a decision. Callers supply seeds.
- Bots act only through ordinary `PlayerInput`s. Never touch physics or sim state.
- Bot logic that both runners need goes here (for example `drive`), not copied
  into `server/` and `lab/`.

## Model

- **Difficulty = budget** (`config::BotKnobs`): reaction, horizon, variety, noise.
  A weak bot misjudges distances and room; it never acts at random.
- **Personality = weight vector** (`objective::Weights`) over named terms.
  A new goal is one field in `Terms`, one in `Weights`, one line in the planner.
- **A bot = `BotBuild`** (name, personality, knobs, weights, tuning). Rosters
  are TOML files: one `[tuning]` (`tuning::Tuning`, the planner's global
  constants, every key required) shared by their `[[build]]`s;
  `rosters/default.toml` is the game's roster, embedded by `roster::builtin`
  (one medium bot, four hard bots of different personalities, the artist
  Escher). `rosters/ladder.toml` is the generated five-rung difficulty ladder.
- **Durations are seconds in files.** Every tick-denominated `[tuning]` key and
  knob is written in seconds (`reaction_secs`, `horizon_secs`, `race_horizon_secs`,
  `cadence_secs`, `max_stale_secs`, `rollout_reach_per_sec`, ...; the full
  table is `tuning::DURATIONS`). `Brain::new(build, seed, slot, hz)` converts
  them once, `(secs * hz).round()` (at least 1 where 0 would stall), into the
  `#[serde(skip)]` tick fields beside them (`race_horizon`, `cadence`,
  `reaction_ticks`, ...), which is what the planner reads, so its hot loops
  are unchanged and bots keep their real-time behaviour at any tick rate.
  Counts, weights and distances are not durations. The old tick keys are
  refused with a message naming the new key. Values exact at 120 Hz: a
  file written for the old ticks is `ticks / 120` s. Rating ids hash the
  tuning converted at `tuning::REFERENCE_HZ` (120) back to the old key names
  and tick values, so ids did not change with the rename and do not depend on
  the session's rate.
- A tuned number of the planner lives in `Tuning`, never as a `const`. Consts
  stay for structure only: grid and buffer sizes, `MAX_TURNS`, the reply set,
  the artist's cycles, and the lab's authoring curve and personality presets.

## Map

- `planner.rs` — candidates (short maneuvers), scoring, fight terms, the pick. Perception: `foes` keeps the riders within `[tuning.search] perception_range` units, the `perception_foes` nearest (at most `MAX_RACERS - 1`); only they enter engagement, the race and the target choice. Trails are all considered (atlas queries) whatever riders are perceived. `plan.rs` — maneuvers and the plan being followed. Candidates meet the minimum turn interval (`Maneuver::spaced` with the snapshot's `cooldown` and `interval`): reversal gaps are ticks beyond the interval, a pushed candidate is dropped when it leaves the horizon or repeats another, and an aimed lane maneuver that would need a push is dropped.
- `objective.rs` — `Terms`, `Weights`, round heat. `config.rs` — knobs, personalities, the `difficulty = N` authoring curve.
- `atlas.rs` — the tick atlas, built once per tick in `drive` before any look and read-only: a segment index (row and column buckets of cardinal segments plus an always-scan list; a ray gathers one bucket and calls the unchanged `shared::physics::nearest`, exact because `nearest` is a `min`), per-rider facts (straight-ahead clear distance, speed band, newest corner), the room grid (`Space`, followed tick to tick: `Atlas::remember` reads the runner's `Memory`, one per room, whose `space::Rooms` keeps per rider the cells its trail visited with the odometer it left each one at, and only rides the new trail; a trail it cannot follow (a new life, a jump) is laid again, and every trail after a gap of more than `MAX_FOLLOW_GAP` ticks between two updates (no bot looked), within which no rider rides a trail's length; equal to `Space::build` up to one tick of rounding, `space::tests::the_followed_grid_is_the_grid_built_from_nothing`) and `gather_box` (the segments near a box: grind strips, culled rollouts).
- `strategy.rs` — the strategic map, built in `drive` on a slower cadence (`[tuning.strategy] cadence_secs`, and whenever the riders alive change; `cadence_secs = 0` switches it off), held by every brain through an `Arc` and read through `Atlas::strategy`. On the coarse grid: an arrival field for all riders at once (who reaches each cell first, territory per rider), the chokepoints (articulation points of the cells that stay shut for good, `block_secs`) with the part each closing cuts off, the chambers between them, and per rider its seals (chokepoints that would leave it at most `seal_max` cells). The planner reads two far-field terms from it, weights `waypoint` and `domain` (0 switches each off): `waypoint` is kill intent (progress towards the nearest chokepoint that cuts a perceived foe off, one the bot reaches first and that lies between them), `domain` the share of the cells around a line's end that the bot reaches first. Both join the score only among the eligible lines, like the fight terms. The per-candidate race is the local fight: only the `race_foes` nearest foes (`[tuning.search]`) run in it.
- `news.rs` — replan on news: `Seen`, what the last plan saw (watched riders' newest corner and speed band, the bot's own predicted track, the figure's next turn, tier, heat band, age); `Seen::news` says whether the world shows anything new since, and `Brain::act` keeps its plan at a cadence look in a quiet world (a due turn that fails `survives` still plans). Never quiet: plan not made in open space (`Mode::Explore`), a fighting bot with a rider within the radius, an obstacle closer than `calm_secs` ahead, plan older than `max_stale_secs` or not vouching (`horizon_share`) for the next look, an artist near its planned turn (`turn_watch_secs`). Thresholds in `[tuning.replan]` (`max_stale_secs <= reaction_secs` turns it off for a build). `Decision::cadence`/`quiet` report it to the lab.
- `attention.rs` — detail levels of a look that plans anew, picked from the atlas, cheapest first: **Reflex** (open space, nothing to meet: the incumbent line, or the artist's next figure turn, measured with one small flood and verified by one rollout; if it is not plainly open and safe the look becomes Full), **Tactical** (riders near, no fight: the usual candidates at `tactical_variety`, no territory race), **Full** (a fighting build with a rider within `fight_range`, the first look, a Reflex that failed, a due turn that fails `survives`). A build below `full_variety` tops out at Tactical. Thresholds in `[tuning.levels]`. Bots never tell people from bots: a look is cheap because nobody is near, whoever rides.
- `space.rs` — `Grid { cell, nx, ny, origin }`, the bots' grid over the arena (`Grid::for_arena(world.arena)`: `ceil(side / 20)` cells per axis, rounded up to a multiple of `COARSE` (2) and at least two coarse cells, centred on the origin; `Grid::DEFAULT` is the 76 x 56 grid of 1500 x 1100, so decisions at the default arena do not move), and the timed flood fill of reachable room over it. Every cell index, line, neighbour walk (`xy`, `coarse_xy`: a multiply, not a divide), race `coarse_of`/`around`, strategy cell position and atlas bucket takes the grid; `Space` carries it. `Memory` owns the grid (made again only when the arena size changes, `Rooms` laid anew), the thread-locals (walls memo, strategy `Work`) and the scratch buffers (`Scratch::fit`, `RaceScratch::fit`) resize when their cell count differs, once per geometry. Guards: a non-finite size gives the smallest grid, and a grid past `GRID_CELLS_CEILING` (2^24 fine cells) grows its cell side until it fits; both come back as a `GridNote` through `Memory::take_note` (this crate does not log; the server does). `Room::hug` is the share of the laid path's own cells that run beside a wall or a trail (the path's cells and the foes' future lines never count), the base of the `fill` term (`cramped * hug`). The foes' future lines are laid once per look (`Space::lay_foes`, `Foes::Laid`), not once per candidate. `race.rs` — who reaches which territory first. `grind.rs` — speed earned beside trails and walls.
- `lib.rs` — `PLANNER_VERSION`: bump it with every behaviour change (it is part of every rating id). `schedule.rs` also holds `Level`, the per-look detail level the lab counts (`Decision::level`: `Skip` for a cadence look that kept its plan, else the attention level: `Reflex`, `Tactical`, `Full`).
- `forecast.rs` — the best candidates verified with the real physics (`step_riders_sensing`), each stepped rider over the obstacles in its own box (a bound from the physics' speed limits: statics once per rollout, the stepped riders' trail legs every step), so results equal the uncut ones. Trail legs that cannot change during the rollout (old enough, far enough from the tail) are sensed once (`split`); only the rest are rebuilt each step. Only the `[tuning.room] rollout_stepped` nearest neighbours are stepped; the others are ghosts riding straight on (no grinding, turning, dying), their trails still growing and retreating. `kernel.rs` — `Timer` and work counters, empty unless the `timing` feature is on (the lab, built with `--features timing`, then prints a per-kernel table to stderr after any command and `lab match` writes `totals()` as BMF; the server never forwards it); with the `tracy` feature (lab and server forward it as theirs) the same `Timer` also opens a Tracy zone per kernel, the per-step kernels and work counters excepted; `tracy-client` / `tracy-client-sys` are pinned in `Cargo.toml` to the Tracy GUI release they speak to (0.14.0); never a clock in a normal build. `style.rs` — the artist's figure.
- `spec.rs` — `BuildSpec`, a build in file vocabulary (personality, difficulty preset, knob and weight overrides by name), and `merged`.
- `drive.rs` — one tick of decisions for a set of brains. Seats look in slot order; the runner owns the room's `atlas::Memory` and passes it to every call. `drive` (sequential, `decide` closure) and `drive_with` (the server's and the lab's, through `game::bot`: `Run { pin, cap, fan, clock }`, `observe` after each look, `Outcome`). `Run::clock` is the runner's monotonic nanosecond clock (this crate holds none): when set, each look's `act` time lands in `Look::nanos`, for cost figures only. `Run::cap` is the load valve, a runner input: the highest level a cadence look may plan at (danger, a due turn that fails `survives` or a Reflex that fails its checks, is never capped). `Run::fan` (`Fan`, `Job`) lets a runner run the looks on threads (rayon stays out of this crate); a look reads the atlas and its own brain only, so decisions do not depend on the thread count (`lab/tests/server_path.rs`). Work budget (`[tuning.budget]`, `units = 0` = off): a look is charged the cost of the level its bot last planned at; over budget, cadence looks wait at most `max_defer_secs` (2 ticks at 120 Hz) (`Brain::owed`), a look with a due turn or already held twice never waits. `schedule.rs` — decision cadence and level-of-detail `Tier` (thresholds and limits in `tuning.rs`; a build whose variety reaches `[tuning.tiers] top_variety` (3: Atlas, Apex; not the artist) is always at the `full` tier whatever the load, a pinned tier still wins). `noise.rs` — seeded misjudgment. `world.rs` — the snapshot: it carries `physics: TickParams` (the arena's `SimParams` at the sim's tick length; `tick` is the tick number) and `arena: ArenaSize`, read by the builder from the Arena. Every module that models the physics reads `world.physics` (`base_step` replaces the old `STEP`, `Space` keeps its `cell_ticks`, `Rooms::update` takes the params for the trail cap and the follow gap, `forecast::reach_bound` uses `max_grind`); `WorldSnapshot::new` keeps the defaults, `with_params` sets them. The grid follows `world.arena` (`space::Grid`).

## Known limits (do not rediscover)

- The strategic map is stale by up to `cadence_secs` and sees cells, not lines: cut points exist in about 3% of the looks of a bot with the map (room geometry rarely has a chokepoint the bot owns), so the kill intent changed little: rounds still end through round heat.
- Grids follow `world.arena` (`space::Grid`, any size, non-square). Measured (lab, 8 bots, one thread, `--features timing`; `crates/lab/suites/arena-sizes.toml`): the room grid costs per tick (`Room`, one `Rooms::update`: the walls grid is cloned every tick) 2.6 us at 1000, 5 us at 2000, 6 us at 3000 x 2000, 27 us at 6000, 117 us at 12000, 750 us at 24000 (about 6% of a 120 Hz tick); a strategic map build 28 / 88 / 123 / 613 / 2300 / 8800 us (every `cadence_secs` = 0.25 s); a flood (2.1-2.5 us) and a look do not grow with the arena. Peak working set of the run: 13 / 15 / 17 / 29 / 44 / 92 MB, a slope of 44-55 B per fine cell (`BYTES_PER_CELL` = 45, the figure the server logs and the workbench shows). Past `GRID_CELLS_CEILING` (2^24 fine cells, a side of about 82 000 units) the cell side doubles until the grid fits (`GridNote::Coarsened`): the bots are coarser there, nothing else changes. Replacing the per-tick clone with a dirty-cell reset would flatten the `Room` term; not done, the measured cost does not call for it below 12000. `[tuning.search] race_max_secs` (2048 ticks at 120 Hz) and `[tuning.strategy] max_secs` (1024 ticks) bound the floods: a very large arena may need more, otherwise cells far from every rider are nobody's (quality, not correctness). A culled rollout equals an uncut one at 720 u/s, 4x and wall grind 1.5 (`forecast` test).
- Between evading riders kills are rare; rounds end mostly through the round
  heat making bots careless. A server-driven steering is the intended replacement.
- The rollout radius (`rollout_reach_per_sec`, units per second, 1080: above the 900 u/s cap, 3x the base speed) assumes 3x speed, the cap. `rollout_stepped` (2) is the costliest knob of a look in a crowded room: each stepped rider costs physics, a ghost almost nothing, but a ghost never dies or slows, so a bot can mistake a crossing a stepped rider would have blocked (strength unchanged within `--quick` noise at 2 against all).
- `[tuning.search] race_horizon_secs` (400 ticks at 120 Hz) ends the territory race: cells nobody reaches sooner are the strategic map's. Race CPU -25% (ffa8) to -50% (ffa32).
- `[tuning.replan] artist_radius` (400) is the artist's own news radius: it looks every few ticks for its figure, so a smaller watch keeps more of those looks quiet.
- `[tuning.levels] fight_range` is 700: the `hunt` gate needs the hunter at Full from that far since nobody counts as human.
- At 5+ riders the `Tier` cuts horizon and variety of every build below `top_variety`; the ladder was measured at full detail. Top builds pay full price at 32 riders (the load valve is their only brake).
- `fill` and `hug` set the round length: with the fixed `hug`, a low `fill` (0.5) leaves bots timid and about 80% of 4-rider rounds end on the time limit; the roster's `fill` is 1.5 (about 64%). More `fill` ends rounds sooner but through own-trail deaths, not kills.
- Not done: seeded reaction jitter and per-news misjudgment noise (human-likeness items).

## Test and measure

- `cargo nextest run -p tron-zero-bots` for unit logic.
- Behaviour is measured in the lab, not asserted here: `lab tournament <suite> --quick`
  and the gates in `crates/lab/tests/gates.rs`. See `../lab/AGENTS.md`.
- Change a weight or constant for a measured reason, check the figure it should
  move, and stop after three attempts without a clear gain.
- Changing knobs or weights of a roster build, the roster's `[tuning]` or `PLANNER_VERSION` changes its rating id. A refactor that keeps every decision leaves `crates/lab/tests/decisions.expected` unchanged; a behaviour change bumps the version and re-blesses it. A key added to `[tuning]` at the value it had as a constant (`search.race_max_ticks` 2048, `strategy.max_ticks` 1024, hashed as the old tick keys) stays out of the hash (`config::LEGACY_KEYS`), so adding it did not rename a rated bot (`keys_added_at_their_legacy_values_keep_the_rating_ids` pins the roster's ids); a different value joins the hash.
