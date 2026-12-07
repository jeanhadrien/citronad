# Arena zones

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

Arena zones are marked areas in the arena that track riders inside them and
drive round events such as fortress conquest, shrinking rings, or reach goals.
They are the same in online matches and local games. Out of scope: rider
movement, trails and death ([mechanics.md](mechanics.md)), how zone events
score points or end rounds ([match.md](match.md)), visibility through fog
([fog.md](../../to_handle/fog.md)), and bot decision-making.

## Terms

- **App:** the Citronad client shown to a player.
- **Server:** the authoritative runner of an online room.
- **Zone:** a bounded area placed in the arena by the room's configuration.
- **Shape:** a zone's geometry, either a circle (center and radius) or a
  rectangle (two opposite corners).
- **Owner:** who a zone belongs to: a team, a single rider, or no one
  (neutral).
- **Occupant:** an alive rider whose head lies inside or on the boundary of a
  zone.
- **Attacker:** an occupant of an owned zone who does not belong to its owner.
- **Defender:** an occupant of an owned zone who belongs to its owner.
- **Progress:** a conquest zone's capture level, from empty to full.
- **Conquered:** the state of a conquest zone whose progress has reached full.
- **Attack rate, defend rate, idle regain rate, maximum rate:** the room's
  conquest settings for a zone.
- **Shrink rate, minimum radius:** the room's shrink settings for a circle
  zone.
- **Countdown, Playing, team, retire:** as defined in [match.md](match.md).
- **Rider, head, alive, arena, room setting, tick:** as defined in
  [mechanics.md](mechanics.md).

## Rules

### Shape, occupancy and lifetime

- **ZONE-1** A zone's shape, initial position, initial size, owner and
  behaviour MUST be room settings.
- **ZONE-2** A rider that is not alive MUST NOT count as an occupant of a zone.
- **ZONE-3** When **Countdown** begins, every zone MUST reset to its initial
  shape, initial owner and empty progress.
- **ZONE-4** A zone MUST NOT alter a rider's movement, steering, grinding or
  collision.

### Conquest behaviour

- **ZONE-5** If a room configures a conquest zone without an owner (neutral),
  then the room MUST refuse that configuration.
- **ZONE-28** If a rider who owns a conquest zone leaves the room mid-round,
  then the zone MUST keep that owner until the round ends.
- **ZONE-6** While in **Playing** and a conquest zone is not conquered, if the
  zone holds at least one occupant, then its progress MUST change each second
  by the number of attackers multiplied by the attack rate minus the number of
  defenders multiplied by the defend rate.
- **ZONE-7** Where a maximum rate is configured on a conquest zone, the
  positive change per second from ZONE-6 MUST NOT exceed that maximum rate.
- **ZONE-8** While in **Playing** and a conquest zone is not conquered, if the
  zone holds zero occupants, then its progress MUST decrease each second by
  the idle regain rate.
- **ZONE-9** A conquest zone's progress MUST stay between empty and full.
- **ZONE-10** While in **Playing**, when a conquest zone's progress reaches
  full, the zone MUST become conquered.
- **ZONE-11** When a conquest zone becomes conquered, the zone MUST emit a
  conquest event naming the attacking side with the most occupants inside (or
  no single conquering side if attacking sides are tied).
- **ZONE-12** While a conquest zone is conquered, its progress MUST NOT change
  for the rest of the round.
- **ZONE-13** While a conquest zone is conquered, it MUST NOT emit another
  conquest event for the rest of the round.
- **ZONE-14** Where a conquest circle zone is configured to shrink with
  progress, its radius MUST interpolate linearly from its initial radius at
  empty progress down to its minimum radius (or zero if none is set) at full
  progress, and MUST grow back if progress decreases.

### Shrink behaviour

- **ZONE-15** While in **Playing**, a shrinking circle zone MUST reduce its
  radius each second by the shrink rate.
- **ZONE-16** A shrinking circle zone's radius MUST NOT fall below its minimum
  radius.

### Entry and exit detection

- **ZONE-17** While in **Playing**, when an alive rider moves from outside a
  zone to being an occupant of that zone, the zone MUST emit an entry event
  for that rider.
- **ZONE-18** While in **Playing**, when an alive rider ceases to be an
  occupant of a zone while remaining alive (whether by moving outside or by
  the zone shrinking past it), the zone MUST emit an exit event for that
  rider.
- **ZONE-19** When an occupant dies or is retired inside a zone, the zone MUST
  NOT emit an exit event for that rider.

### Perception

- **ZONE-20** The app MUST draw every zone in the room from the zone state
  received from the server.
- **ZONE-21** Where a zone has an owner, the app MUST draw it in its owner's
  color.
- **ZONE-22** Where a zone is neutral, the app MUST draw it in a neutral
  color.
- **ZONE-23** Where a zone is a circle, the app MUST draw it as a ring of
  separated solid segments that rotates continuously around its center.
- **ZONE-24** Where a zone is a rectangle, the app MUST draw its boundary in
  the arena.
- **ZONE-25** While a conquest circle zone's progress is higher than empty,
  its ring MUST rotate faster as progress approaches full.
- **ZONE-26** While a conquest zone is conquered, the app MUST visually
  distinguish it as inactive or collapsed compared to an active zone.

### Network

- **ZONE-27** Where a match is online, the server MUST decide every zone's
  shape, owner, progress and events.
