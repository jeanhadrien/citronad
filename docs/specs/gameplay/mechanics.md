# Gameplay mechanics

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

The mechanics are the rules every rider follows in the arena: how it moves and
turns, the trail it leaves, how obstacles slow it, how grinding speeds it up,
how rubber keeps it in play, how it dies and how it is placed. They are the
same in online matches and local games. Out of scope: the brake
([brake.md](brake.md)), when riders are placed, retirement and whether a
respawn is accepted ([match-rules.md](../../to_handle/match-rules.md)), how
inputs travel, prediction, what happens between two ticks and determinism
across machines ([netcode.md](../netcode.md)), which riders a player sees
([fog.md](../../to_handle/fog.md)), and everything a player sees or hears of
these mechanics (HUD, death screen, sounds).

## Terms

- **Rider:** a lightcycle in the arena.
- **Tick, life, look:** as defined in [netcode.md](../netcode.md).
- **Room setting:** a value the room sets for its game.
- **Arena:** the rectangle riders ride in.
- **Wall:** one side of the arena.
- **Head:** the point at the front of a rider.
- **Heading:** the direction a rider moves in.
- **Ahead:** on the line that starts at a rider's head and follows its heading.
- **Beside:** on the line that starts at a rider's head and runs square to its
  heading, to the left or to the right. Each direction is one **side** of the
  rider.
- **Alive:** a rider in a life.
- **Dead:** a rider whose last life ended by its death, until its next
  placement.
- **Placement:** putting a rider in the arena at the start of a life.
- **Turn:** a change of a rider's heading, to the left or to the right.
- **Turn angle:** the angle by which one turn changes the heading.
- **Turn interval:** the shortest time between two turns of one rider.
- **Trail:** the line a rider leaves behind it.
- **Corner:** a point of a trail where its rider turned.
- **Tail end:** the oldest end of a trail.
- **Leg:** a straight part of a trail between two neighbouring points of the
  trail (tail end, corners, head). The **newest leg** ends at the head.
- **Trail length:** the length of a trail measured along it, from the tail end
  to the head.
- **Trail cap:** the longest trail length a rider keeps.
- **Obstacle:** a wall, or a part of a trail that blocks a rider.
- **Gap:** the distance from a rider's head to the nearest obstacle ahead.
- **Speed:** the distance a rider moves per second.
- **Cruise speed:** the speed a rider has when no obstacle slows it.
- **Base speed:** the cruise speed a rider has when it is placed.
- **Top speed:** the highest cruise speed.
- **Minimum speed:** the cruise speed below which no turn and no brake takes a
  rider.
- **Turn penalty:** the share of its cruise speed a rider keeps when it turns.
- **Fade rate:** the share of its distance from base speed that a cruise speed
  above base speed loses per second.
- **Recovery rate:** the share of its distance from base speed that a cruise
  speed below base speed loses per second.
- **Grind range:** the distance beside a rider within which an obstacle counts
  for that side.
- **Grinding side:** a side of a rider with an obstacle beside it within the
  grind range.
- **Grind:** the sum of what a rider's grinding sides give.
- **Grind gain:** how much cruise speed one unit of grind adds per second.
- **Wall share:** what a wall gives to a grinding side, as a share of what a
  trail gives.
- **Own-grind skip:** how many of a rider's newest legs give no grind to that
  rider.
- **Rubber:** a rider's resource, from empty to full. A rider whose rubber runs
  out dies (DEATH-1).
- **Full rubber:** the most rubber a rider holds.
- **Rubber cost:** the rubber a rider pays per unit of lost distance.
- **Rubber regain:** the rate at which rubber comes back.
- **Regain delay:** how long after losing distance a rider must go without
  losing distance before its rubber starts coming back.
- **Slowing gap:** the gap at which an obstacle ahead starts to slow a rider.
- **Rubber zone:** the stretch ahead of a rider's head, at least as long as its
  slowing gap.
- **Facing an obstacle:** a rider with an obstacle in its rubber zone.
- **Lost distance:** in one tick, the distance the rider would cover at its
  cruise speed minus the distance it moved.
- **Killer:** the rider credited with a death.

## Rules

### Room settings and time

- **ROOM-1** Every speed, rate, distance, length, duration, share and count
  this spec names, the arena's size included, MUST be a room setting.
- **ROOM-2** Every behaviour of this spec that unfolds over time MUST be the
  same in seconds at every tick rate, up to one tick.

### Arena

- **ARENA-1** The arena SHOULD be a rectangle.
- **ARENA-2** The walls MUST be obstacles for every rider.

### Movement

- **MOVE-1** While a rider is alive, it MUST move forward along its heading
  every tick.
- **MOVE-2** While a rider is alive and no obstacle is within its slowing gap,
  the rider MUST move at its cruise speed.
- **MOVE-3** A rider MUST NOT pass through a collidable obstacle, at any speed.
- **MOVE-4** A rider's head and trail MUST be the only parts of the rider that
  take part in collisions.
- **MOVE-5** A rider's look MUST NOT change any outcome of this spec.

### Turning

- **STEER-1** A turn MUST change the rider's heading by the turn angle.
- **STEER-2** The turn angle MUST be the same for every turn.
- **STEER-3** A rider MUST NOT turn more than once in one tick.
- **STEER-4** Two turns of one rider MUST be at least the turn interval apart.
- **STEER-7** A dead rider MUST NOT turn.
- **STEER-8** A turn made in one life MUST NOT act in another life of the same
  rider.
