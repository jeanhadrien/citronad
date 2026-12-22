# Netcode

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

The netcode is how an online match is shared between one server and the
clients of its players: who decides what, how turns travel, what each client
receives, and what holds under loss, late joins, deaths and abuse. It applies
to every online room, desktop and browser. Out of scope: the simulation's own
rules, collisions and what a respawn resets
([mechanics.md](gameplay/mechanics.md)), whether a respawn
is accepted, rounds, retirement and the scoreboard's content
([match-rules.md](match-rules.md)), the brake as a mechanic and its held state
on the server ([brake.md](gameplay/brake.md)), which riders a player sees
([fog.md](fog.md)), the screens and how they show the connection
([menu.md](menu.md)), join tickets, accounts and the lobby's room list
([matchmaking-elo.md](matchmaking-elo.md)), the browser build and its hosting
([web.md](web.md)), and local games, which have no network.

## Terms

- **Player:** the person controlling a rider.
- **Rider:** a lightcycle in the arena, played by a human or a bot
  ([mechanics.md](gameplay/mechanics.md)).
- **Server:** the program that runs a room's simulation and decides its state.
- **Room:** one running server, as players find it and join it.
- **Ranked room:** a room that admits only players with a join ticket
  ([matchmaking-elo.md](matchmaking-elo.md)).
- **Lobby:** the service that lists rooms and that servers announce themselves
  to.
- **Client:** a player's app while it plays an online match.
- **Platform:** the desktop build or the browser build of the client.
- **Link:** one client as the server sees it, from the first packet the server
  receives from its address until the server closes it.
- **Hello:** the first message of a link: the client's build identity and the
  name the player asks for.
- **Admitted link:** a link whose hello the server accepted. Its client is an
  **admitted client**.
- **Capacity:** the most human riders the room admits at once.
- **Build identity:** the value client and server compare at the hello. It
  stands for the build, the default gameplay numbers and the room's tick rate.
- **Tick:** one step of the simulation. Ticks are numbered; a **server tick**
  is a tick as the server counts it.
- **Tick rate:** the number of ticks per second of a room.
- **Own rider:** the rider a client's player controls.
- **Opponent:** for a client, every rider other than its own rider, bots
  included.
- **Rider state:** everything the simulation reads or writes for one rider:
  position, heading, speeds, rubber, brake tank, alive or dead, life mark,
  trail, turn cooldown and contacts.
- **Confirmed state:** a rider state the server sent for a given tick.
- **Prediction:** the client simulating its own rider ahead of the server, with
  its player's inputs, before the server confirms them.
- **Rollback:** the client replacing a predicted rider state with the
  confirmed state of the same tick, then simulating again up to its current
  tick with the inputs it recorded.
- **Rollback limit:** the most ticks a client simulates again in one rollback.
- **Room settings:** the room's gameplay numbers, arena size and turn timing,
  as the server runs them.
- **Retired:** a rider the match took out of play, between rounds or during a
  break ([match-rules.md](match-rules.md)). A retirement is not a death.
- **Life:** the time a rider spends in the arena from one placement to its
  death or retirement.
- **Life mark:** the value that names one life of one rider.
- **Turn key:** a key bound to a left or right turn.
- **Keys taken:** as defined in [brake.md](gameplay/brake.md).
- **Press:** one key-down of a turn key while the keys are taken.
- **Turn command:** what travels for one press: its place in the order of the
  link's presses, its direction, its life mark and its intended tick.
- **Intended tick:** the tick at which the client's prediction applies a press.
- **Turn packet:** a packet from the client that carries turn commands.
- **Turn packet size:** a room setting: the most turn commands in one turn
  packet.
- **Turn queue:** the turns the server accepted for one link and has not run
  yet.
- **Turn queue size:** a room setting: the most turns in one turn queue.
- **Decided:** a turn command the server accepted into the turn queue or
  rejected on arrival.
- **Turn report:** the server's message to a client about its turn commands.
- **Turn interval:** the shortest time between two turns of one rider
  ([mechanics.md](gameplay/mechanics.md)).
- **Turn cooldown:** the part of the rider state that holds the turn interval
  after a turn.
- **Late window:** a room setting: how long after its intended tick a turn may
  still run.
- **Lead limit:** a room setting: how far ahead of the current server tick an
  intended tick may be.
- **Repeat time:** a room setting: how long after its intended tick a client
  keeps sending a turn command.
