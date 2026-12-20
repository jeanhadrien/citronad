# Citronad — Bot AI Exploration

Research compiled **2026-10-03** for improving bot intelligence, pathing,
competitiveness, and difficulty. This is a survey, not a commitment to
implement. It merges (a) an audit of the current Rust bots and the unported JS
bot stack, and (b) online research into game-AI techniques, papers, and the
Rust/Bevy ecosystem.

> `docs/specs/gameplay/mechanics.md` remains normative. Nothing here proposes
> changing the simulation contract; bots only emit ordinary player inputs.

## 0. Current state (grounding)

> **Update 2026-11-08.** The paragraph below is the audit as of 2026-10-03 and
> is kept as the research baseline. It no longer describes the code: bots now
> live in the deterministic `crates/bots` crate (`perceive` ray sensing,
> `memory`, `forecast`, `territory`, `strategy`, `schedule` tiers, `config`
> difficulty presets and named policy knobs), driven from
> `crates/server/src/bot/` and replayed headless by `crates/lab`. Open bot
> problems are tracked in `NETWORK.md` ("Bot self-trapping").

**Rust at the time (`crates/server/src/bot.rs`, since removed).** Three bots. `bot_brain_input` writes a
random `TurnLeft`/`TurnRight` every 15–30 ticks into `ActionState<PlayerInput>`;
`bot_spawner` auto-cycles every 30 s and respawns 2 s after death; `random_spawn`
places bots. There was **no sensing, no pathing, no strategy, no memory**.

**JS stack (unported, inventoried from `..\citronad-game`).** A layered,
heuristic-only engine — no A*, no minimax, no learning:
- `BotRaycastSensing` — 7-ray fan (front/left/right + 4 diagonals) over a spatial grid.
- `CorridorFreedom.measureFreedom` — capped 4-neighbour BFS reachable-area + cardinal exits.
- `TurnCandidateScorer` — scores hold/left/right under 4 modes: `ESCAPE`/`SURVIVAL`/`ATTACK`/`EXPLORE`.
- `EnemyThreatModel` — straight-line `projectPosition`, `computeTrapScore` = reduction of enemy BFS freedom (×1.4) + turn bonus.
- `BotStrategyWeights` — `CUT_OFF`/`BOX_IN`/`SPEED_DEMON`/`TRAPPER` additive biases.
- `BotMemory` — 8-sample ring of freedom/exits/entrapment for trend slope.
- `BotDegradation` — 3 tiers (FULL/T1/T2) from `ticksInBatch` (and an unused frame-time branch).
- Budget constants in `BotAiBudget.ts` (BFS budgets 800/400, radius 18, lookahead 4 ticks, thresholds).

**Known gaps in that design** (these are the real improvement targets):
1. **Coarse grid.** Default arena 2400×2400 with `SPATIAL_CELL_SIZE=320` → only **8×8 = 64 cells**. Every BFS budget/radius is non-binding; freedom is quantized to 320-unit cells. A finer grid or a continuous representation is needed.
2. **No goal-directed search.** "Pathfinding" is flood-fill + straight-line projection; `projectPosition` ignores walls, so trap scores are optimistic.
3. **Enemy model is naive.** Trap score assumes the enemy goes straight and does not react.
4. **One-step/shallow horizon** (lookahead 4 ticks) — no multi-turn plans, no chamber/territory reasoning.
5. **Redundant work** (ray fan recast per candidate, overlay rebuilt per candidate); no time-budget enforcement (`PER_TICK_BUDGET_MS` dead).
6. **Difficulty is not a design axis** — strategies are assigned at random, no skill grading, no player-relative tuning.

The opportunity: the JS stack is a good *baseline* (recovering parity is worth it),
but the research below shows several **cheap, high-leverage upgrades** that go
well beyond it.

## 1. Sensing and spatial representation

| Technique | Summary | Fit / cost |
|---|---|---|
| **Ray/sensor fan** | Multiple rays from the rider (front/left/right + diagonals); nearest obstacle per ray. Armagetron's `gAISensor` and the JS 7-ray fan. | Already the baseline; cheap. Keep. |
| **Coarse grid + BFS** | Uniform cell grid; traversability, reachable area, exits. | Cheap, but fix cell size vs arena. |
| **Continuous trail queries** | Keep the trail as a polyline; query nearest segment/range with an R-tree (`rstar`) instead of rasterizing every frame. | Removes 320-unit quantization; `rstar` nearest-neighbor ~1 µs. |
| **Layered influence maps** | Grids of propagated entity influence (threat, friendly, boost, region value), combined into a tactical field. Game AI Pro 2 Ch30/31. | **High ROI, cheap.** Multi-source BFS flood ≈ tens of µs on ~2.5 k cells. |