- **STEER-9** When a rider turns, its trail MUST get a corner where the rider
  turned.

### Trails

- **TRAIL-1** A rider trail MUST run from its tail end, through its corners, to its head.
- **TRAIL-2** While a rider's trail length is below the trail cap, the trail
  MUST grow by the distance the rider moves.
- **TRAIL-3** While a rider's trail length is at the trail cap, its trail shortens by the distance
 the head moved in that tick. (snake like)
- **TRAIL-4** While the trail shortens, its tail end MUST slide along its leg
  toward the next point of the trail.
- **TRAIL-5** When the tail end reaches a corner, that corner MUST leave the
  trail.
- **TRAIL-6** A rider's trail MUST be an obstacle for every other rider.
- **TRAIL-7** A rider's newest leg MUST NOT be an obstacle for that rider.
- **TRAIL-8** Every other leg of a rider's trail MUST be an obstacle for that
  rider.
- **TRAIL-9** An obstacle MUST block only along its exact extent, with no margin
  around it.

### Grinding

- **GRIND-1** While an obstacle is beside a rider within the grind range, that
  side MUST be a grinding side.
- **GRIND-2** A grinding side MUST give what its nearest obstacle beside it
  gives.
- **GRIND-3** What a grinding side gives MUST NOT depend on the distance of its
  obstacle within the grind range.
- **GRIND-4** A wall MUST give the wall share of what a trail gives.
- **GRIND-5** A rider's newest legs, as many as the own-grind skip, MUST NOT
  give grind to that rider.
- **GRIND-6** Every other leg of a rider's trail MUST give grind to that rider
  like a trail of another rider.

### Speed

- **SPEED-1** While a rider grinds, its cruise speed MUST rise by the grind
  gain times its grind.
- **SPEED-2** While a rider's cruise speed is above base speed, the cruise speed
  MUST return toward base speed at the fade rate.
- **SPEED-3** While a rider's cruise speed is below base speed, the cruise speed
  MUST return toward base speed at the recovery rate.
- **SPEED-4** The rise from grinding and the return toward base speed MUST add
  up.
- **SPEED-5** The cruise speed MUST NOT exceed the top speed.
- **SPEED-6** When a rider turns, its cruise speed MUST be multiplied by the
  turn penalty.
- **SPEED-7** When a rider turns, the turn MUST NOT take its cruise speed below
  the minimum speed.
- **SPEED-8** When a rider turns with a cruise speed already below the minimum
  speed, the turn MUST NOT lower its cruise speed.
- **SPEED-9** The minimum speed MUST NOT raise a cruise speed.
- **SPEED-10** An obstacle ahead MUST NOT change a rider's cruise speed.

### Rubber approach

- **APPR-1** While an obstacle is ahead of a rider, the rider MUST NOT reach it.
- **APPR-2** A rider's slowing gap MUST grow with its cruise speed.
- **APPR-3** While an obstacle is within a rider's slowing gap, the rider's
  speed MUST shrink as its gap shrinks.
- **APPR-4** A rider's speed MUST NOT exceed its cruise speed.
- **APPR-5** When a rider facing an obstacle turns, it MUST NOT touch the
  obstacle it faced.

### Rubber

- **RUB-1** Each tick, a rider MUST pay the rubber cost times its lost distance.
- **RUB-2** The rubber cost MUST shrink as the cruise speed grows.
- **RUB-3** A rider facing an obstacle at a higher cruise speed MUST run out of
  rubber sooner than the same rider at a lower cruise speed.
- **RUB-4** A rider with no lost distance in a tick MUST pay no rubber in that
  tick.
- **RUB-5** While a rider is alive, its rubber MUST come back at the rubber
  regain once the regain delay has passed since its last tick with lost
  distance, whether or not the rider grinds.
- **RUB-6** While rubber is coming back, the less rubber a rider has left, the
  more rubber MUST come back per second.
- **RUB-7** While rubber is coming back, however close to full rubber a rider
  is, some rubber MUST come back every tick until it reaches full rubber.
- **RUB-8** A rider's rubber MUST NOT exceed full rubber.

### Death

- **DEATH-1** When a rider's rubber runs out, the rider MUST die.
- **DEATH-2** An obstacle MUST NOT kill a rider other than by its rubber running
  out.
- **DEATH-3** A rider MUST NOT move after its rubber runs out.
- **DEATH-4** When a rider dies, its trail MUST be removed.
- **DEATH-5** While a rider is dead, its rubber MUST be empty.
- **DEATH-6** When a rider dies facing another rider's trail, that other rider
  MUST be its killer.
- **DEATH-7** When a rider dies facing a wall or its own trail, the death MUST
  have no killer.

### Placement

- **SPAWN-1** Every placement, the first one of a rider included, MUST follow
  the rules of this group.
- **SPAWN-2** When a rider is placed, its cruise speed MUST be the base speed.
- **SPAWN-3** When a rider is placed, its rubber MUST be full rubber.
- **SPAWN-4** When a rider is placed, its trail MUST be empty.
- **SPAWN-5** When a rider is placed, its heading MUST be parallel to a wall.
- **SPAWN-6** A placement MUST NOT change the rider's look.
- **SPAWN-7** A placement MUST leave the player enough time to react and steer
  clear before any obstacle could kill the rider.
- **SPAWN-8** If no place in the arena meets SPAWN-7, then the rider MUST NOT be
  placed.
- **SPAWN-9** A placed rider MUST follow every rule of this spec from the first
  tick of its life, with no protection from collisions.
