# Game Mechanics Design Document

Status: verified against `constants.rs` and `physics.rs` on 2026-11-21.

This document outlines the core game mechanics. These should be respected at all times.

**The numbers are defaults.** Every figure below is the compiled default in `constants.rs`. A room may set others in its server config (`[physics]`, `[arena]`, `[net]`) and the hosting client may change them between rounds; they are replicated to the clients and applied without checks (nonsense included). The rules of play hold at the defaults; remarks that relate two numbers, such as the rubber time against the late-turn window, are properties of the defaults, not guarantees of a tuned room.

## 1. Core Entity: The Player (Lightcycle)

Each player controls a continuous-moving lightcycle.

- **Base Speed:** Players move forward at 300 world units per second at a speed multiplier of 1. The simulation runs at 120 ticks per second.
- **Look:** rider shape and color are chosen by the player and purely cosmetic; collisions use the head point and trail only. A respawn keeps the look.
- **Arena:** a 1500 x 1100 rectangle (5 s across, 3.7 s top to bottom at base speed). Small enough that 2-8 riders meet within seconds; the bots' grids follow its size.

## 2. Movement & Turning

- **Continuous Movement:** Players cannot stop moving unless they hit an obstacle. The physical position is updated each tick based on the current direction, computed speed, and eventual obstacles.
- **Turning:**
  - Players can only turn in fixed degree increments (left/right)
  - Only one turn is executed per tick update.
  - **Minimum turn interval:** two executed turns of one rider are at least `TurnInterval` ticks apart. The room sets it in seconds (server config `round.turn_interval_secs`, default `MIN_TURN_INTERVAL_SECS` = 0.03 s) and it is converted to ticks rounded up (4 at 120 Hz, 33.3 ms), so it holds whatever the tick rate. A turn on tick `t` allows the next on `t + interval`; a turn input inside the cooldown (`Drive::cooldown`) is not executed. A new life may turn at once. The keyboard keeps every press: the client holds a press until the cooldown is over, so four presses in 20 ms are four turns one interval apart.
  - When a player turns, a new turn coordinate is recorded and added to their trail.

## 3. Trails & Obstacles

- **Trail Generation:** As players move, they leave behind turn points. The trail consists of the lines between all the points and the current state position (active trail).
- **Fixed Maximum Trail Length:** Each alive player's total trail arc length (static segments plus the active segment to current position) is capped at `TRAIL_MAX_LENGTH` (2400 world units, 8 s of base-speed riding, 1.6x the arena width). Before the cap is reached, the trail grows naturally with movement. Once at cap, each tick shortens the trail from the **tail** (oldest end) by the excess length after movement, so the net arc length stays constant while the head continues to extend.
- **Tail Consumption:** The oldest trail point slides along its segment toward the next point (or current position) before being removed. On a straight path with only one turn point, the tail re-anchors at `TRAIL_MAX_LENGTH` behind the player along the active trail segment (`P₀ → Pose::position`, coincident with heading on axis-aligned straight movement) — a moving player always retains a full-length collidable wall behind them, never a zero-length trail.
- **Collision Lines:** The collidable environment consists of:
  - The outer boundaries of the game area.
  - All player trails including player's own trail.
- **Own Trail Junction:** The rider's attachment to its current trail is not itself a collision. Turning away from the most recent corner must remain possible; older sections of the rider's trail remain obstacles.

## 4. Speed Mechanics: Acceleration & Deceleration

The game encourages risky play by rewarding players who ride close to existing trails. All numbers live in `constants.rs`.

