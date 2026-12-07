# Match rules

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

Match rules govern how a room runs matches and rounds: match phases, teams,
arena walls, spawn layouts, scoring, round-ending rules, announcements and
what the app shows. A game mode is a room configuration built from these rules
and arena zones ([zones.md](zones.md)); individual modes are not specified
here. Out of scope: rider movement and death ([mechanics.md](mechanics.md)),
the brake ([brake.md](brake.md)), input transport and prediction
([netcode.md](../netcode.md)), fog ([fog.md](../../to_handle/fog.md)), ranked
ratings ([matchmaking-elo.md](../../to_handle/matchmaking-elo.md)), and bot
strategy.

## Terms

- **App:** the Citronad client shown to a player.
- **Server:** the authoritative runner of an online room.
- **Room:** a game session with one configuration of match, arena, physics and
  zone rules.
- **Mode name:** a display label set by the room for the game it plays.
- **Human:** a rider controlled by a player.
- **Bot:** a rider controlled by the room's AI.
- **Roster:** all riders currently in the room, alive or not, humans and bots.
- **Join order:** the order in which riders entered the room, from oldest to
  newest.
- **Team:** a named side with a color band to which riders are assigned.
- **Color band:** a narrow range of hues around a team's base color.
- **Retire:** stop an alive rider and clear its trail without recording a
  death.
- **Phase:** the current stage of a match: **Free**, **Break**, **Countdown**,
  **Playing**, **Wind-down**, or **Match over**.
- **Clock:** the remaining time shown for the current phase, where a limit
  applies.
- **Countdown duration, wind-down duration, end-screen duration, respawn
  delay:** the room's timing settings.
- **Announcement:** a short message broadcast by the room during play.
- **Round-end reason:** the label explaining why the last round ended.
- **Score:** a rider's or team's record for the current match (kills, deaths,
  round wins and points).
- **Scoreboard:** the overlay listing riders (and teams, where present) with
  their scores.
- **Trigger:** a condition or event checked during **Playing** (kill, team
  kill, zone conquest, zone entry, zone exit, last rider standing, last team
  standing, score target, time limit, or no humans left).
- **Action:** an effect executed when a trigger fires (add points, retire a
  rider or team, end the round, or post an announcement).
- **Rider, alive, dead, arena, placement, trail, death, killer, room setting,
  tick:** as defined in [mechanics.md](mechanics.md).
- **Zone, conquest event, entry event, exit event:** as defined in
  [zones.md](zones.md).

## Rules

### Match lifecycle

- **MATCH-1** While in **Free**, if the room does not meet its start
  requirement (enough riders, and at least one human where a human is
  required), then the match MUST stay in **Free**.
- **MATCH-2** While in **Free**, a human MUST be placed on join and MUST be
  allowed to respawn on request without delay.
- **MATCH-3** While in **Free**, every bot MUST stay retired.
- **MATCH-4** Where teams are enabled, the match MUST require at least one
  rider per team to start or continue past a **Break**.
- **MATCH-5** Where teams are absent and last-standing is enabled, the match
  MUST require more than one rider to start or continue past a **Break**.
- **MATCH-6** Where teams are absent and last-standing is disabled, the match
  MUST require at least one rider to start or continue past a **Break**.
- **MATCH-7** While in **Free**, when the start requirement is met, the match
  MUST enter **Break** and then **Countdown** for the first round of a new
  match.
- **MATCH-8** While in **Break**, every rider MUST be retired.
- **MATCH-9** Pending room setting changes, bot roster changes and team
  rebalancing MUST apply only during **Break**.
- **MATCH-10** When **Countdown** begins, the room MUST place every rider
  according to its spawn layout and reset every zone
  ([zones.md](zones.md) ZONE-3).
- **MATCH-11** While in **Countdown**, placed riders MUST be visible in the
  arena and the rider simulation MUST remain paused so no rider moves or
  leaves a trail.
- **MATCH-12** When **Countdown** ends, the match MUST enter **Playing** and
  resume the rider simulation on the same simulation tick for the server and
  predicting clients.
- **MATCH-13** While in **Playing**, when a round-ending action fires, the
  match MUST record the round winner (or draw) and MUST ignore further
  round-ending triggers after that tick.
- **MATCH-14** When a round ends and the wind-down duration is greater than
  zero, the match MUST enter **Wind-down** for that duration, during which
  riders continue moving and no further triggers fire.
- **MATCH-15** When **Wind-down** ends (or immediately on round end where the
  wind-down duration is zero), if more rounds remain and no match-ending
  condition is met, then the match MUST enter **Break** followed by
  **Countdown** for the next round.