Armagetron reference: [`gAIBase.cpp`](https://wrtlprnft.net/doxy/html/gAIBase_8cpp-source.html)
(sensor scan, `CheckLoop` winding-number loop detection, `IsTrapped`);
[`gAISensor`](https://wrtlprnft.net/doxy/html/classgAISensor.html) (side/tunnel
scan + loop detection); state enum `AI_SURVIVE/AI_TRACE/AI_PATH/AI_CLOSECOMBAT`.

Influence maps: [Game AI Pro 2 Ch30 Modular Tactical Influence Maps](https://www.gameaipro.com/GameAIPro2/GameAIPro2_Chapter30_Modular_Tactical_Influence_Maps.pdf),
[Ch31 Spatial Reasoning](https://www.gameaipro.com/GameAIPro2/GameAIPro2_Chapter31_Spatial_Reasoning_for_Strategic_Decision_Making.pdf),
[Ch29 Escaping the Grid](https://www.gameaipro.com/GameAIPro2/GameAIPro2_Chapter29_Escaping_the_Grid_Infinite-Resolution_Influence_Mapping.pdf),
[Dishonored 2 flood-filled chase map](https://www.gameaipro.com/GameAIProOnlineEdition2021/GameAIProOnlineEdition2021_Chapter06_Flooding_the_Influence_Map_for_Chase_in_Dishonored_2.pdf).

## 2. Survival, search, and reachability

| Technique | Summary | Fit / cost at 120 Hz |
|---|---|---|
| **Capped BFS freedom** | Reachable area + exits from a cell; the JS core metric. | Cheap; keep but reduce cell size. |
| **Real-time heuristic search** — LRTA* | One-step lookahead + learned heuristic; must move each step. | Cheap per tick but needs a good heuristic; can be exploited. |
| **Incremental search** — LPA*, D* Lite | Replan only locally after edge-cost changes; D* Lite runs backward from goal. | Correct fit (static trails, moving rider) but full replans are ms-scale → reduced cadence. |
| **Anytime search** — ARA*, Anytime Dynamic A* | Weighted A* with shrinking ε; returns best-so-far on a deadline. | Clean "return best plan before budget" semantics. |
| **RHEA (Rolling Horizon Evolutionary)** | Evolve action sequences over a rolling window, execute first action, shift. | Powerful but ms-scale; macro-actions + warm start + reduced cadence. |
| **Macro-action planning** | Plan over turn points (branching ~3) instead of per tick. | **Structural key** — makes all search affordable. |

Sources: [D* Lite (Koenig & Likhachev 2002)](http://idm-lab.org/bib/abstracts/papers/aaai02b.pdf),
[LPA* (2004)](https://doi.org/10.1016/j.artint.2003.12.001),
[LRTA* (Korf 1990)](https://doi.org/10.1016/0004-3702(90)90054-4),
[Anytime Dynamic A* (ICAPS 2005)](https://cdn.aaai.org/ICAPS/2005/ICAPS05-027.pdf),
[RHEA SOTA](https://arxiv.org/abs/2003.12331).

**Space-filling / Hamiltonian (Snake).** A precomputed Hamiltonian cycle plus
shortcuts gives guaranteed non-self-collision (John Tapsell's Nokia Snake AI).
Directly **unsuitable** for a live lightcycle game: two riders mutate the graph continuously
and longest-path is NP-hard. Useful only as inspiration for "safe ordering"
reasoning. Sources: [Tapsell](https://johnflux.com/2015/05/02/nokia-6110-part-3-algorithms/),
[longest path NP-hard](https://en.wikipedia.org/wiki/Longest_path_problem).

## 3. Territory and trap evaluation (highest-value new idea)

This is the strongest upgrade over the JS "freedom + trap" proxy.

- **Voronoi territory.** Two-source BFS: assign each free cell to whichever rider
  reaches it first. The node surplus approximates who owns the map and doubles as
  an endgame detector.
- **Articulation points / biconnected components.** Trails cut the free space into
  **chambers**; the block-cut tree of that space is the natural decision graph.
  Hopcroft–Tarjan gives articulation points + blocks in linear time.
- **a1k0n's "Trap" (Google AI Challenge 2010 winner).** Compute Voronoi territory;
  find articulation points assuming the opponent's region is disconnected; DFS the
  current chamber counting nodes `N` and edges `E` while collecting adjacent cut
  vertices without crossing them; recurse. If the child chamber is **not a
  battlefront**, add its value (farmable); if it **is**, ignore the current chamber
  and add only the steps to enter. Return the max. Evaluation was data-mined from
  11,691 games: `score = K1·(N1−N2) + K2·(E1−E2)`, `K1=0.055`, `K2=0.194`. A
  **checkerboard parity bound** (each move flips square color) prunes the endgame.
- **Region adjacency graph (RAG).** Contract chambers to a small graph and run cheap
  minimax/utility on it.

Fit: directly portable to a rasterized arena and a strict superset of the JS BFS.
Cost: components + Tarjan ≈ tens of µs (feasible per tick / reduced cadence);
Voronoi Dijkstra is the cost driver (run every 6–12 ticks). Coefficients must be
re-fit to this arena.

Sources: [a1k0n post-mortem](https://www.a1k0n.net/2010/03/04/google-ai-postmortem.html),
[tronbot source](https://github.com/a1k0n/tronbot),
[biconnected components](https://en.wikipedia.org/wiki/Biconnected_component),
[SPQR tree](https://en.wikipedia.org/wiki/SPQR_tree),
[connected-component labeling](https://en.wikipedia.org/wiki/Connected-component_labeling).

## 4. Adversarial and multi-agent reasoning

| Technique | Summary | Fit |
|---|---|---|
| **Minimax + α-β + iterative deepening** | Discrete-turn Tron variant; flood-fill/Voronoi eval; kill-or-survive rewards; transposition tables + move ordering. | Strong baseline; needs macro-actions and a coarse eval. |
| **MCTS / MCTS-Solver** | Simulate to terminal; Solver proves wins. Evaluators (Voronoi, Tree-of-Chambers) improve play-outs but add cost. | ms-scale; reduced cadence / macro-actions. |
| **Decoupled UCT (DUCT)** | Independent UCB1 per agent at joint nodes; best in the Tron case study (62.3%). Plain UCT does **not** converge to Nash. | Reduced cadence. |
| **Regret Matching** | Probability ∝ positive cumulative regret; O(actions)/tick, converges to correlated equilibrium in self-play. | **Great cheap outer layer** to mix strategies. |
| **CFR / Deep CFR** | Iterative regret minimization; beats UCT in simultaneous games, but is a **training-time** algorithm. | Offline-trained policy, runtime lookup. |
| **Opponent modelling** | Predict opponent's next move from action history (MLP / Bayesian / n-grams); use in rollouts. | Cheap, high value. Extends the JS straight-line projection. |

Sources: [MCTS for simultaneous-move Tron (Winands et al., BNAIC 2013)](https://dke.maastrichtuniversity.nl/m.winands/documents/sm-tron-bnaic2013.pdf),
[Selection/play-out enhancements (Maastricht BSc)](https://project.dke.maastrichtuniversity.nl/games/files/bsc/Laschet_Bsc-paper.pdf),
[Endgame detection in Tron (Voronoi / Tree of Chambers)](https://project.dke.maastrichtuniversity.nl/games/files/bsc/Kang_Bsc-paper.pdf),
[UCT vs CFR in simultaneous games](https://webdocs.cs.ualberta.ca/~nathanst/papers/uctcfr.pdf),
[CFR (2007)](http://poker.cs.ualberta.ca/publications/NIPS07-cfr.pdf),
[Deep CFR](https://arxiv.org/abs/1811.00164),
[Opponent modelling in Tron using RL (ICAART 2018)](https://www.ai.rug.nl/~mwiering/GROUP/ARTICLES/ICAART_TRON_OPPONENT_2018.pdf).

## 5. Reactive local avoidance (lower priority)

- **Potential fields** (Khatib 1986) — attract to goal, repel obstacles; cheap but local minima/oscillation.
- **Dynamic Window Approach** (Fox/Burgard/Thrun 1997) — sample feasible `(v,ω)` under dynamics; **mismatch** because riders have fixed speed + discrete turns.
- **Velocity Obstacles / ORCA** (Fiorini & Shiller 1998; van den Berg 2011) — reciprocal collision avoidance, fast and smooth, but assumes continuous velocity choice. Here it mostly reduces to anticipatory pairwise avoidance, projected onto 3 discrete actions, and handles the static trail only as obstacles.
- **Rust:** [`dodgy_2d`](https://crates.io/crates/dodgy_2d).

Sources: [ORCA project](https://gamma.cs.unc.edu/ORCA/),
[Game AI Pro 3 Ch19 RVO/ORCA](https://www.gameaipro.com/GameAIPro3/GameAIPro3_Chapter19_RVO_and_ORCA_How_They_Really_Work.pdf),
[Game AI Pro 2 Ch19 Anticipatory Collision Avoidance](https://www.gameaipro.com/GameAIPro2/GameAIPro2_Chapter19_Guide_to_Anticipatory_Collision_Avoidance.pdf).

## 6. Learning approaches (optional, offline)

- **RL** (Q-learning, PPO) on grid Tron works but needs millions of steps and a fast sim; the game is non-stationary (same action → different outcome) which hurts vanilla RL.
- **Modular RL** splits non-stationary (interaction) vs stationary (isolated survival) phases; beats the a1k0n baseline on small grids and is faster than tree search.
  [Modular RL for Tron](https://exa.ai/library/publication/gx457hmpstf).
- **Self-play + league + curriculum** is the proven route for 2-player zero-sum (AlphaStar, OpenAI Five, TiZero). Data-expensive; ships via ONNX/`tract`.
- **Imitation / behavior cloning / DAgger** — BC from human replays suffers covariate shift; DAgger fixes it with expert queries. Best used for **personality bots**, not the default.
- Recommendation: keep heuristic bots as default; a learned "hard" bot is a later, separate track.

Sources: [AlphaStar (Nature 2019)](https://doi.org/10.1038/s41586-019-1724-z),
[AlphaStar Unplugged](https://arxiv.org/abs/2308.03526),
[OpenAI Five/Dota 2](https://arxiv.org/abs/1912.06680),
[DAgger](https://arxiv.org/abs/1011.0686),
[TiZero](https://ar5iv.labs.arxiv.org/html/2302.07515).

## 7. Architecture and decision selection

- **FSM** — current JS "mode" selection; breaks down as conditions multiply.
- **Behavior Trees** ([Isla, Halo 2](https://www.gdcvault.com/), `bonsai-bt`, `beet_flow`) — authored, hierarchical; good for readable personality structure.
- **Utility AI** ([IAUS, Dave Mark](https://www.gameaipro.com/GameAIPro/GameAIPro_Chapter06_The_Behavior_Tree_Starter_Kit.pdf), `big-brain`) — score candidate actions, pick max; fluid, designer-tunable curves.
- **GOAP / HTN** — runtime A* over actions; powerful emergent sequences but expensive and harder to debug; usually a module inside a BT, not the supervisor.
- **Hybrids dominate in production.** Here: keep the JS candidate-scoring loop (already utility-like), optionally add a BT/`big-brain` layer for strategy selection, and **stagger** the expensive parts.

Sources: [Beyond State Machines (Socratopia)](https://www.socratopia.app/library/game-code-anatomy-en/chapter-12),
[Choosing BT vs GOAP (Davide Aversa)](https://www.davideaversa.it/blog/choosing-behavior-tree-goap-planning/),
[BT survey (ScienceDirect)](https://www.sciencedirect.com/science/article/pii/S0921889022000513).

## 8. Goal-directed control (orders, intent, guides)

Added 2026-12-16. Research for the "orders → intent → guides" direction: how
shipped games and papers let something outside the bot give it a goal, and
how several goals mix without dithering. "Source says" and "Fit" are kept
apart: the Fit column and the "Assessment" lines are our own reading, not the
sources'. Influence maps, a1k0n, MCTS/CFR, ORCA and the BT/utility/GOAP
overview are in §1–§7 and are not repeated.

### 8.1 Fields as the guide format (cost-to-go, composable, invertible)

| Technique | What the source says | Fit |
|---|---|---|
| **Dijkstra map** (Brogue) | Integer grid, goal cells = 0, every cell = 1 + lowest neighbour, repeat. "Roll downhill" to the goal. | The basic **Field** guide. Cheap on the coarse grid. |
| **Weighted sum of maps** | One map per desire; a creature has a signed coefficient per desire; sum `coefficient × cell value` per direction and take the best. Negative coefficient uses the "flee" version of the same map. | Matches **Tilts**: orders set coefficients, the planner reads one summed field. |
| **Flee map** | Plain negation sends monsters into corners. Multiply the map by about -1.2, then **rescan** it. Cells near a far-away place become attractive, so the monster runs past the threat to open space. Coefficient 1.2 sets how far a distant escape is worth it; too high and only the farthest cell matters. | Real fix for "flee/avoid that player". Needs care: see assessment. |
| **Flow field tiles** (Supreme Commander 2) | Per-sector cost field → integration field (cost to goal, Eikonal wavefront) → flow field (direction). Many agents share one field per goal, so cost does not grow with agent count. A line-of-sight pass near the goal removes diamond artefacts. | Sharing one field per order across several bots is the useful part. The tiling is not needed on a small coarse grid. |

Assessment:
- A distance-only field is not enough for chase and trap. These are races, so
  the useful field is **arrival-time difference** (own arrival minus target's
  arrival), which is the Voronoi/territory field from §3 and the existing
  "arrival field". Treat "Field" as a family: distance-to-goal, arrival margin,
  danger, and so on.
- Summing fields can create **local minima between goals** (two goals pull in
  opposite directions and the bot parks between them). Brogue accepts this;
  with cardinal turns and trails it means a bot that hovers. Mitigation is in §8.3.
- Rescanning a flee map is a second full pass. On the coarse grid this is cheap.

Sources: [Brogue "The Incredible Power of Dijkstra Maps" (RogueBasin)](https://www.roguebasin.com/index.php/The_Incredible_Power_of_Dijkstra_Maps),
[Dijkstra Maps Visualized](http://www.roguebasin.com/index.php/Dijkstra_Maps_Visualized),
[BeauPrime: combining maps for goal-based AI](https://blog.beauprime.com/2013/12/dijkstra-maps-and-simulating-goal-based.html),
[Emerson, Flow Field Tiles (Game AI Pro Ch23)](https://www.gameaipro.com/GameAIPro/GameAIPro_Chapter23_Crowd_Pathfinding_and_Steering_Using_Flow_Field_Tiles.pdf).

### 8.2 Orders and phases in shipped bot systems

**Killzone 2/3 multiplayer bots** (closest prior art to the direction):
- Three layers: a **commander** assigns squads and issues objectives (attack
  area, defend area, escort, regroup); a **squad** turns objectives into
  member orders and watches progress; the **bot** follows orders but "has
  freedom in how". Orders go down, information goes up (completion, imminent
  failure).
- Each squad and bot has a **command queue**, like RTS units: a new order
  **overwrites** the current one unless it is part of a **sequence**, which is
  queued.
- Planner is HTN with branches tried **in listed order**, so priority is
  explicit and self-preservation sits first. Plans are re-run at a fixed rate
  (bots 5 Hz, squads 2 Hz) and **replace the current plan only if the new one
  uses a branch higher in the list**. A "continue" branch (continuation
  conditions) keeps the current plan and prevents twitching, e.g. "attack
  nearest" flipping between targets. When the same task is still the best, it
  is **updated** (new cover position) rather than replanned.
- Squad bots are told to stay inside areas the squad pathfinder gives them
  ("restrict bots to specific areas").
- F.E.A.R.: squad behaviours send orders that arrive at the member as a
  **goal that competes with its own goals** by normal priority. Complex
  manoeuvres (flanking) were not scripted; they emerged from simple squad
  behaviours.

**Quake III bots** (orders given by humans):
- Orders: follow, accompany, help, go to / get, patrol, camp, defend/guard
  (key area), kill, "dismissed". Many take a duration ("for 5 minutes") or
  "forever"; without one, the bot "gets sick of it" and does its own thing.
- A bot **ignores an order for the moment when a pressing task appears**
  (carrying the flag overrides "accompany").
- One **team leader** (human or bot) gives all orders, so there is no conflict
  resolution between several commanders.

**Counter-Strike bots**: radio commands (hold position, follow me, fall back,
go). A per-bot teamwork setting (75% default) makes some bots **refuse**
("bots can go rogue" option).

**Halo 5** ("Pointer System"): a few preset "plays" (formations) on the
d-pad, a second press cancels and returns to normal AI. Several formations
are generic behaviours that read position and line of sight.

Assessment:
- This confirms the shape: orders are **data with a small vocabulary**, the
  executor keeps autonomy, survival-type behaviours sit first, and phases run
  on a **slow cadence (2–5 Hz) with a "continue" rule**.
- Settle early: **overwrite vs queue** (Killzone: overwrite unless declared a
  sequence), **expiry** (Quake: duration or the bot drifts away), **who may
  command whom** (Quake: one leader), **cancel** ("dismissed" / Halo second
  press), and **refusal or override** by survival (Quake, Counter-Strike).
- Our "survival always gates; each goal declares how much survival it may
  spend" is the Quake "ignore the order when pressing" rule made explicit and
  graded. No source found describes a graded version; this part is ours.

Sources: [Straatman et al., Hierarchical AI for Multiplayer Bots in Killzone 3 (Game AI Pro 3 Ch29)](http://www.gameaipro.com/GameAIPro/GameAIPro_Chapter29_Hierarchical_AI_for_Multiplayer_Bots_in_Killzone_3.pdf),
[Verweij, hierarchically-layered MP bot system (Killzone 2 / F.E.A.R.)](https://www.guerrilla-games.com/media/News/Files/VUA07_Verweij_Hierarchically-Layered-MP-Bot_System.pdf),
[Killzone 2 bots, GAIC09 slides](https://www.guerrilla-games.com/media/News/Files/GAIC09_Killzone2Bots_StraatmanChampandard.pdf),
[Armstrong notes on the Killzone 2 talk](https://aarmstrong.org/notes/paris-2009/the-ai-of-killzone-2s-multiplayer-bots),
[MrElusive, The Quake III Arena Bot](https://fabiensanglard.net/fd_proxy/quake3/The-Quake-III-Arena-Bot.pdf),
[Quake III bot commands](https://static.classicmacdemos.com/demos/quake-iii-arena/BotCommands.htm),
[Counter-Strike radio commands](https://counterstrike.fandom.com/wiki/Radio_Commands),
[Cohen, Halo 5 squad commands](https://www.gamedeveloper.com/design/the-playbook-how-to-improve-squad-commands-in-halo-5-and-other-shooters-).
Horizon Zero Dawn and a Rocket League/MOBA ping survey were not covered.

### 8.3 Arbitrating several goals without dithering

| Technique | Summary | Fit |
|---|---|---|
| **Bucketing / dual utility** | Actions sit in priority buckets with their own score; the highest bucket with any valid action always wins. Buckets can be re-scored at runtime (The Sims motives). | Fits "survival gates, then goals": survival is the top bucket by construction. |
| **Inertia / commitment bonus** | Add weight to the running action so it stays until something is clearly better. Sims Medieval instead only decides when the action queue is empty. Utility Intelligence suggests a momentum multiplier of 1.1–1.25 on the last decision-target pair. | Needed on every blended choice (target choice, order choice). |
| **Cooldown / runtime considerations** | A decision scores near zero until a timer ends, or after too many repeats. Also used to build sequences (each next step weighted slightly lower). | Useful for order phases. |
| **Hysteresis in role switching** | RoboCup teams add a fixed utility to the current role, or forbid switches for a while, or only re-allocate when the play changes and keep existing roles (role-preserving). Too much hysteresis misses chances. | Same fix for "who traps whom" and phase changes. |
| **Weighted random among near-best** | Pick randomly among actions within, say, 10% of the best. | Good for variety, but breaks reproducibility unless seeded; see Determinism rule. |

Source warnings, worth keeping: commitment bonuses and weights "do not
eliminate the possibility of two decisions oscillating, they simply shift
where the scores land" (Game AI Pro 3 Ch13). The suggested fix is to add a
consideration that separates the two, or reshape the curves, and to test with
sliders.

Assessment:
- A two-level structure fits best: **priority buckets for coarse choices**
  (survive, then active order, then default style) and **blended weights only
  inside a bucket**. The existing "fight terms choose among lines near the best
  survival score" already is a bucket; the new layer extends it.
- Put inertia on **phase and target choices** (slow cadence), not on the
  per-tick maneuver scoring, where it would blunt reactions.
- Mixed fields from several orders are the dithering risk (§8.1). Prefer: one
  **primary** order drives the Field; others contribute **Tilts** or a
  **Region** constraint.

Sources: [Game AI Pro Ch9, An Introduction to Utility Theory](http://www.gameaipro.com/GameAIPro/GameAIPro_Chapter09_An_Introduction_to_Utility_Theory.pdf),
[Game AI Pro 3 Ch13, Choosing Effective Utility-Based Considerations](http://www.gameaipro.com/GameAIPro3/GameAIPro3_Chapter13_Choosing_Effective_Utility-Based_Considerations.pdf),
[Utility Intelligence (Unity) tips](https://uintel-go.utilityworlds.com/Documentation/TipsAndTricks/Decisions/),
[Gerkey & Mataric, role allocation in RoboCup](https://ai.stanford.edu/~gerkey/research/final_papers/robocup03.pdf),
[McMillen & Veloso, role-preserving allocation](http://www.cs.cmu.edu/~mmv/papers/06dars-colin.pdf),
[Multi-agent role allocation survey (Gerkey/Parker context)](http://www.cs.ucf.edu/~ecl/papers/1004.jaamas.pdf).

### 8.4 Trapping and enclosure in trail games

- **Territory games (paper.io, splix.io), Mini AI Cup 4 "Paper IO"
  write-ups.** The strong bots plan a route and check it against a
  **time map**: for each cell, the earliest tick an opponent can reach it.
  A route is safe if, at every cell of the own trail, our arrival time is
  earlier than the opponent's. The second-place write-up builds random safe
  routes under this constraint (bias 0.9 to go straight, left and right equal),
  simulates and scores them. The other write-up scores each route as points
  per tick plus a **risk** (ticks missing to finish before an opponent can
  cut the tail). Its author notes the first version "went mad" when every
  path was dangerous because all dangerous paths scored equally bad; graded
  risk fixed it. Misjudging the opponent's tail length or speed was a common
  cause of death.
- **Tron bots beyond a1k0n.** crAB (2010 Google AI contest): alpha-beta with
  iterative deepening, transposition table, bitboards, Voronoi territory and a
  tree of 2-connected chambers; when players are separated it stops modelling
  the opponent. Other entries combine Voronoi margin with trap flags (own
  next cell with one exit, opponent with one exit and small flood). A common
  trapping idea is to **reach an articulation point first** when it splits
  the board in your favour. A Waterloo-challenge write-up shows the failure:
  chasing aggressively lets the opponent close you off first.
- **Curve Fever / Achtung**: only minimax-style academic projects found; no
  useful trapping write-up.

Assessment:
- The time map is the "arrival field" already in the strategic layer. It
  gives a **reach-avoid test for a Route**: a route is allowed only while our
  arrival time at each cell beats the target's, with a margin in ticks. That
  margin is a natural unit for "how much survival this goal may spend".
- Use **graded risk** (ticks of margin), not a binary gate; one bad branch
  should not make all options equal.
- A "trap that player" intent is: Target stance + arrival-margin Field + an
  articulation or cut-point **Region** on the route; abort when our margin
  drops or when the target's reachable area is no longer shrinking.
- Licensing: janzert's crAB and the Mini AI Cup repos are public code of
  unverified licence. Read the ideas only.

Sources: [spaceorc, Mini AI Cup 2019 Paper IO (time map, safe paths)](https://github.com/spaceorc/aicup2019-paperio),
[volk1674, Paper IO strategy (score and risk)](https://github.com/volk1674/paperio),
[splix.io multiplayer AI (heuristic bot knobs)](https://github.com/Kacper-Pietkun/splix.io-multiplayer-AI),
[Janzert, Tron crAB](https://janzert.com/tron/),
[Macuyiko, Tron minimax and articulation points](https://blog.macuyiko.com/post/2010/the-university-of-waterloo-cs-club-tron-challenge-and-some-minimax-in-general-part-2.html),
[a1k0n tronbot, cut-off search in `MyTronBot.cc`](https://github.com/a1k0n/tronbot/blob/master/cpp/MyTronBot.cc).

### 8.5 Interception, pursuit, and area defense

| Technique | What the source says | Fit |
|---|---|---|
| **Reynolds pursuit / offset pursuit / interpose** | Pursuit seeks the quarry's predicted position (linear predictor, `T = D·c`, `T` near 0 when aligned in front). Offset pursuit aims at a point at radius `R` from the predicted position. Interpose aims between two moving characters. | Cheap target-point generators for a **Target** stance; predictor must respect cardinal turns and trails. |
| **Dominance region** (differential games) | The set of points a player reaches before every other, regardless of their best play. Voronoi cell when speeds are equal, Apollonius circle for unequal speeds. | This **is** our arrival field. Equal speeds make the Voronoi cell the right one. |
| **Voronoi pursuit strategies** | Area-based: move to minimise the evader's Voronoi cell. Point-based: move toward a chosen point inside the evader's dominance region (farthest from it, or closest to the goal). Relay: hand off by who dominates. | Direct recipes for "trap" (shrink target's cell) and "intercept" (go to a point in its region). |
| **Target guarding / reach-avoid** | Defenders keep the intruder's dominant set disjoint from the target region; fixed defenders yield a barrier line beyond which capture is guaranteed. Pursuers faster than the evader give a provable guarantee. | **Region hold/deny**: keep arrival margin positive on the protected cells. No speed advantage here, so no guarantee, only a good heuristic. |
| **Cops and robbers** | Cop number is 2 for solid grids and at most 3 for planar graphs; one cop can guard an isometric path. | Low fit: alternating moves, no trails, no walls that grow. Skip, apart from "guard a shortest path". |

Assessment:
- These results assume simple motion (free heading). Cardinal turns with a
  cooldown and fixed speed break the clean guarantees; keep the **ideas**
  (dominance region, shrink the opponent's cell, aim at a point in its region)
  and validate them in the lab.
- Region defense with equal speed and no guarantee means "hold" must be a soft
  Tilt plus a margin check, not a promise. Expect a skilled attacker to beat it.

Sources: [Reynolds, Steering Behaviors (GDC 1999)](https://www.red3d.com/cwr/papers/1999/gdc99steer.pdf),
[Yan et al., Multiplayer reach-avoid games review](https://www.frontiersin.org/journals/control-engineering/articles/10.3389/fcteg.2022.1093186/full),
[Moll et al., multi-pursuer single-evader (Voronoi)](https://link.springer.com/article/10.1007/s10846-018-0963-9),
[Fu & Liu, guarding a territory (dominant region)](https://doi.org/10.1109/tmech.2020.2996901),
[Bonato, What is... Cop Number](https://doi.org/10.1090/noti885),
[Akhtar et al., cops and robber on grids](https://digitalcommons.isical.ac.in/journal-articles/4684/).

### 8.6 Directors and who issues orders

- **L4D AI Director** does not give orders to bots. It places and times
  threats from a **crude per-player intensity value** (rises on damage and
  nearby kills, decays over time, does not decay while engaged) through four
  states: build up, sustain peak (3–5 s), peak fade, relax (30–45 s). Valve
  states "algorithm adjusts pacing, not difficulty". Spawn points use a "flow
  distance" along a path, e.g. 75% of mobs from behind.
- Valve's survivor bots show the **trust rules** a teammate bot needs: they
  prioritise human teammates, cannot hurt allies, and are teleported back near
  the team when out of place and unseen.
- Quake III and Counter-Strike (§8.2) are the player-to-bot command prior art.

Assessment:
- A server director for Citronad fits the same pattern: it **issues orders at
  a throttled rate** from an intensity estimate (for example, repeated
  deaths of a human lowers pressure for a while) and never changes sim rules.
- Human teammates need a tiny vocabulary with **explicit cancel and expiry**;
  the single-leader rule avoids conflicting commanders.
- No source found on ping systems in MOBAs or Rocket League. Not covered.

Sources: [Booth, The AI Systems of Left 4 Dead](https://cdn.fastly.steamstatic.com/apps/valve/2009/ai_systems_of_l4d_mike_booth.pdf),
[Serviss, The Discomfort Zone](https://www.gamedeveloper.com/design/the-discomfort-zone-the-hidden-potential-of-valve-s-ai-director).

### 8.7 Coordinating several bots

- **Optimal assignment.** Role allocation is an assignment problem. The
  Hungarian method is `O(n^3)` and fast enough for RoboCup (n ≤ 11); greedy
  can be as bad as half of optimal in the worst case. Players still
  oscillate when utilities are close: fixes are a bonus for keeping the
  current role, a minimum time between switches, and re-allocating only when
  the "play" changes, keeping existing role holders.
- **Squad bookkeeping** (Killzone): squads are balanced, formed by proximity
  to the objective, and persist after the objective, then bots return to
  autonomous behaviour.
- **Pincers**: F.E.A.R. found that flanking can **emerge** from simple squad
  behaviours when one member happens to end up in a flanking position,
  instead of being scripted.

Assessment (ours, no direct source on lightcycle pincers or on dog-piling):
- Anti-dogpile is an assignment with a **cap of one or two chasers per
  target**, solved on arrival margin, with the RoboCup stickiness bonus. A
  small Hungarian on at most 8 riders is cheap, run at order cadence.
- A pincer is two orders sharing a Target, with different Route or Region
  slots (cut-off point ahead, pursuer behind). Keep it explicit; emergence is
  hard to tune and to test in the lab.

Sources: [Gerkey & Mataric, RoboCup role allocation](https://ai.stanford.edu/~gerkey/research/final_papers/robocup03.pdf),
[McMillen & Veloso](http://www.cs.cmu.edu/~mmv/papers/06dars-colin.pdf),
[CS Freiburg role hysteresis](https://gki.informatik.uni-freiburg.de/papers/weigel-et-al-ieee-tra-02.pdf),
[Verweij, F.E.A.R. squads](https://www.guerrilla-games.com/media/News/Files/VUA07_Verweij_Hierarchically-Layered-MP-Bot_System.pdf).

### 8.8 Synthesis for the orders → intent → guides direction

1. **Field = a family.** Distance, arrival-margin and danger fields, summed
   with signed coefficients (Brogue). Flee needs the rescan trick, not plain
   negation.
2. **Route and Region are validated by the arrival field**, using ticks of
   margin; the same number is the survival budget of a goal.
3. **One primary order per bot** drives the Field; others only tilt or
   constrain. Priority buckets for coarse choices, blending inside a bucket.
4. **Intent runs at 2–5 Hz** with a continue rule, plan-update-in-place and
   inertia on phase and target choice.
5. **Orders carry expiry, cancel and a defined overwrite rule**; survival can
   override and the bot reports completion or failure upward.
6. **Allocation is a small assignment problem** with stickiness.
7. **Not covered or unverified:** tracing a drawn shape with cardinal turns
   (no prior art found; treat as new design), a graded "survival spend" in
   any shipped game, Horizon Zero Dawn, ping systems.

Execution difficulty (below, §9) applies to all of this: it limits what the
planner and the Intent can do, not what an order says.

## 9. Difficulty and player experience

- **DDA / flow** — adjust to keep the player between boredom and frustration ([Zohaib review](https://doi.org/10.1155/2018/5681652), [Hunicke 2005](https://doi.org/10.1145/1178477.1178573), [Flow in Games](https://www.jenovachen.com/flowingames/Flow_in_games_final.pdf)).
- **Tune policy, not physics.** Prefer planning horizon, reaction delay, mistake probability, target greediness, strategy mix — visible knobs. Hidden speed/resource handicaps read as cheating.
- **Perception of AI** ([Game AI Pro 3 Ch1/Ch4](https://www.gameaipro.com/GameAIPro3/GameAIPro3_Chapter04_Player_Perception_of_AI_Opponents.pdf)) and **deliberate reaction time** ([Game AI Pro 2 Ch5](https://www.gameaipro.com/GameAIPro2/GameAIPro2_Chapter05_Agent_Reaction_Time_How_Fast_Should_An_AI_React.pdf)); L4D AI Director for pacing.
- **Personalities** — map `CUT_OFF/BOX_IN/SPEED_DEMON/TRAPPER` to legible styles with graded skill.
- **Rubber-banding** already exists mechanically (rubber + slide boost); prefer it to hidden bot buffs.
- **Intentional mistakes** (Lidén, Game AI Pro 1 Ch1.4): make errors plausible and visible. Warn before attacking, "miss the first time", design a few vulnerabilities in, and **tell the player what the AI is doing** because players miss complex behaviour. For goal bots this suggests a visible intent label (nametag or cue) for orders such as "hunting X", and imprecise **execution** (late turn, wide margin) rather than a dumber goal. [Lidén](https://citeseerx.ist.psu.edu/viewdoc/summary?doi=10.1.1.84.8206). See §8 for goal control.
- The game is lethal and >2-player zero-sum: one weak bot gets farmed. Grade difficulty across bots, and let the player survive longer rather than handing them free kills.

## 10. Time-budget and anytime engineering (critical)

Total fixed timestep is 8.33 ms, shared with the deterministic sim. Assume
**~0.5–1.5 ms/bot** for 3+ bots.

- **Stagger decisions:** run expensive reasoning for bot `i` on ticks where
  `tick % N == i` (10–20 Hz), cache the chosen action between epochs. This is the
  single most important pattern.
- **Hard node/iteration caps** instead of wall-clock timers (keeps tests
  deterministic). Never discard the last good plan mid-search; degrade to it.
- **Macro-actions** (plan over turn points) are the structural version of budgeting.
- Keep expensive work (`petgraph`, Voronoi, MCTS) off the hot path; keep all
  allocations out of the tick (flat `Vec<f32>` / CSR buffers as resources).
- `shared/` must stay wall-clock-free and deterministic; budget logic belongs in
  the **server** bot systems (they only produce inputs).

Sources: [Anytime algorithm](https://en.wikipedia.org/wiki/Anytime_algorithm),
[Game AI Pro Ch14 LOD Trader](https://www.gameaipro.com/GameAIPro/GameAIPro_Chapter14_Phenomenal_AI_Level-of-Detail_Control_with_the_LOD_Trader.pdf),
[Game AI Pro 3 Ch34 1000 NPCs](https://www.gameaipro.com/GameAIPro3/GameAIPro3_Chapter34_1000_NPCs_at_60_FPS.pdf).

## 11. Rust / Bevy ecosystem

| Crate | Use |
|---|---|
| [`big-brain`](https://crates.io/crates/big-brain) | ECS utility AI for strategy selection. |
| [`bonsai-bt`](https://crates.io/crates/bonsai-bt) / [`beet_flow`](https://crates.io/crates/beet_flow) | Behavior trees (if a BT layer helps). |
| [`petgraph`](https://crates.io/crates/petgraph) | `articulation_points`, `bridges`, `connected_components`, `tarjan_scc`, `dijkstra`, `astar` (no block-cut tree built in). |
| [`pathfinding`](https://crates.io/crates/pathfinding) | Generic BFS/DFS/A*/Dijkstra, `separate_components`. |
| [`rstar`](https://crates.io/crates/rstar) | R-tree for continuous trail segment queries. |
| [`dodgy_2d`](https://crates.io/crates/dodgy_2d) | ORCA reciprocal avoidance. |
| [`tract`](https://crates.io/crates/tract) (inference) / [`burn`](https://crates.io/crates/burn) / [`candle`](https://crates.io/crates/candle-core) | Optional learned policy; prefer `tract` (pure Rust, no libtorch) for shipping. |

Experimental Bevy AI crates (`bevy_behavior`, `bevy_thinker`) are new — treat cautiously.

## 12. Candidate roadmap (synthesis)

Ordered by leverage/cost. Effort is relative to the current Rust code (S/M/L).

| # | Candidate | Why | Effort | Key prerequisite |
|---|---|---|---|---|
| 1 | **Port the JS bot stack** (ray fan, BFS freedom, candidate scorer, threat, strategies, memory, degradation) | Baseline parity; testing-friendly; replaces random turns | M | A local grid for BFS, input plumbing per tick |
| 2 | **Fix grid resolution / add continuous trail queries** | Removes 320-unit quantization; makes all metrics meaningful | S–M | Decide grid vs `rstar` |
| 3 | **Chamber/territory evaluation** (Voronoi + articulation/block-cut + a1k0n battlefront score) | The biggest intelligence jump over "freedom" | M–L | Graph decomposition + coefficients re-fit |
| 4 | **Layered influence maps** (threat / region value / boost) | Unified cheap spatial reasoning; supports target selection | S–M | Flat grid buffers |
| 5 | **Staggered ticks + hard node caps + graceful degradation** | Required to fit 120 Hz with any real search | S | Server-side scheduler |
| 6 | **Macro-action planning + shallow α-β/MCTS** | Real look-ahead beyond 4 ticks | M–L | #5 |
| 7 | **Regret-matching strategy mix + opponent modelling** | Cheap adaptation; exploits predictable opponents | S–M | #1 |
| 8 | **Difficulty tiers & personalities** (policy knobs: horizon, reaction delay, mistake prob, strategy mix) | Player-facing value; no hidden handicaps | M | #1/#6 |
| 9 | **Goal layer: orders → intent → guides** (§8) | Lets scenes, directors and teammates direct bots; reuses arrival field and survival gating | L | #3/#4 (arrival field, fields), #5; start with Target + Region guides, then Route |
| 10 | **Optional: ORCA anticipatory avoidance** | Better head-on/pairwise avoidance | M | Project onto 3 actions |
| 11 | **Optional: learned hard bot** (self-play league, ship via `tract`) | Ceiling-raising, research track | L | Offline training infra |

Suggested first slice: **#1 + #5 + #4**, then **#2/#3**, then **#8**, then **#9** (suggested order inside it: one Target-stance order validated by arrival margin, then Region, then Route; the Route guide has the least prior art). That gives a
solid, cheap, tunable bot before any search or learning.

## 13. Caveats

- Online cost estimates are order-of-magnitude, not benchmarks; profile in
  `--release` before committing to MCTS/RHEA.
- a1k0n's coefficients and Tron grid research assume **discrete turn-based grids**;
  this game is continuous at fixed speed with cardinal turns. Port the *idea*, re-fit
  constants, re-validate.
- MCTS/CFR/self-play research is mostly turn-based; simultaneous continuous lightcycle play
  invalidates some assumptions (non-stationarity, infinite state space).
- No technique here requires touching player-visible physics; keep bots
  server-only and input-emitting.
- Goal-control research (§8) is mostly from FPS squads and robotics; the pursuit and reach-avoid guarantees assume free heading and a speed edge, which riders do not have. Use them as ideas, validate in the lab. No shipped example of a graded "survival spend" or of tracing a shape with cardinal turns was found.
- Licensing: Armagetron (GPL-2.0-or-later) and a1k0n's MIT bot are references for
  behavior/architecture; this repo is Apache-2.0 — reimplement, don't copy source.