- **Sliding (Acceleration):** Each side ray looks for an obstacle (trail or wall) nearer than `GRIND_RANGE` (10 units, 0.05 s of base travel). The strength is flat: 1 for anything in range, wherever it is, 0 from the range on. Hovering pays as much as touching; `GRIND_RANGE` is the only proximity knob. The two sides are **summed** (grind `0..=2`): riding a tunnel between two trails doubles the acceleration. Arena boundary walls pay `ARENA_WALL_GRIND` (1.0) of the trail strength at the same distance, so the rim grinds like a trail. A rider's **own trail grinds like anyone's**, except the legs nearer than `OWN_GRIND_MIN_FROM_HEAD` (2) segments to the head: the active leg and the short outbound leg of a fresh U-turn. The approach leg a double-tap U-turn rides back beside is two segments back and pays; a tight serpentine rides on its older legs (an accepted farm, one turn interval wide).
- **Inertia:** `Drive::target_speed` is the rider's inertial cruise speed `c`. Each tick `c += GRIND_ACCEL * grind + (1 - c) * rate`, then `c = min(c, MAX_SPEED_MULT)`, where `rate` is `SPEED_DECAY` above base speed (the boost fades exponentially, `SPEED_DECAY_PER_SEC` 0.8/s) and `SPEED_RECOVER` below it (5/s). The terminal speed is `1 + GRIND_ACCEL_PER_SEC / SPEED_DECAY_PER_SEC * grind` (0.9/0.8): one trail in range 2.1x, the rim alone the same 2.1x (walls pay full), a tight tunnel approaches the 3.0x cap. `SpeedMult` is the realized speed of the tick (cruise, reduced by the rubber zone near an obstacle).
- **Turn penalty:** every executed turn multiplies the cruise speed by `TURN_SPEED_FACTOR` (0.95); below base it recovers at `SPEED_RECOVER`. The penalty applies to the tick's own step.
- **Minimum speed:** no slowdown (turn penalty, brake) takes the cruise speed below `MIN_SPEED_MULT` (0.3), so neither turn spam nor braking can stall a rider. A cruise speed already lower stays as it is.
- **Brake:** holding the brake lowers the cruise speed at a constant rate, paid from a brake tank. Rules: [brake.md](brake.md).
- **No crash bleed:** facing an obstacle does not change the cruise speed beyond the normal fade; only the step shrinks (section 5).
- **Determinism:** the speed update and the rubber approach use only `+ - * /` and comparisons (no `powi`/`powf`/`exp`), so client and server stay bit-identical across platforms. Positions, trail corners and distances are `f64` (speeds, rates and rubber `f32`): the approach below closes in for hours before its step drops under a position's resolution, where `f32` froze a rider within seconds.

## 5. Collision & The "Rubber" System

Directly hitting a wall or trail does not instantly kill the player. Instead, the game uses a "Rubber" system.

- **Getting Stuck:** The rider never stops. A rider cruising at `v` facing an obstacle `g` ahead closes the gap at `dg/dt = -k^2 g^2 / v` (`k` = `RUBBER_APPROACH_PER_SEC`, 40/s), never faster than its normal step: full speed down to a gap of about `v / k` (5 units at base speed, 15 at the cap; in ticks the rider brakes once its step would carry it past that, from `step (1 + sqrt(1 + 4 / (k dt)^2)) / 2`, `physics::braking_gap`: 6 and 18 units at 120 Hz), then `g(t) = (v / k) / (1 + k t)`, which tends to the obstacle and never reaches it (0.12 units after 1 s, 0.001 after 2 min). One tick is the exact solution of that law (`1/g' = 1/g + (k dt)^2 / step`), so the approach is the same in seconds at every tick rate. The player is visually stopped but keeps creeping toward the wall, so a turn later always leaves along the obstacle, and two pins beside the same wall leave a corridor between them. The rubber zone (the contact flag) is `max(SLOW_DOWN_DISTANCE, braking gap)`, 30 units at every speed.
- **Rubber Consumption:** The distance a tick could not travel (`normal step - actual step`) costs rubber: `lost * RUBBER_COST * 2 / (1 + cruise)`. The zone's outer edge is therefore free and the drain ramps up to full as the rider reaches the wall. Faster riders pay less per unit but lose more units, so they still die sooner. Pinned, a rider loses its whole step each tick, so `BASE_RUBBER` lasts `BASE_RUBBER / (RUBBER_COST * step)` ticks at base speed (40 at the defaults, about 43 with regen, 0.36 s) and 2/3 of that at the 3.0x cap (three times the step at half the price: about 28), which deliberately stays above the 12-tick netcode late-turn window so a correctly timed but late turn can still save a rider.
- **Death:** If the Rubber meter reaches zero, the player dies and the lightcycle is disabled before movement in that tick. Its trail is cleared rather than remaining as a permanent obstacle.
- **Rubber Regeneration:** Every tick, also while grinding or facing a wall, the meter regains `(rubber + RUBBER_REGEN_FLOOR) * RUBBER_REGEN` (`RUBBER_REGEN_PER_SEC` 0.3/s, floor 8), applied before the tick's drain and capped at the maximum. Regen is proportional to what is *left*: a rider who spent 20% (96 left) is back in ~0.7 s, one who spent 50% in ~2.1 s, one who spent 80% (24 left) needs ~4.6 s, and an empty one ~9 s. Burned riders stay fragile; light contact is nearly free. The floor only keeps a near-empty rider recovering at all.