- **Respawn request:** the client's request to place its dead rider again,
  made with a brake key ([brake.md](gameplay/brake.md) BRK-21).
- **Respawn outcome:** the server's answer to one respawn request.
- **Trail change:** what one tick does to a trail: corners added at the head
  end, corners dropped at the tail end.
- **Look:** the color and shape a player chose for their rider.
- **Chat line:** a line of text a player sends to the room.
- **Kill line:** the server's line that tells the room about one death.
- **Server figures:** the server's tick time, rider counts, and one link's loss
  and data rates as the server sees them.
- **Late joiner:** a client admitted while its room has a match under way, in
  any phase of the match.
- **Ready:** the client's tick numbering is synchronized with the server, and
  the client has received the arena with the room settings and its own rider.
- **Silence timeout:** how long one side of an admitted link waits without
  hearing from the other before it ends the link.
- **Connection deadline:** how long a client waits to be ready after it starts
  to connect.
- **Allowance:** for one link and one kind of message, how many such messages
  the server takes in a fixed window of time.

## Rules

### Authority

- **AUTH-1** The server MUST decide the state of every rider, the arena and the
  match.
- **AUTH-2** A client MUST NOT change any state on the server other than
  through its player's inputs and the requests defined in this spec.
- **AUTH-3** The server MUST decide collisions and deaths from its own
  simulation only.
- **AUTH-4** The server MUST NOT simulate a tick again once it has simulated
  that tick.
- **AUTH-5** The server MUST NOT change a trail point laid in a past tick.
- **AUTH-6** The server MUST NOT undo a death.
- **AUTH-7** When the player presses a turn key, the client MUST show the own
  rider's turn without waiting for any answer from the server.
- **AUTH-8** A client MUST predict its own rider and no other rider.
- **AUTH-9** When a confirmed state differs from the client's prediction of
  the same tick, the client MUST do a rollback.
- **AUTH-10** A rollback MUST NOT send any message.
- **AUTH-11** A rollback MUST NOT turn presses into turn commands. A press made
  during a rollback MUST become a turn command on the next tick after it.
- **AUTH-12** If the client predicts the death of its own rider and the server
  does not confirm it, then the client MUST bring the rider back to life
  through rollback.
- **AUTH-13** While predicting tick T, the client MUST use as obstacles each
  opponent's newest confirmed state at or before tick T - 1.
- **AUTH-14** While predicting a tick, the client MUST use the own rider's
  predicted state at the start of that tick.
- **AUTH-15** While the client has no confirmed state for an opponent, its
  prediction MUST ignore that opponent as an obstacle.
- **AUTH-16** When a confirmed state equals the client's prediction of the
  same tick, the client MUST NOT do a rollback.

### Timing

- **TIME-1** The tick rate MUST stay the same for the whole life of a room, for
  the server and every client.
- **TIME-2** Every client tick MUST carry the number of the server tick it
  predicts.
- **TIME-3** While the client is ready, it MUST run ahead of the server by
  enough ticks that, on a link with no loss, a turn command arrives at the
  server before its intended tick.
- **TIME-4** The client's lead MUST follow the round-trip time and the jitter
  it measures.
- **TIME-6** A correction of the client's tick numbering MUST NOT, by the
  correction alone, make the client simulate any tick twice or skip any tick.
- **TIME-7** When the client corrects its tick numbering while turn commands
  are not yet decided, each of those presses MUST still run on the server
  exactly once and in press order.

### Turn delivery

- **TURN-1** Each press MUST make exactly one turn command, a press in the same
  direction as the previous one included.
- **TURN-2** A tick without a turn for it MUST NOT turn the rider.
- **TURN-3** The server MUST take a human rider's turns only from its turn
  commands.
- **TURN-4** A turn a client sends by any other means MUST NOT turn its rider.
- **TURN-5** The order of a link's presses MUST only grow while the link lasts,
  whatever the client discards.
- **TURN-6** The client MUST NOT give two presses intended ticks closer than
  the turn interval.
- **TURN-7** While the own rider's predicted turn cooldown runs, the client
  MUST hold the next press until the cooldown ends.
- **TURN-8** While the client has turn commands that are not decided, it MUST
  send all of them, oldest first, in one turn packet every tick.
- **TURN-9** While every turn command of the client is decided, the client MUST
  NOT send turn packets.
