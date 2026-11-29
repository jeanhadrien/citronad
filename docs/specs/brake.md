# Brake

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

The brake lets a player slow their rider down, paid from a brake tank. It is a
core mechanic, the same in online matches and local games (see
[menu.md](menu.md)). Out of scope: speed, grinding, rubber and the minimum
speed ([core-gameplay-mechanics.md](core-gameplay-mechanics.md)), whether a
respawn is accepted ([match-rules.md](match-rules.md)), how inputs travel and
are predicted ([netcode-design.md](netcode-design.md)), which riders a player
sees ([fog.md](fog.md)), the Settings screens ([menu.md](menu.md)), brake
sounds, and bots braking.

## Terms

- **Player:** the person controlling a rider.
- **Rider:** a lightcycle in the arena (see
  [core-gameplay-mechanics.md](core-gameplay-mechanics.md)).
- **Cruise speed:** the rider's speed before the slowdown near an obstacle;
  grinding raises it and it returns toward base speed in open space
  ([core-gameplay-mechanics.md](core-gameplay-mechanics.md) §4).
- **Minimum speed:** the cruise speed below which no slowdown takes a rider
  ([core-gameplay-mechanics.md](core-gameplay-mechanics.md) §4).
- **Brake key:** a key bound to the brake. A player has one or more.
- **Keys taken:** the game takes the player's keys: no menu is open, no text is
  being typed and the window has the keyboard focus.
- **Holding the brake:** a brake key is down, and it went down while the keys
  were taken.
- **Brake tank:** the rider's brake resource, from empty to full.
- **Braking:** the rider is alive, its player is holding the brake and its
  brake tank is not empty.
- **Brake strength, drain rate, refill rate:** the room's brake settings.
- **HUD:** the in-game overlay that shows the player's own rider
  ([menu.md](menu.md)).
- **Brake gauge:** the HUD display of the player's own brake tank.
- **Brake light:** the visible mark on a rider that is braking.

## Rules

### Effect on speed

- **BRK-1** While a rider is braking, the brake MUST lower its cruise speed by
  the brake strength each second, the same amount at every cruise speed.
- **BRK-2** While a rider is braking, the brake's decrease MUST add to the
  changes from grinding and from the return toward base speed.
- **BRK-3** The brake MUST NOT take the cruise speed below the minimum speed.
- **BRK-4** While a rider is braking, the brake MUST act whether or not an
  obstacle is ahead, inside the rubber zone included.
- **BRK-5** While a rider is braking, its turns MUST keep the same turn
  interval and turn penalty as when not braking.
- **BRK-6** While a rider is not braking, the brake MUST NOT change the
  rider's speed.

### Brake tank

- **BRK-7** While a rider is braking, its brake tank MUST drain at the drain
  rate.
- **BRK-8** While a rider is alive and its player is not holding the brake,
  its brake tank MUST refill at the refill rate, up to full.
- **BRK-9** While a player holds the brake on an empty brake tank, the tank
  MUST stay empty.
- **BRK-10** When a rider is placed in the arena (first spawn, respawn, round
  start), its brake tank MUST be full.
- **BRK-11** When a rider dies, its brake tank MUST be empty.

### Room settings

- **BRK-12** The brake strength, the drain rate and the refill rate MUST be
  room settings, set and changed like the room's other gameplay numbers
  ([core-gameplay-mechanics.md](core-gameplay-mechanics.md)).
- **BRK-13** While the room's brake strength is zero, the brake MUST NOT
  change any rider's speed.
- **BRK-14** While the room's brake strength is zero, the HUD MUST NOT show
  the brake gauge.

### Input

- **BRK-15** When the player releases every brake key, the brake MUST stop.
- **BRK-16** When the keys stop being taken (the menu opens, text typing
  starts, the window loses the keyboard focus), the brake MUST stop, whatever
  keys are down.
- **BRK-17** A brake key that went down while the keys were not taken MUST NOT
  brake until it is released and pressed again.
- **BRK-18** The player MUST be able to choose their brake keys in the
  Settings, by the same rules as the turn keys.
- **BRK-19** The default brake key MUST be Space.
- **BRK-20** A key MUST NOT be both a brake key and a turn key.
- **BRK-21** While the player's rider is dead and the keys are taken, when the
  player presses a brake key, the app MUST request a respawn. The match rules
  accept or refuse it ([match-rules.md](match-rules.md)).
- **BRK-22** The respawn prompt MUST name the player's first brake key.

### Perception

- **BRK-23** When the player starts or stops holding the brake, their own
  rider MUST start or stop slowing as soon as a turn pressed at the same
  moment would show, with no wait for the server.
- **BRK-24** While the player's rider is alive and the room's brake strength
  is not zero, the HUD MUST show the brake gauge with the level of the brake
  tank.
- **BRK-25** While a rider is braking, the brake light MUST show on it for
  every player who sees the rider, its own player included.
- **BRK-26** While a rider is not braking, its brake light MUST NOT show.

### Network

- **BRK-27** In an online match, the server MUST decide whether a rider is
  braking and the level of its brake tank.
- **BRK-28** If the server stops receiving a player's input, then the server
  MUST keep that player's last received brake state until new input arrives.

## Open questions

- A brake key held when a new life starts (for example the press that asked
  for the respawn, still held): does the rider brake from the first tick of
  that life (as the rules read now), or only after the key is pressed again?
  Touches BRK-17 and BRK-21.