- **MATCH-16** When the final round finishes (or a match-ending condition is
  met), the match MUST retire all riders and enter **Match over** for the
  end-screen duration.
- **MATCH-17** When **Match over** finishes, the match MUST enter **Break** to
  start a new match.
- **MATCH-18** If the last human leaves a room that requires a human, then the
  match MUST drop to **Free** and retire all bots.
- **MATCH-19** If the roster during **Break** or **Match over** does not meet
  the start requirement (MATCH-4, MATCH-5, MATCH-6), then the match MUST drop
  to **Free**.

### Respawns

- **MATCH-20** While in **Break**, **Countdown**, **Wind-down**, or **Match
  over**, the room MUST NOT spawn or respawn any rider.
- **MATCH-21** While in **Playing** with mid-round respawns disabled, the room
  MUST refuse respawn requests.
- **MATCH-22** While in **Playing** with mid-round respawns disabled, newly
  joined riders MUST wait unplaced until the next **Countdown**.
- **MATCH-23** While in **Playing** with mid-round respawns enabled, a dead
  human MUST respawn on request without delay, a newly joined human MUST be
  placed on join, and a dead bot MUST respawn after the respawn delay.
- **MATCH-24** If a room configuration disables mid-round respawns and defines
  no round-ending condition, then the room MUST refuse that configuration.

### Arena walls and spawn layouts

- **LAYOUT-1** A room MAY configure extra inner walls inside the arena; inner
  walls MUST block and grind riders like arena boundary walls
  ([mechanics.md](mechanics.md)).
- **LAYOUT-2** Inner walls MUST change only during **Break**.
- **LAYOUT-3** A room MUST support selecting its spawn layout from: random
  safe placement anywhere in the arena ([mechanics.md](mechanics.md) SPAWN-7),
  safe placement within each team's assigned region, or fixed team formations
  facing across the arena.
- **LAYOUT-4** Where a formation layout is configured, teammates MUST be
  placed at their team's starting offsets and cardinal heading
  ([mechanics.md](mechanics.md) SPAWN-5); any rider beyond the configured
  formation slots MUST fall back to safe placement in its team's region.

### Teams

- **TEAM-1** Teams MUST be optional; a room without teams plays free-for-all.
- **TEAM-2** Where teams are enabled, the room MUST configure more than one
  team.
- **TEAM-3** Where teams are enabled, every rider in the roster MUST belong to
  exactly one team.
- **TEAM-4** When a rider joins a room with teams enabled, the room MUST
  assign the rider to a team with the fewest riders.
- **TEAM-5** While in **Break** between rounds of the same match, if the
  largest and smallest teams differ by more than one rider, then the room MUST
  move the highest join-order rider from a largest team to a smallest team
  until no two teams differ by more than one rider.
- **TEAM-10** When a rider is moved between teams by TEAM-5, points that rider
  already earned MUST stay with its previous team and its personal score MUST
  stay with that rider.
- **TEAM-6** While in **Break** between rounds of the same match, if no two
  teams differ by more than one rider, then the room MUST NOT change any
  rider's team.
- **TEAM-7** When a new match begins during **Break**, the room MUST reshuffle
  and balance all riders evenly across teams.
- **TEAM-8** When a rider dies on a teammate's trail, the room MUST record a
  death for the victim and MUST NOT award a kill to the teammate.
- **TEAM-9** Where teams are enabled, the app MUST display each rider and its
  trail by shifting the rider's chosen color into its team's color band,
  keeping teammates distinguishable while keeping teams visually distinct.

### Scoring, rules and announcements

- **RULE-1** When a new match begins, all rider and team scores MUST reset to
  zero.
- **RULE-2** While in **Playing**, when a trigger fires, the room MUST execute
  its configured actions in order.
- **RULE-3** If opposing sides trigger a round win on the same tick (or the
  last remaining riders die on the same tick in a last-standing round), then
  the round MUST end in a draw with no winner.
- **RULE-4** When an announcement action fires, the app MUST display the
  announcement message on screen for all players in the room.
- **RULE-5** When a match ends, the match winner MUST be the side with the
  most points where the room awards points, or the most round wins otherwise
  (with a tie at the top resulting in no winner).

### Client display

- **UI-1** The app MUST render the room's mode name, phase, clock, teams,
  scores, zones, round winner, round-end reason, respawn availability and
  announcements solely from the live state sent by the server.
- **UI-2** While teams are absent, the scoreboard MUST list individual riders
  and their scores.
- **UI-3** While teams are present, the scoreboard MUST group riders by team,
  show each team's score, and show each rider's individual score under its
  team.
- **UI-4** While in **Wind-down**, **Countdown** (after a round) or **Match
  over**, the app MUST show the winner (or draw) and the round-end reason
  supplied by the server.