- **TURN-10** The client MUST stop sending a turn command when a turn report
  says it is decided, when its repeat time has passed, or when it holds a turn
  packet size of newer commands.
- **TURN-11** If a turn packet is lost and a later one arrives before the
  intended tick, then each command in it MUST run on the same tick as if no
  packet was lost.
- **TURN-12** The server MUST decide each turn command once, whatever the
  number of copies it receives.
- **TURN-13** The server MUST decide the commands it receives in press order.
- **TURN-14** If a turn command is missing from the turn packets the server
  receives while a later one is present, then the server MUST decide the later
  one without waiting for the missing one.
- **TURN-15** The server MUST run the accepted turns of one rider in press
  order.
- **TURN-16** The server MUST NOT run a turn on a server tick it simulated
  before it received the turn's command.
- **TURN-17** When an accepted turn arrives before its intended tick, the
  server MUST run it on its intended tick.
- **TURN-18** When an accepted turn arrives after its intended tick and within
  the late window, the server MUST run it on the first server tick it
  simulates after the arrival.
- **TURN-19** The server MUST NOT run two turns of one rider closer than the
  turn interval.
- **TURN-20** While the turn interval after the rider's previous turn runs, the
  server MUST hold the rider's next accepted turn.
- **TURN-21** When a turn command arrives and the turn interval after the
  rider's previous turn would push it later than the late window after its
  intended tick, the server MUST reject it as too soon.
- **TURN-22** If an accepted turn has not run by the end of the late window
  after its intended tick, then the server MUST reject it as too late.
- **TURN-23** If a turn command names another life than the rider's current
  one, then the server MUST reject it as stale.
- **TURN-24** If the rider is dead when its turn command arrives, then the
  server MUST reject the command as not alive.
- **TURN-25** If the link has no human rider, then the server MUST reject its
  turn commands as not eligible.
- **TURN-26** If a turn command's intended tick is beyond the lead limit, then
  the server MUST reject it as too far ahead.
- **TURN-27** If the link's turn queue holds the turn queue size, then the
  server MUST reject a new command as queue full.
- **TURN-28** If the rider dies or starts a new life between a turn's
  acceptance and its tick, then the server MUST NOT run that turn and MUST
  report it rejected.
- **TURN-29** The server MUST NOT drop a turn command without reporting it run
  or rejected.
- **TURN-30** When the server receives a turn packet, or runs or rejects a
  turn, it MUST send that client a turn report.
- **TURN-31** A turn report MUST say which commands are decided, all earlier
  commands included.
- **TURN-32** A turn report MUST carry the outcome the server reached most
  recently for that link.
- **TURN-33** The client's prediction MUST NOT wait for any turn report.
- **TURN-34** When a turn runs later than its intended tick, the client MUST
  correct its own rider through rollback.
- **TURN-35** The room's repeat time SHOULD be longer than its late window.
- **TURN-36** If a room's repeat time is not longer than its late window, then
  the workbench MUST warn about it and MUST NOT refuse it.
- **TURN-37** A held input (the brake, [brake.md](gameplay/brake.md)) MUST travel with
  each tick's input, and a later packet MUST repeat the held input of the
  ticks before it.

### Lives and respawn

- **LIFE-1** When a rider is placed in the arena, it MUST start a new life with
  a life mark that differs from every earlier life mark of that rider.
- **LIFE-2** A turn command or a respawn request made on an earlier link MUST
  NOT act on any life of a later link, whatever its life mark.
- **LIFE-3** If the server cannot make a life mark that differs from the
  rider's earlier ones, then it MUST refuse the new life.
- **LIFE-4** Rollback MUST restore the life mark with the rest of the rider
  state.
- **LIFE-5** Turn commands and respawn requests MUST carry the life mark of the
  life they were made in.
- **LIFE-6** When the own rider is replaced by another rider, or its life mark
  changes, the client MUST discard the presses it has not sent.
- **LIFE-7** When the menu opens, and when the client disconnects, the client
  MUST discard the presses it has not sent.
- **LIFE-8** The client MUST NOT discard or hold presses because its
  prediction shows the own rider dead.
- **LIFE-9** When the server places a rider, all of the rider's changes for
  that placement MUST reach a client together.
- **LIFE-10** The client MUST send a respawn request again until the server
  receives it.
- **LIFE-11** The server MUST handle a link's respawn requests in the order
  they were sent.
- **LIFE-12** The server MUST answer each respawn request with one respawn
  outcome: accepted, not eligible, no safe space, or wait for the next round.
