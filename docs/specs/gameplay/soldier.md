# Soldier

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

When on-foot is enabled, a player whose rider dies during **Playing** continues
in the arena on foot as a soldier in first-person view, optionally armed with a
raygun, and can return as a rider by reaching a wall or shooting another
soldier. Out of scope: rider movement, rubber and placement
([mechanics.md](mechanics.md)), match phases, zones and standard respawns
([match.md](match.md), [zones.md](zones.md)), input transport and prediction
([netcode.md](../netcode.md)), bot behaviour, and visual or audio presentation
beyond camera perspective.

## Terms

- **Player:** a human or bot participant in the room.
- **Soldier:** a player's on-foot character in the arena.
- **On-foot:** a room setting that turns dying riders into soldiers.
- **Raygun:** a weapon carried by a soldier that fires an instant ray, toggled
  by a room setting.
- **Aim:** the direction a soldier looks and fires along.
- **Ammo:** the number of shots a soldier currently holds.
- **Shot:** a single instant ray fired by a soldier along the soldier's aim.
- **Reload duration:** a room setting for how long a soldier waits before
  firing again after hitting a rider.
- **Walk speed:** a room setting for the top speed of a soldier on the arena
  floor.
- **Splat:** contact between a rider's head and an alive soldier.
- **Rider, arena, wall, head, trail, placement, room setting, tick:** as
  defined in [mechanics.md](mechanics.md).
- **Phase, Free, Break, Playing, Wind-down, Match over:** as defined in
  [match.md](match.md).
- **Alive, dead, killer, retire:** as defined in [mechanics.md](mechanics.md)
  and [match.md](match.md), extended here to cover soldiers as well as riders.

## Rules

### Entry and camera

- **SOL-1** Where on-foot is enabled, when a human rider dies during
  **Playing**, that player MUST become an alive soldier at the rider's death
  position on the same tick.
- **SOL-2** While a player is a soldier, the player's camera MUST use a
  first-person view from the soldier's position along the soldier's aim.
- **SOL-3** A soldier MUST NOT leave a trail.

### Movement and collisions

- **SOL-4** While a soldier is alive, the soldier MUST be able to move in any
  horizontal direction across the arena floor up to the walk speed.
- **SOL-5** A soldier MUST NOT pass through a wall or a trail.
- **SOL-6** When a splat occurs, the soldier MUST die.
- **SOL-7** When a splat occurs, the rider MUST be the soldier's killer and
  MUST NOT be slowed or killed by the splat.

### Raygun

- **GUN-1** Where on-foot and the raygun are enabled, when a player becomes a
  soldier, the soldier MUST start with one round of ammo.
- **GUN-2** Where the raygun is disabled, a soldier MUST NOT fire.
- **GUN-3** While a soldier has zero ammo or is reloading, the soldier MUST NOT
  fire.
- **GUN-4** A soldier MUST NOT fire more than once in one tick.
- **GUN-5** When a soldier fires, the shot MUST travel straight along the
  soldier's aim and stop at the first wall, trail, rider or soldier it meets.
- **GUN-6** When a shot misses every rider and soldier, the firing soldier MUST
  spend its ammo and MUST NOT regain ammo during that on-foot life.
- **GUN-7** When a shot hits a rider, that rider MUST die with the firing
  soldier as its killer.
- **GUN-8** When a shot hits a rider, the firing soldier MUST keep its ammo.
- **GUN-9** When a shot hits a rider, the firing soldier MUST enter reload for
  the reload duration.
- **GUN-10** When a shot hits another soldier, that soldier MUST die with the
  firing soldier as its killer.
- **GUN-11** While in **Playing**, when a shot kills another soldier, the
  firing soldier MUST leave its soldier state and be placed as a rider at the
  nearest wall on the same tick.

### Returning as a rider and death

- **SOL-8** While in **Playing**, when a soldier reaches a wall, the soldier
  MUST leave its soldier state and be placed as a rider at that wall on the
  same tick.
- **SOL-9** When a soldier is placed as a rider at a wall (GUN-11, SOL-8), the
  placed rider MUST follow [mechanics.md](mechanics.md) SPAWN-1 through
  SPAWN-9, with its heading perpendicular to that wall and facing into the
  arena.
- **SOL-10** When a soldier dies, the player MUST become dead without becoming
  a soldier again and MUST follow the room's respawn rules
  ([match.md](match.md)).

### Match interaction

- **SOL-11** While a player is a soldier, that player MUST count as alive for
  round-ending triggers ([match.md](match.md)).
- **SOL-12** When the match enters **Break**, **Match over**, or **Free**,
  every soldier MUST be retired.

## Open questions

- **Wall death loop:** Accepted for now; no special offset or exemption is
  required when a rider dies facing a wall.
- **Unsafe wall placement:** If no safe placement exists at the target wall
  when GUN-11 or SOL-8 triggers ([mechanics.md](mechanics.md) SPAWN-8), does
  the soldier stay on foot, die, or get placed elsewhere?
- **Double deaths and scoring:** Rider death and soldier death each record a
  normal kill/death for now; tuning is deferred.
- **Inner walls and zones:** Do extra inner walls (`match.md` LAYOUT-1) block
  soldiers/shots or trigger SOL-8? Do soldiers trigger arena zones
  ([zones.md](zones.md))?
- **Teams:** Can a soldier shoot or be splatted by a teammate? (Bots do not
  become soldiers for now.)