### Rust collision timing

The simulation takes an obstacle snapshot before advancing riders each tick. A
trail cleared on death stops blocking on the following tick. Unlike the original
JS next-update death guard, rubber depletion disables the rider immediately.
Movement is also clamped short of sensed obstacles to prevent high-speed
tunneling through existing geometry. Trail grown during the tick is invisible to
that snapshot, so a second pass sweeps every rider's movement this tick against
the others': at a crossing, the rider who gets there first (by fraction of the
tick) keeps going and the later one stops just short of the new trail; equal
arrival and head-on meetings stop both short of the meeting point, where either
can still turn away. Being stopped costs the rubber of the distance lost, like a tick
facing an obstacle, so two riders tied at a crossing play chicken rather than
wait forever. A rider stopped before a crossing lays no trail there.
Contacts are exact: riders, trails and walls are axis-aligned, so every
contact test is a subtraction of two coordinates and a comparison, with no
tolerance. A rider any representable distance off a trail is off it, and a
long straight never reaches past its corner. A crossing stop is an obstacle
like any other: the later rider approaches the meeting point by the same law.

## 6. Human Death & Manual Respawn (Rust MVP)

Death leaves the same owned rider entity disabled with zero speed, velocity,
target speed and rubber, no sliding/collision/death-cleanup flags, and an empty
trail. A red crossed-out rider and **YOU DIED** screen prompt make this visible.
A press of a **brake key** (Space by default, [brake.md](brake.md)) requests manual respawn (Enter opens the chat box); there is no
client-authoritative or automatic human respawn. Whether a request is accepted
now depends on the server's match rules (`match-rules.md`): during a round with
`respawn = "anytime"` and while waiting for players, yes; with
`respawn = "next_round"` the rider waits and is placed at the next round start.
Bots never ride while no human is connected.

The server accepts a request only for the sending connection's single dead human
and matching life generation. It resets position, cardinal heading, base speed,
velocity, target speed, full rubber, alive/death flags, sliding/collision flags,
trail and current input together, incrementing that generation. Ownership,
identity, color and replication/prediction targets are preserved. Old-generation
turn inputs cannot affect the new life; the physical turn queue is cleared on
death, life/owner changes and disconnect, and dead keypresses are ignored.
The life generation includes a random per-connection nonce, preventing normal
delayed prior-session messages from matching a newly connected rider.

Human spawn selection uses actual arena dimensions and walls, alive trail
segments and rider positions. A candidate needs an 85-unit boundary margin,
80 units of clearance, and a 300-unit forward corridor (one base-speed second).
Seeded sampling followed by a clearance-spaced grid is a bounded search, not an
exhaustive geometric solver. If it finds no safe candidate, the rider remains
dead and the client can retry; no unsafe fallback is chosen. Initial human
spawn uses the same allocator. This is snapshot safety, not spawn invulnerability
or a guarantee against future opponent motion. Bots use the
same allocator: a dead bot is placed again as the same entity after a four-second
delay; bots are never replaced.