- **LIFE-13** The server MUST accept a respawn request only for the dead human
  rider of the sending link, in the life the request names, and only when the
  match rules allow it ([match-rules.md](match-rules.md)).
- **LIFE-14** When a link disconnects, the server MUST drop its respawn
  requests that are not yet handled.
- **LIFE-15** The client MUST NOT predict a respawn.
- **LIFE-16** The client MUST show the own rider alive again only from the
  server's state.
- **LIFE-17** When the client receives a respawn outcome, it MUST show the
  outcome to the player.
- **LIFE-18** If a respawn request is refused, then the client MUST NOT send
  another until the player presses a brake key again.

### Replication

- **REP-2** The server MUST send every rider to every admitted client, whether
  or not fog hides that rider from the client's player ([fog.md](fog.md)).
- **REP-3** The server MUST send a piece of state to a client only when it
  changed since the value that client confirmed it received.
- **REP-4** If a client does not confirm a change, then the server MUST send
  that change again, or a newer value that replaces it, until the client
  confirms.
- **REP-5** All of one rider's changes of one tick MUST reach a client
  together.
- **REP-6** A client MUST NOT hold a confirmed tick in which a rider's trail
  and position come from different ticks.
- **REP-7** The own rider's state MUST be predicted and corrected by rollback.
- **REP-8** An opponent's state MUST be shown from its confirmed states, with
  no prediction.
- **REP-9** The room settings MUST reach a client no later than its own
  rider's first state.
- **REP-10** The client MUST simulate with the room settings the server sends,
  never with its own defaults.
- **REP-11** The room settings MUST change only while every rider is retired.
- **REP-12** A rollback MUST NOT simulate a tick with other room settings than
  the server used for that tick.
- **REP-13** A rider's name MUST NOT change while its link stays connected.
- **REP-14** When a rider's look changes, the change MUST reach every client,
  the rider's own client included.
- **REP-15** The match's status, the scores and the round-trip times MUST be
  sent without prediction ([match-rules.md](match-rules.md)).
- **REP-16** A lost packet MUST NOT delay the rider state changes sent after
  it.

### Trails

- **TRL-1** The size of a trail change on the wire MUST NOT depend on the
  length of the trail.
- **TRL-2** A tick that does not change a trail MUST NOT send anything for that
  trail.
- **TRL-3** After a client confirms a tick, its copy of each rider's trail
  MUST equal the server's trail at that tick.
- **TRL-4** If a client misses more trail changes than the server keeps for
  it, then the server MUST send that client the whole trail.
- **TRL-5** When a rider dies or is retired, every client MUST see its trail
  removed in the confirmed state of that tick.
- **TRL-6** When a rider starts a new life, its trail MUST hold none of the
  previous life's corners, for every client.
- **TRL-7** When a rider is removed from the room, its trail MUST disappear for
  every client.
- **TRL-8** A late joiner MUST receive each rider's whole current trail.
- **TRL-9** Rollback MUST restore a rider's trail with the rest of its rider
  state.
- **TRL-10** The data a client receives per second MUST grow with the number of
  riders and their turns, and MUST NOT grow with the length of the trails or the
  time since the client joined.

### Joining and the link

- **JOIN-1** The client MUST connect only when the player asks for it: from
  the room list, to a room on the same machine, or by a start-up setting.
- **JOIN-2** While the menu is open and the client is not connected, the client
  MUST look for rooms on the same machine.
- **JOIN-3** The client MUST list each room it finds on the same machine with
  its human rider count and its capacity.
- **JOIN-4** The first message of a link MUST be the hello. On a ranked room,
  the join ticket MUST come with the hello.
- **JOIN-5** Until the server accepts a link's hello, the server MUST NOT
  create a rider for that link.
- **JOIN-6** Until the server accepts a link's hello, the server MUST NOT send
  that link any game state.
- **JOIN-7** The server MUST answer each hello either with acceptance and the
  final name, or with a refusal and its reason.
- **JOIN-8** If the build identities differ in build or in default gameplay
  numbers, then the server MUST refuse the hello as a version mismatch.
- **JOIN-9** If the build identities differ only in tick rate, then the server
  MUST refuse the hello and name its own tick rate.
- **JOIN-10** When a hello is refused for its tick rate, the client MUST switch
  to the server's tick rate and send one more hello.
- **JOIN-11** If the second hello is refused, then the client MUST report the
  refusal and MUST NOT try again on its own.
- **JOIN-12** If the room's human riders fill its capacity, then the server
  MUST refuse the hello as full.
- **JOIN-13** Bots MUST NOT count against capacity.
- **JOIN-14** On a ranked room, the server MUST refuse a hello with no ticket,
  with a ticket it does not accept, or for an account that already plays in
  that room, each with its own reason
  ([matchmaking-elo.md](matchmaking-elo.md)).
- **JOIN-15** A client of any build MUST be able to read the refusal of a
  server of any other build.
- **JOIN-16** If a refusal is lost, then the server MUST send the refusal again
  until the client leaves or a linger time passes.
- **JOIN-17** The server MUST clean the name a player asks for: no control or
  invisible characters, every run of spacing made one plain space, a length cap,
  and a default name when nothing is left.
- **JOIN-18** The server MUST make each name differ from the name of every
  rider in the room, bots included, when compared without case and without
  spacing.
- **JOIN-19** On a ranked room, the account's name MUST replace the name the
  player typed, before the server makes it unique.
- **JOIN-20** Each client MUST see as its own rider only the rider its link
  controls, whatever the order in which riders and links appear.
- **JOIN-21** The server MUST derive which rider a message concerns from the
  link the message came on, never from the message's content.
- **JOIN-22** While a link is admitted, the client and the server MUST each
  send the other a sign of life at a fixed interval.
- **JOIN-23** If one side of an admitted link hears nothing from the other for
  the silence timeout, then that side MUST end the link.
- **JOIN-24** When the player leaves, the client MUST tell the server before it
  closes the link.
- **JOIN-25** When a client leaves, or the server ends its link, the server
  MUST remove its rider.
- **JOIN-26** If the client is not ready by the connection deadline, then it
  MUST give up and report the failure ([menu.md](menu.md) MAIN-4).
- **JOIN-27** The client MUST NOT show the match until it is ready.
- **JOIN-28** A late joiner MUST receive the current state of every rider, the
  arena, the room settings and the match's status.
- **JOIN-29** A late joiner MUST NOT need any change sent before it joined.

### Replay files

- **FILE-1** The server MUST give each recorded match ([replay.md](replay.md))
  a match id and MUST send it to every admitted client with the match status.
- **FILE-2** When a server records replays and a recorded match ends, the
  server MUST send its replay file of that match to every client admitted at
  that moment.
- **FILE-3** Sending a replay file MUST NOT delay turns, turn answers or state
  updates, and the next match MUST NOT wait for it. The server MUST limit the
  rate of all its file transfers together.
- **FILE-4** The memory a server holds to send replay files to one link MUST be
  bounded, and a link that closes mid-transfer, or that acknowledges nothing
  for 30 seconds, MUST free it.
- **FILE-5** A client MUST treat a received replay file as untrusted: it MUST
  bound its size and MUST NOT save it unless the whole file reads as that
  match's replay.
- **FILE-6** A client MUST take a replay file only for a match it has recorded
  for at least 10 seconds on this connection, and only once per match. Checking
  it MUST NOT stall a frame.

### Messages between players

- **MSG-1** The server MUST receive a client's chat lines in the order the
  client sent them, lost packets included.
- **MSG-2** Every admitted client MUST receive the server's chat lines and kill
  lines in the order the server sent them, lost packets included.
- **MSG-3** The server MUST clean each chat line: no control or invisible
  characters, every run of spacing made one plain space, and a length cap.
- **MSG-4** The server MUST label each chat line with the name and the current
  color of the sender's rider.
- **MSG-5** A client MUST NOT be able to choose the name or the color its chat
  lines carry.
- **MSG-6** When a rider dies, the server MUST send every admitted client a
  kill line with the victim, the cause, and the killer when another rider's
  trail killed the victim, each with its color.
- **MSG-7** The client MUST send its player's look after its hello and after
  every change.
- **MSG-8** The server MUST place a human rider with the newest look its link
  sent.
- **MSG-9** When a link sends a new look, the server MUST apply the look to the
  rider that link controls.

### Abuse bounds

- **ABUSE-1** The server MUST count, per link and per kind, these messages:
  turn packets, turn commands rejected on arrival, signs of life and leave
  messages, respawn requests, hellos and join tickets, chat lines, look
  changes and server figures requests.
- **ABUSE-2** If a link goes over one of its allowances, then the server MUST
  close the link.
- **ABUSE-3** The allowance of turn packets MUST follow the tick rate.
- **ABUSE-4** If a turn packet holds more commands than the room's turn packet
  size, then the server MUST close the link at once.
- **ABUSE-5** A copy of a decided turn command MUST NOT count against the
  allowance of rejected commands.
- **ABUSE-6** A copy of a decided turn command MUST NOT get its own turn report.
- **ABUSE-7** The memory the server holds per link MUST stay bounded, whatever
  the client sends or fails to confirm.
- **ABUSE-8** The server MUST bound the number of links waiting for a hello.
- **ABUSE-9** While that bound is reached, the server MUST close each new link
  on arrival.
- **ABUSE-10** If a link sends no hello within the silence timeout, then the
  server MUST close it.
- **ABUSE-11** The server MUST answer one link's signs of life at a bounded
  rate.
- **ABUSE-12** The server's answer to a search for rooms on the same machine
  MUST NOT be larger than the search message.
- **ABUSE-13** A search for rooms on the same machine MUST NOT leave a link on
  the server.
- **ABUSE-14** While a player's chat lines go over a burst and a refill rate,
  the server MUST drop the extra lines without closing the link.
- **ABUSE-15** If a chat line is longer than a raw size limit, then the server
  MUST drop it whole.
- **ABUSE-16** While a client has not asked for server figures, the server
  MUST NOT count that link's data for figures and MUST NOT send it figures.
- **ABUSE-17** When a client asks for server figures, the server MUST send that
  client its server figures once per figures period, until the client asks it
  to stop or the link ends.

### Determinism and build identity

- **DET-1** Given the same rider states, room settings and inputs, the client
  and the server MUST compute the same next tick, bit for bit, on every
  platform.
- **DET-2** The result of a tick MUST NOT depend on the order in which riders
  are processed.
- **DET-3** The predicted state MUST NOT depend on the wall clock or on
  randomness the server does not decide.
- **DET-4** Two builds that can simulate the same inputs differently MUST have
  different build identities.
- **DET-5** Two builds whose default gameplay numbers differ MUST have
  different build identities.

### Transports

- **NET-1** One server MUST accept clients of both platforms into the same
  match.
- **NET-2** Every rule of this spec MUST hold the same on both platforms.
- **NET-3** A lost packet MUST NOT delay turn commands or held inputs sent
  after it, on either platform.
- **NET-4** Every packet MUST fit within the largest packet that every
  supported browser accepts.
- **NET-5** If the server cannot open its browser port, then the server MUST
  keep serving desktop clients.
- **NET-6** Where the server has no certificate from a public authority, the
  server MUST make a certificate that browsers accept when they know its
  fingerprint.
- **NET-7** The server MUST announce its browser port to the lobby only while
  browsers can connect to that port.
- **NET-8** Where the server made its own certificate, the server MUST announce
  that certificate's fingerprint to the lobby with the browser port.
- **NET-9** Where the server made its own certificate, the server MUST exit to
  be restarted with a new certificate before that certificate expires.
- **NET-10** Past a soft age, the server MUST make that exit at the first moment
  no human is connected.
- **NET-11** At a hard age, earlier than the certificate's expiry, the server
  MUST make that exit whoever is connected.

### Presentation

- **SHOW-1** Drawing MUST NOT change any rider state.
- **SHOW-2** An opponent's turn MUST be drawn at the tick it happened, with no
  cut corner.
- **SHOW-3** Between two confirmed states, an opponent's head MUST move along
  its trail.
- **SHOW-4** When an opponent dies or starts a new life, its drawing MUST jump
  to the new state.
- **SHOW-5** The own rider MUST be drawn between its last two predicted ticks,
  never ahead of the newest one.
- **SHOW-6** When a rollback moves the own rider's head back along its trail,
  the drawn head MUST reach the corrected place over more than one frame.
- **SHOW-7** When a rollback moves the own rider's head forward or off its
  trail, when the own rider starts a new life, and when the client first sees
  the own rider, the drawn head MUST jump to the new state.
- **SHOW-8** When the own rider starts a new life far from its last place, the
  camera MUST reach the new place over more than one frame.

## Open questions

- No bandwidth budget is set: no target for the data each client receives per
  second, and no player cap derived from it. TRL-10 bounds the growth, not the
  amount. Touches REP and TRL.
- Should the client add a small input delay, or repair its own history from
  the turn report of a late turn, so that a late turn shows no correction?
  Touches TURN-34.
- A network outage longer than the repeat time loses turns (rejected, or never
  seen). Is that accepted, or must the client keep presses longer? Touches
  TURN-10 and TURN-22.
- A player whose round-trip needs a lead beyond the lead limit loses every
  turn as too far ahead. Is a lead limit that small for a room allowed, and
  what does the player see? Touches TIME-3 and TURN-26.
- Which values of the turn settings are valid (zero late window, zero repeat
  time, zero turn queue size)? Today only TURN-36 warns. Touches TURN.
- What does the client do when a correction needs more ticks than the rollback
  limit? Touches AUTH-9.
- The desktop transport has no authentication and no encryption: any address
  that sends a packet becomes a link. Must admission require a token issued by
  the lobby? Touches JOIN-4 and ABUSE-8.
- Reconnects have no rule: a ranked player whose old link has not timed out
  yet is refused as already playing (JOIN-14), and a returning player can get
  a suffixed name (JOIN-18). Should a reconnect take over the old link?
- The prediction uses opponents' confirmed states, about one round trip old,
  so the own rider can drive through an opponent's newest trail until
  corrected. Should the prediction extrapolate opponents? Touches AUTH-13.
- REP-2 sends hidden riders to every client, so a modified client can see
  through fog. Is that accepted while fog is an experiment?
- [matchmaking-elo.md](matchmaking-elo.md) says display names are not unique.
  JOIN-18 and JOIN-19 make an account's name unique in a room by adding a
  suffix. Which one holds?
- Does a late joiner get the chat said before it joined? Today it gets none.
  Touches MSG-2.

## Notes (non-normative)

Defaults today (the values live in `crates/shared`, `crates/server`,
`crates/client` and the room config; the rules hold whatever the values):

| Setting | Default |
|---------|---------|
| Tick rate | 120 Hz (official config: 60 Hz) |
| Late window | 12 ticks (100 ms at 120 Hz) |
| Repeat time | 48 ticks (400 ms at 120 Hz) |
| Lead limit | 64 ticks (Lightyear's own input lookahead) |
| Turn packet size / turn queue size | 16 / 32 commands |
| Sign of life / silence timeout / connection deadline | 1 s / 5 s / 10 s |
| Refusal linger | the client's leave, or 1 s |
| Links waiting for a hello | 32 |
| Allowances per second | turn packets 5 x tick rate; rejected turns 60; session, respawn, hello, figures 10; chat, look 20 |
| Chat soft limit | burst 4, refill 1 per second; 160 characters |
| Trail changes kept per client | 128 (about one second at 120 Hz) |
| Rollback limit | 100 ticks (Lightyear); settings hold at least 60 ticks |
| Own certificate | valid 14 days; soft age 288 h; hard age 332 h at most |

How the rules are met today, for orientation:

- Lightyear 0.31 over bevy_replicon 0.45. Turns are sequenced commands
  repeated in unreliable per-tick batches with a cumulative ack (`TurnBatch`,
  `TurnAck`; `crates/server/src/turns.rs`, `crates/client-session/src/input/`). The
  brake rides Lightyear's native input. The server overwrites humans' native
  turns every tick (TURN-3, TURN-4).
- `Trail` is diff-replicated (`replicate_diff`/`predict_diff`, `TrailDiff`): a
  snapshot goes out on spawn, death and a gap longer than the kept changes.
  Diffs depend on the vendored `lightyear_prediction` patch (`vendor/README.md`).
  Every sim component is written with `set_if_neq` (REP-3).
- Build identity is `PROTOCOL_ID` mixed with the tick rate. `PROTOCOL_ID` is
  the hand-bumped `PROTOCOL_VERSION` (25) mixed with every sim and turn timing
  constant. A logic change with unchanged constants needs a manual bump
  (DET-4). The hello pair is registered first so every build reads it
  (JOIN-15).
- Desktop uses raw UDP (`PORT`), browsers WebTransport (`WEB_PORT`), both as
  links of one Lightyear server entity (`crates/server/src/web.rs`). Packets
  are capped at 1024 bytes for Firefox (vendored `lightyear_transport`).
  Session, respawn and chat ride ordered-reliable channels; turns, acks and
  figures ride unreliable ones.
- End-to-end checks: `crates/nettest`. Measurements and open work:
  `NETWORK.md`.
