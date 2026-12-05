# Network & Simulation Architecture (Netcode)

Describes what is implemented; open work is in
`NETWORK.md`. Sections 1-6 at the end are the design rationale; where they
differ from the implementation described first, the implementation wins.

## Current Rust implementation

The client starts disconnected and connects on request: to a server detected on localhost
(`127.0.0.1:5000-5003`, see below), to a room from the server browser (rooms come from the
`server-manager` lobby; connecting uses the same entry point), or on startup
with `CITRONAD_AUTOCONNECT`. Menu visibility is separate from the connection
lifecycle: opening the overlay captures fresh gameplay input but does not stop
simulation or networking.
`crates\client\src\connection.rs` owns connect, readiness, timeout, and teardown;
`menu.rs` owns the overlay and `browser.rs` the room list.

Local discovery (`client/local_scan.rs`, `shared/probe.rs`, `server/probe.rs`):
while the menu is open and offline the client sends a 32-byte probe datagram
(`0xFF 'T' 'Z' '?'`, version, nonce) from a fresh loopback socket to each local
port every 1.5 s. The server sees it as the first payload of a new raw-UDP link,
answers with a 14-byte reply (protocol id, human count, capacity, nonce) and
closes the link in the same frame, before the transport parses it. The request
is never smaller than the reply, so a spoofed source cannot use it to amplify.
Old servers ignore it, so it needs no `PROTOCOL_VERSION` bump.

Raw UDP's local `Connected` marker does not prove a remote server is present.
An application heartbeat runs every second, with a 5-second liveness timeout
on both peers and a 10-second client connection/synchronization deadline.
Gameplay readiness additionally requires input timeline sync and replicated
arena/local-rider state. A leave message is flushed before client unlink;
server lease expiry handles dropped leave messages and abrupt exits.
Local rider readiness uses the replicated `Controlled` marker, not the
server-side `ControlledBy` relationship. Input-marker setup runs after replication
and tolerates either arrival order of `Player` and `Controlled`.
Admission is a hello handshake on `SessionChannel`: the client's first message
is `SessionHello { protocol, name }`; the server (`admission.rs`) answers
`HelloReply::Accepted { name }` (sanitized, de-duplicated) and only then spawns
the rider and starts replicating to the link, or `Rejected(VersionMismatch |
ServerFull)`. A raw UDP "connection" exists as soon as any packet arrives from
an address, so until the hello is accepted the link has no `ReplicationSender`,
at most `MAX_UNADMITTED_LINKS` (32) links may wait (extra ones are closed on
arrival), and links that never say hello are closed after the session timeout.
A rejected link is not closed in the frame the rejection is sent: it lingers
until the client's `Leave` arrives or 1 s passes, so the reliable channel can
retransmit a lost rejection (a rejected client otherwise ended on a
misleading timeout). What the hello compares is `PROTOCOL_ID`: the hand-bumped
`PROTOCOL_VERSION` mixed with a compile-time fingerprint of every constant in
`constants.rs` and the turn timing constants, so a physics retune changes the
id by itself (a test fails if a constant is missing from `SIM_CONSTANTS`; a
change to gameplay *logic* with unchanged constants still needs a manual bump).
The id covers the **compiled defaults** only. A room may run other values (its
config's `[physics]`, `[arena]`, `[net]`, or a hosted room's tuning, applied
between rounds): the server is authoritative and replicates them as `SimParams`,
`NetParams` and `ArenaSize` on the arena entity, so the prediction reads the
values the server uses, never its own. They change only while every rider is
retired (a break with at least 60 ticks left), so no re-simulated tick sees
other values than the server did; a client that joins mid-match gets the
current values with the arena (covered by `nettest/tests/tuned.rs`).
Admission also refreshes the link's `ClientVisibility` (`admission.rs`):
Lightyear computes the Predicted/Interpolated/Controlled visibility of a rider
only for links that already have a `ReplicationSender`, so a link still waiting
for its hello when another rider spawned would otherwise see that rider as its
own (`Predicted` + `Controlled`). Covered by `nettest/tests/ownership.rs`.
The hello messages are registered first in `register_protocol` so a mismatched
build can still decode the rejection. `Profile` is plain `replicate()` (name, color and shape in one component; a look change replicates)
because the name is final when the rider spawns.
The rider look is not: `PlayerColor` and `RiderShape` are plain `replicate()`
(neither predicted nor interpolated), so a change reaches every client, the
owner's own predicted rider included (`nettest/tests/look.rs`). The client sends
`SetLook { color, shape }` on `SessionChannel` right after its hello, then on
every change (coalesced to a few per second). It is registered last, to keep the
existing message ids stable. The server keeps the newest look per link
(`LinkLook`, drained by `collect_looks` before `handle_hello`), spawns the rider
with it and writes later changes to the rider the link owns; ownership comes from
the link, never from the message. Bots keep the default (Circle).
Names are stripped of control and invisible format characters (bidi overrides,
zero-width), exotic whitespace is normalized, and de-duplication compares a
case- and space-folded `name_key`.
Each link also has a `LinkBudget` (`budget.rs`) counting messages that a
well-behaved client sends rarely: turn batches, rejected turns, session and
respawn requests, chat messages, look changes, figure subscriptions, in
one-second windows. A link over its allowance is closed.
Server figures (`server/figures.rs`): a client whose performance overlay is at
`Full` sends `FiguresSubscription { on }` on `SessionChannel` (after its hello,
again on a reconnect, `on: false` when it leaves the level). The server marks
the link (`FiguresSubscriber`) and, once per stats period (1 s), sends each
subscribed admitted link a `ServerFigures` on the sequenced-unreliable
`FiguresChannel`: tick p50/p99 (µs), overruns, humans and bots, that link's
loss as the server sees it (basis points) and its payload bytes/s in and out.
All of it is read from `ServerStats`; only subscribed links have their bytes
counted or get a message, so an unsubscribed link costs nothing. Both messages
are registered last (protocol version 15).
Chat (`server/chat.rs`) uses an ordered-reliable `ChatChannel`: the client sends
`ChatSend { text }`, the server sanitizes it (`sanitize_chat`: no control or
invisible format characters, collapsed whitespace, 160 chars), labels it with
the name of the link's rider (never client-supplied) and broadcasts a
`ChatLine { name, color, text }` (the sender's current color) to every admitted link. A soft per-link leaky bucket
(burst 4, 1 message/s) silently drops excess messages; only a flood far above
a human rate (`Meter::ChatMessages`) closes the link.
The kill feed rides the same channel: each death in the sim's `DeathLog` goes out as
`KillLine { victim, victim_color, cause: Wall | OwnTrail | Trail { killer, color } }` (display
names, each with its rider's color) to every admitted link (`server/chat.rs::broadcast_kills`);
the client logs it as a system chat line in the theme's event color; it does not use the colors (protocol version 19). Registered last, protocol version 15.
This is basic lifecycle handling and abuse bounding, not authenticated
admission or a replacement for the hardening tracked in `NETWORK.md`.

### Transports

Native clients use raw UDP on `PORT` (5000). Browsers cannot, so the same
server also accepts **WebTransport** (QUIC/HTTP3 datagrams) on a second UDP
port (`WEB_PORT`, default 5001; `server/src/web.rs`). Both transports feed
**one** Lightyear server entity (`RawServer`): a WebTransport session becomes a
`LinkOf` child of it, so `RawConnectionPlugin` makes it `Connected` + `ClientOf`
and admission, sessions, turns, budgets and replication apply unchanged.
Two server entities do not work: `Replicate::to_clients` and
`PredictionTarget`/`InterpolationTarget` resolve their targets through a single
started `Server` entity, and native input handling uses `Single<.., Started>`.
The listener is opened by `web.rs` itself rather than lightyear's
`WebTransportServerIo`, which would bind the server entity's one `LocalAddr`
(the UDP port) and propagate a listener failure to the UDP server. Datagram
loss and ordering semantics are those of UDP, so the protocol is unchanged.

Certificates: browsers accept `serverCertificateHashes` only for ECDSA P-256
certificates valid for at most 14 days. Without `WEB_CERT`/`WEB_KEY` the server
mints one at startup (valid 14 days, backdated one hour), publishes its SHA-256 as `certHash`
(lowercase hex, no colons) to the lobby, and exits cleanly to be restarted by
its supervisor: after `WEB_MAX_UPTIME_HOURS` (default 288 = 12 days) at the
first moment no human is connected, or at the hard limit (soft + 24 h, at most
332 h; the certificate dies at 335 h) regardless. The room is announced with
`webPort`/`certHash` only while the listener is actually open.
With a CA certificate (`WEB_CERT`/`WEB_KEY` PEM) no hash is published or needed.
Session timing: QUIC keep-alive 1 s, idle timeout 10 s (the smaller of both
peers' values applies); the game-level session lease is independent.
The transport is raw UDP: no authentication or encryption, and a source address
is a "connection" as soon as one packet arrives (see `NETWORK.md`). Lightyear
0.28 runs at 120 Hz with the following simulation contract:

- `SimulationRole::Server` advances all players; the client role advances only
  `Predicted` players. Owning human clients predict their rider; other humans and
  bots use interpolation.
- Per-client components (`server/src/replicate.rs`, replicon visibility filters
  keyed on the owner's link): `Drive` goes only to the rider's owner (a bot's
  to nobody); `Grinding`, `Braking` and `SpeedMult` go to every client but the
  owner, whose prediction recomputes them (the server's older value would
  overwrite the local one). A client therefore reads a default `Drive` on any
  rider but its own. Covered by `nettest/tests/ownership.rs`.
- `Trail(Vec<DVec2>)` is player-owned state holding only what a client cannot
  infer: an anchor and the turn corners, oldest first. Corners and `Position`
  are `f64` (the rubber approach closes in by steps below `f32`'s
  resolution), so each costs 16 bytes on the wire instead of 8: twice the
  bytes of those two components. The head is the rider's
  `Position` and the tail is the point `TRAIL_MAX_LENGTH` back from it along
  the corners (`Trail::points(head, cap)` builds the geometry; walking back from the
  head makes it independent of corners behind the tail). Spawn stores one
  anchor, a turn pushes a corner, `step_riders` prunes corners wholly behind
  the tail once every head is final (after crossing stops), and death clears
  the vector. The component therefore changes on turns and prunes only.
  `simulate_players` writes it, like every other sim component, with
  `set_if_neq`: replicon sends whatever change detection flags, so an
  unchanged value rewritten through `Mut` would go out every tick (measured
  with two staircasing riders: 58 → 13 KB/s per client downlink,
  `nettest --test measure downlink_bandwidth_with_long_trails`). It is
  replicated as diffs (`replicate_diff`/`predict_diff`): a tick's change is a
  `TrailDiff` (the corner pushed, how many left the front), a few bytes
  whatever the trail's length. On the server `simulate_players` changes a
  replicated rider's trail only through `apply_diff`; spawn and death write it
  directly, which sends a snapshot, as does a client more than
  `HISTORY_LEN` diffs behind (measured with 7 riders at 120 Hz: 31 → 0.55
  kB/s for `Trail`; it relies on the vendored replicon's cursor fixes).
  Corners
  are replicated and predicted as one component, so turns and pruning roll back
  together instead of spawning untracked child entities.
- Both sides run `simulate_players` in `FixedUpdate`. Server bot respawns and
  input run before it. Client input writing precedes simulation.
  Each tick freezes obstacle geometry before advancing any rider, avoiding
  dependence on player iteration order.
- Client obstacles from nonpredicted opponents use confirmed trail, position
  and alive histories sampled at or before the preceding simulation tick
  (corners and head of one tick agree: replicon never splits an entity's
  mutations across messages and resends every change since the last ack). Opponents with
  unavailable history are omitted until history is available. Locally predicted
  obstacles use their live start-of-tick state.
- Direction, alive state, `Position` and `Trail` corners use step
  interpolation (the rendered head and the debug overlays read the render pose
  instead). The renderer rebuilds an opponent's trail from the confirmed
  `(Trail, Position)` snapshots around the interpolation time and applies
  `shared::polyline::interpolate_trail`: the head slides along the newer trail
  from where the older head was; when the older head is not on it (death,
  respawn) the trail steps at `t = 1` like the other components.
- Render smoothing is client-only and never writes sim components
  (`client/src/render/smooth.rs`). Each rider gets a `Rendered` pose (head +
  trail) built in `Update` (`RenderSet::State`, after Lightyear's interpolation,
  before every draw system and the camera). The own rider's head interpolates
  between the last two ticks by `Time<Fixed>::overstep_fraction()` (one tick of
  visual delay, no extrapolation). A rollback is measured at its end: the
  predicted head of the tick the rollback reached versus the corrected head of
  the same tick, along the trail. That distance becomes a lag (capped) the
  drawn head trails by; it decays once per frame (about 100 ms). It snaps if the
  predicted head is no longer on the trail or was ahead of the corrected head,
  and on life/alive change and first sight; a timeline resync only drops the
  lag. The camera follows the render head, easing for 0.2 s only after a large
  respawn jump.
- Human respawn uses a dedicated ordered-reliable `RespawnChannel`:
  `RespawnRequest { generation }` is sent client → server and a
  `RespawnReply { generation, outcome }` is returned to that connection.
  Requests carry no player ID, position or client-selected tick. Per-link
  receivers are drained after `MessageSystems::Receive` in `PreUpdate` into a
  server queue because Lightyear clears receivers in `Last`, even on frames
  without a fixed tick. The queue is processed before shared simulation in
  `FixedUpdate`, rechecking connected session ownership, dead human eligibility
  and generation. Accepted/no-space/ineligible outcomes are observable through
  replies and structured server logs. Disconnect invalidates queued requests.
- Matches (`docs/to_handle/match-rules.md`): the server's match runner runs after
  `resolve_deaths` in `FixedUpdate`, outside `simulate_players`, on every
  server. `handle_respawns` spawns joiners and accepts requests only when the
  match allows it, else answers `RespawnOutcome::WaitForNextRound`; the runner
  places every rider at a round start with the same reset as a respawn and a new
  `LifeGeneration` for humans. The match is shown through one replicated,
  non-predicted `MatchStatus` entity (reason in `protocol.rs`); it changes on
  transitions and once per second for the clock. Scores and human
  round-trip times (once per second) replicate on the riders in one `Standing` component.
  `PROTOCOL_VERSION` 12.
- An accepted respawn atomically resets the existing entity, not its control or
  replication targets. Serialized spawn allocation sees earlier allocations
  in the same tick. The life generation (inside `Life`) is replicated **and predicted**, so
  reconciliation/rollback restores it with movement state. Human turn variants
  carry that generation: a 128-bit value combining a server-generated random
  64-bit connection nonce with a 64-bit life counter. Thus old-session requests
  and turns do not normally match a reconnect, even when both riders are on the
  same life number. Counter exhaustion is denied rather than overflowing the
  nonce. This is a lifecycle discriminator, not transport authentication.
  Old buffered/in-flight turns and untagged human turns are ignored. Bots keep
  untagged turns. Input histories are not erased: rollback can still replay
  the corresponding earlier life.
- Physical turns are accepted only for a ready local rider, and the live queue
  is cleared when the observed rider entity or its life generation changes, on
  the menu, and on disconnect. It is *not* cleared by the rider being dead:
  `Life::alive` is predicted, so the local rider can be dead only because the
  prediction disagrees with interpolated opponent trails while the server still
  has it alive, and dropping presses then would turn that misprediction into a
  real crash. Presses keep flowing and the server answers `NotAlive` if the
  rider really is dead (a respawn changes the generation, which drops anything
  queued for the old life). Fresh fixed-tick writing and live-queue lifecycle
  processing never run against rollback state; keyboard collection can continue
  using the last fresh observed state. Respawn is not locally predicted: the
  overlay waits for authoritative replication. Predicted death may be corrected
  or precede authoritative death; an early request can be denied and requires a
  new keypress. Confirmation, denial and no-safe-space states have visible prompts.

Safe spawning checks a current-geometry corridor, not future moving opponents.

### One-shot turn delivery (implemented and exercised by `crates/nettest`)

Every physical press is one `TurnCommand { seq, direction, generation, tick }`.
Lightyear's native `PlayerInput` path still runs (it feeds client prediction,
rollback replay and the input buffer), but the server ignores its turn for
humans.

**Held brake.** The brake ([brake.md](brake.md)) is a held state, not a
press: it rides the native `PlayerInput` as a per-tick flag, and the server
reads it from Lightyear's input buffer for humans too. Every input message
carries the last ticks of input, so a lost packet is covered by the next one,
and a missing tick repeats the previous flag (the brake stays held, BRK-28).
A brake change that arrives after its tick acts late on the server and the
client corrects it with a normal rollback, as a late turn does. The brake
tank bounds what a client can gain from its flag.
Commands travel as repeated, unreliable `TurnBatch` messages (below), not on a
reliable channel.

- **Client** (`read_keyboard`, FixedPreUpdate): pops at most one queued press
  per fixed tick into the predicted `ActionState` and, in the same system, puts
  the command in the `TurnOutbox`. `tick` is `LocalTimeline.tick() + input_delay`,
  i.e. the tick the prediction itself applies the turn at (the formula
  Lightyear's input buffering uses). `seq` is assigned at that moment and is
  monotonic for the connection; menu/death queue clears never rewind it.
  Rollback never runs the writer: replays take inputs from Lightyear's recorded
  history, send nothing and consume no keyboard events.
- **Redundant delivery** (`input/outbox.rs`): `send_turn_batch` (PostUpdate,
  before `MessageSystems::Send`) sends, at most once per client tick and only
  while the outbox is non-empty, a `TurnBatch` holding *every* command the
  server has not yet reported decided (oldest first, at most
  `TURN_BATCH_MAX` = 16) on the unreliable `TurnChannel`. A lost packet is
  therefore repaired by the next tick's packet (8.3 ms later) instead of a
  reliable resend a round trip and a half later, and a late command is never
  stuck behind an earlier lost one. A command is dropped from the outbox when
  acknowledged, 48 ticks (400 ms) after its stamp (the server would reject it
  `TooLate` anyway), or when 16 newer ones push it out. Cost: an undecided
  30-byte command is sent every tick, about 3.6 KB/s while outstanding, i.e.
  roughly 0.5 KB per press at 150 ms RTT (until its ack returns); nothing is
  sent while the outbox is empty.
- **Timeline resync.** A Lightyear resync (`SyncEvent<InputTimelineConfig>`)
  relabels ticks by `tick_delta`; nothing is re-simulated. Stamps are labels
  on that timeline, so `follow_timeline_resync` (an observer, same event as
  Lightyear's own `update_ticks`) shifts every undecided command's stamp by the
  delta and forgets which tick a batch last went out on. That keeps the age
  prune (`now - stamp <= 48`) honest and puts commands the server has not yet
  seen on the label their prediction now has. A command the server already
  decided keeps its old stamp there (the shifted copies are dropped as
  decided) and runs once, at that old label, as a late/early turn would:
  client and server disagree for that tick and a normal rollback follows. A
  copy sent before the resync can also overtake a later shifted one; whichever
  arrives first decides the seq. Either way each press executes exactly once
  and in seq order (the server schedules by seq with a per-rider tick floor,
  so a smaller stamp after a backward jump just waits for the floor). Acks
  (`received_below`, `Applied { server_tick }`) are seq- or server-labeled and
  need no shift. Covered by `timeline_resyncs_mid_script_lose_and_duplicate_no_turn`
  (nettest, resync forced with a `SyncEvent` while commands are in flight) and
  the outbox unit tests.
- **Timeline.** The client's `LocalTimeline` is driven by `InputTimeline`,
  which targets `server + RTT/2 + 4*jitter + 1 tick (client margin) + 1 tick
  (server input pipeline) + sync error margin`. It is the same tick count the
  server uses: the native input buffer on the server holds the matching
  `TurnXFor(generation)` at exactly the tick the command claims (checked on every
  command of the clean-link scenario; on impaired links the harness checks that
  each command's tick equals the tick the client predicted the turn at).
- **Server** (`turns.rs`): `collect_turn_commands` (PreUpdate) decides the
  commands of each batch in ascending seq and queues the accepted ones in the
  per-link `TurnQueue`; `apply_turn_commands` (FixedUpdate, before
  `simulate_players`) writes every human rider's `ActionState` each tick:
  `None`, or the one turn due. Execution tick = `max(intended, previous turn's
  tick + interval)` (the Arena's replicated `TurnInterval`), so turns run in
  order, never closer than the minimum turn interval, and a turn that arrives
  early waits for its tick. A command the interval would push more than the
  late window past its stamp is rejected `TooSoon`; a due turn whose rider is
  still in its predicted cooldown (`Drive::cooldown`; the previous one ran late) waits. The
  client takes a press off its queue only once the predicted cooldown is over,
  so its stamps are an interval apart and agree with the prediction.
- **Exactly once, gaps, reordering.** `next_seq` is the dedup watermark: every
  seq below it is *decided* (queued or rejected, rejections included, so the
  client stops resending them). A resent copy of a decided command is dropped
  without a log entry, a reply or any budget cost. A batch always contains all
  the commands its sender still considers undecided, and the client prunes only
  a prefix (on acknowledgement, age or overflow), so a batch holding seq `n+1`
  holds `n` too unless the client deliberately gave `n` up (it was far too old
  to run). The server therefore does not wait for gaps: it skips them. A later
  seq arriving first cannot make an earlier one a duplicate, because they ride
  in the same batch and the batch is processed in ascending order; an old batch
  arriving late only holds decided seqs. (A seq that was given up and arrives
  later anyway, in an older packet, is a copy of a decided seq as well.)
- **Turn timing is a room value.** `late_window_ticks`, `max_lead_ticks`,
  `queue_cap`, `batch_max` and `resend_ticks` are `shared::NetParams`, a
  replicated component on the Arena (config `[net]`, the workbench Match
  tab), written only at a break, when no turn in flight matters. The server's
  `collect_turn_commands` / `apply_turn_commands` read them from the Arena
  (the compiled defaults without one) and hand them to the `TurnQueue`; the
  client's `follow_room_net` copies them into the outbox (size, resend age) and
  the stamp memory (2 batches). The `TURN_*` numbers quoted here are the
  defaults; they satisfy `resend > late window` (a const assert tests the
  defaults only; a room that breaks it gets a hint in the Match tab, never a
  refusal). `TurnBatch` is a plain `Vec`: `batch_max` is a server check and an
  outbox size, with no structural wire limit below it. Lightyear's input
  lookahead (64 ticks, a private const in `lightyear_inputs::server`) bounds the
  native input stream, not `TurnCommand`s; a `max_lead_ticks` above it only
  gets a hint.
- **Late turns.** A turn due at tick `d` that the server only sees afterwards
  runs on the first tick it can if `now - d <= TURN_LATE_WINDOW_TICKS` (12 =
  100 ms, shifting the corner by at most 36 units, and costing the client one
  rollback); beyond that it is rejected (`TooLate`). The server never rewrites
  a simulated tick. Tick distances use Lightyear's wrapping `Tick` subtraction.
- **Validation.** Commands are rejected at receipt for a stale life
  (`StaleLife`), a dead rider (`NotAlive`), a missing rider (`NotEligible`), an
  intended tick more than `TURN_MAX_LEAD_TICKS` (64, Lightyear's own
  native-input bound) ahead (`TooFarAhead`), or a full queue of
  `TURN_QUEUE_CAP` (32, `QueueFull`). Execution never precedes receipt, so
  backdating a tick gains nothing; at worst it makes the turn look late. Queued
  turns are rejected again at execution if the rider died or respawned in
  between. Queue state lives on the link entity and dies with the connection.
- **Double turn.** The overwrite of `ActionState` is unconditional for every
  `Human` rider, every tick. A client that writes native turns without
  commands is delivered into the server's input buffer (the harness sees it
  there) and never turns the rider.
- **Acks** are diagnostics plus the "stop resending" signal, and are bounded
  by construction. `send_turn_acks` (PostUpdate) sends at most one `TurnAck
  { received_below, newest }` per link per frame on an unreliable, sequenced
  channel, whenever a batch arrived (even an all-duplicate one, so a lost ack is
  repaired by the next batch) or a verdict changed. `received_below` is
  cumulative; `newest` is only the latest execution/rejection since the last
  ack (older verdicts are skipped). Nothing is buffered per command, so a
  client that never acknowledges anything cannot make the server queue replies.
  Prediction never waits for acks. The client does not yet use
  `Applied.server_tick` to repair its own history of a late turn: a late turn
  costs one ordinary state rollback.
- **Abuse bounds** (`budget.rs`): a link sending more than 600 turn batches per
  second (5x the legitimate 120), more than 60 turn commands rejected on
  receipt per second, or more than 10 session or respawn requests per second
  is closed. Oversized batches (> 16 commands) close the link at once.
  Session heartbeat replies, which ride a reliable channel, are limited to one
  per 0.5 s per link, and the respawn channel is budgeted like the session one.

Measured arrival margin (server tick at receipt minus the client's intended
tick; a command is on time while this is <= -1, because the receipt tick is the
last one already simulated; e.g. -4 = 4 ticks of slack), with redundant
delivery. 40 presses per profile (`measure.rs`, staircase of 16-tick steps),
real UDP loopback, Lightyear's receive-side conditioner on both ends (RTT split
evenly; jitter is uniform +/- per direction). The margin is that of the *first
copy* to arrive, which is why the jitter tail shrank: every tick sends a fresh
copy through an independent draw of the jitter:

| Profile (RTT / jitter / loss) | min | p50 | p95 | max | Late (>= 0) | Rejected | Rollbacks |
|-------------------------------|-----|-----|-----|-----|-------------|----------|-----------|
| 0 ms / 0 / 0%                 | -4  | -4  | -3  | -3  | 0 of 40     | 0        | 0         |
| 0 ms / +-5 / 0%               | -4  | -4  | -3  | -3  | 0 of 40     | 0        | 0         |
| 50 ms / +-10 / 0%             | -7  | -6  | -5  | -4  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 0%            | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 3%, run 1     | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 3%, run 2     | -9  | -7  | -5  | -3  | 0 of 40     | 0        | 0         |
| 150 ms / +-20 / 3%, run 3     | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 100 ms / +-30 / 5%            | -9  | -7  | -5  | -4  | 0 of 40     | 0        | 0         |
| 250 ms / +-50 / 0%            | -11 | -8  | -5  | -3  | 0 of 40     | 0        | 0         |

Every command also executed exactly on its intended tick (lateness 0) in every
row. For comparison, the same harness with the previous ordered-reliable
channel (60 presses per profile) gave: 150 ms / +-20 / 3%: max +23 ticks, 4
late, 2 beyond the window and rejected (a second run: max +19, 1 rejected);
100 ms / +-30 / 5%: max +11, 2 late; 250 ms / +-50 / 0%: max 0, 4 late, 5
rollbacks. The headline: a lost packet used to delay every later turn by about
one resend round (13-23 ticks at 150 ms RTT); it now costs nothing visible.

Server loop wait. Decision: the server wakes once per fixed tick, at deadlines
aligned to the fixed timestep (`run_per_tick` in `server/src/lib.rs`), so each
frame runs one `FixedUpdate`. It no longer polls at 1 kHz. Reasons: turn
commands are consumed only at the tick; the server sends nothing between ticks
and never sends ack-only packets, so packet-ack RTT samples already include the
wait for the next tick's outgoing packet; replication goes out on tick frames
only; the UDP socket is drained until `WouldBlock` each frame, so the OS receive
buffer only has to hold one tick of traffic (the GCE deploy raises
`net.core.rmem_default`). Only a first reply (hello, chat, turn ack) can wait up
to one tick. The per-frame overhead of the 1 ms loop (every schedule and every
link's transport work, ~1000 times a second) dominated server CPU.

Evidence from the earlier 1 ms loop (`NETTEST_SERVER_WAIT_US` emulates a wait in
`measure.rs`; set it to the tick in microseconds for the shipped behaviour; idle
CPU is the release server binary with bots and no players on a Windows dev box,
20 s sample; the VM's flat-out loop was 160%). The arrival margin counts server
ticks, which catch up, so it barely moves with the wait:

| Wait | Idle CPU (% of a core) | 0 ms RTT arrival margin min / p50 | 250 ms RTT min / p50 |
|------|------------------------|-----------------------------------|----------------------|
| none (flat out) | 98 | same as 1 ms (the old harness) | same as 1 ms |
| 1 ms (old) | 2.2 | -4 / -4 | -12 / -8 |
| 2 ms | 2.7 | -4 / -4 | -11 / -8 |
| 8.33 ms (1 tick) | 1.3 | -5 / -4 | -13 / -9 |

The table above these rows is from the harness updating the server every ~1 ms.

One run per row (three for the 3% profile), unseeded conditioner, so lossy and
jittery rows vary from run to run; the conditioner drops packets independently,
so a long burst of consecutive loss is not covered (nor an outage longer than
the 400 ms the client keeps repeating a command for). The CI test
`redundant_turns_keep_every_press_on_time_at_150ms_and_3_percent_loss` asserts
no rejection and at most 2 late turns of 40 at that profile. The earlier 60-press
version of this table was recorded before the staircase scenario was shortened:
after the arena retune, 60 steps leave the arena and end the run.

The premise that no-input-delay makes every turn late was wrong: it makes the
client lead the server by roughly one-way delay plus 4-9 ticks of margin, and
clean links deliver 100% of turns early. Previously the stamp was taken at
press time in PreUpdate (about one tick earlier than the pop tick, and wrong
for every press after the first in a same-frame burst).

Verified by the harness (`cargo nextest run -p citronad-nettest`, about 80 s): exact
execution tick and zero rollbacks on a clean link, with client-predicted and
server poses identical at every tick; exactly-once, in-order, never-early
execution and explicit fates under 3% loss and jitter; no rejection at 150 ms /
3% loss; the late window (execution ~6 ticks late, and a `TooLate` rejection
~26 ticks late); native-input cheating; menu swallowing without sequence gaps;
forced client rollback replay; death/respawn and reconnect without turn
leakage; a flooding client (rejected commands, or duplicate batches) being
disconnected while another client plays on; twenty copies of one command being
one decision; no replication and a bounded link count for spoofed peers;
rejection delivery with 8 clients at 30% loss each way.

### Lightyear 0.28 facts this design relies on

- `LocalTimeline` on the client is driven by `InputTimeline`; the native input
  buffer is stamped with the same tick numbers; the server applies native
  inputs in `FixedPreUpdate` with a repeat-last-input fallback (hence the
  unconditional overwrite for humans); native messages more than 64 ticks
  ahead are dropped (`TURN_MAX_LEAD_TICKS` matches).
- A timeline resync is a relabel, not a rewind. `InputTimeline` emits a
  `SyncEvent` on the first sync (about +45 ticks) and again whenever its error
  exceeds `max_error_margin` (a -11 tick jump was seen at 150 ms / 3% loss
  shortly after joining, when lost pings skewed the estimate). The rider keeps
  simulating forward; only tick labels jump, and Lightyear shifts its
  prediction and input histories by the same delta. No turn runs twice. A
  backward jump makes client and server differ for that tick label, so a normal
  rollback follows. The nettest client trace and the turn outbox both follow
  the event (see "Timeline resync" above).
- Rejected alternatives for late commands: a strict deadline (reject anything
  after its intended tick) discards physical presses under jitter; server
  rewind is out of scope. The bounded late window (12 ticks, 100 ms) is a
  measured but untuned default.

Collision is against zero-thickness, start-of-tick segments. Swept front clearance
prevents crossing that geometry; a second pass sweeps every rider's movement of
the tick against the others', resolving same-tick crossings and head-on
meetings (see `docs/to_handle/core-gameplay-mechanics.md`, "Rust collision
timing"). Multiplayer rollback and contact behavior still require runtime
playtesting; compilation alone does not establish network correctness.

## 1. Agreed Authority Model (2026-10-01)

The objective is to create a highly responsive network action game. To achieve this, **the client must never wait for the server to validate an action before displaying a response.**

- **Client Prediction:** The player hits a button, the player sees an immediate response.
- **Server Authority:** The client has zero simulation authority other than providing their inputs. The server remains the absolute source of truth to prevent cheating and resolve conflicts.
- **Forward-only Server:** Late commands do not rewind the world, rewrite past trails, or reverse authoritative deaths. Full server rollback and shooter-style historical hit testing are outside the turn-delivery design.
- **Mispredictions:** The client restores authoritative state and replays historical inputs. This is client rollback, not server rollback. Corrections can still be visible; immediate prediction does not guarantee agreement.
- **One-shot Turns:** Every physical press is a distinct ordered command, including repeated turns in the same direction. Missing input must never create another turn. Normal movement and collision handling continue when no new turn is available.

The authority model is agreed and one-shot delivery is implemented (see "One-shot
turn delivery" above): turns execute at their intended tick when they arrive
in time and later only within a bounded window, never rewriting a simulated
tick. Client-predicted death can be corrected without reversing a server death.
See `NETWORK.md` for what remains open.

## 2. Simulation Fundamentals

Client and server share a fixed-tick simulation. Cross-platform determinism and
impaired-network behavior still require verification.

- **Fixed Timestep:** Both client and server simulate at the session's tick rate, 120 Hz by default (approximately 8.33 ms per tick). The rate is a property of a session (`shared::TickRate`: the server's `[session] tick_hz` or `CITRONAD_TICK_HZ`, the client's `CITRONAD_TICK_HZ` or the workbench's "Restart room"). The hello's id mixes the rate, so a client at another rate is refused with the server's rate; it then tears the link down, switches to that rate (`client::set_tick_rate`) and dials again once (`connection::rejoin`; the join ticket still holds, as the server checks the build and the rate first). The official config runs at 60 Hz. Lightyear's `SetTickDuration` retimes only `Time<Fixed>`; the `TickDuration` resource every timeline reads is overwritten by hand (`client::set_tick_rate`), verified by `nettest/tests/rate.rs` (60 Hz client and server, rollback-free). Late window and resend follow the rate in seconds (0.1 s, 0.4 s).
- **Accumulator Pattern:** The game loop translates variable render frames into fixed simulation ticks using an accumulator with rollover and remainder
- **ECS Integration:** Gameplay runs in Bevy `FixedUpdate`, not variable-rate `Update`. Fixed stepping alone does not guarantee identical outcomes when available inputs or collision geometry differ.

## 3. Time Synchronization & Client Lead

During synchronized play, the client's prediction timeline runs **ahead** of
the server so inputs arrive before their intended simulation tick.

Lightyear drives the client's `LocalTimeline` from `InputTimeline` (the
`DRIVING` synced timeline): it targets `server + RTT/2 + 4*jitter + 1 tick +
1 tick + error margin`, and the server's tick numbering is the same counter, so
a client tick is a server tick. The client uses `InputDelayConfig::no_input_delay()`:
no extra local delay, all latency covered by prediction (up to 100 ticks).
Measured result (table above): commands land 4-9 ticks (33-75 ms) before their
tick on links up to 150 ms RTT; at 250 ms RTT with +/-50 ms jitter a few percent
miss by 1-2 ticks. Server input-lead and jitter margins are Lightyear's
defaults; they have not been tuned.

## 4. Client Rollback and Reconciliation (Handling Mispredictions)

Because the client simulates ahead, it will occasionally mispredict (e.g., the client thought they turned in time to avoid a trail, but the server calculates they hit it).

- **Ring Buffers:** The client maintains two ring buffers:
  1. **Movement/State Buffer:** The history of the player's simulated states (positions, velocities, active abilities).
  2. **Input Buffer:** The history of the exact inputs (button presses, turns) submitted for each frame.
- **The Reconciliation Loop:**
  1. The client receives an authoritative snapshot from the server for a past tick (e.g., tick 17).
  2. The client checks if its local predicted state for tick 17 matches the server's state.
  3. If they agree, the client ignores the packet and continues.
  4. If they disagree (a misprediction), the client **overwrites** its local tick 17 state with the server's state.
  5. The client then **fast-forwards (replays)** all inputs from tick 18 up to the current predicted tick (e.g., tick 27) to catch back up to "now".

## 5. Network Resilience (Packet Loss & Jitter)

Turns travel as sequenced commands repeated in every per-tick unreliable batch
until the server reports them decided; the native redundant-input messages
carry prediction only. Verified under 3% and 5% loss with jitter: every press
executes once, on its intended tick, with no rejection (see the table above).
Outage tolerance beyond 400 ms is not promised.

### A. Command identity and retransmission

Commands are identified by (life generation, `seq`); the server decides a
`seq` once. The previous design used an ordered-reliable channel, where a lost
packet delayed every later turn by about one resend round (+13..+19 ticks at
3% loss and 150 ms RTT, one turn beyond the late window). Delivery is now
redundant instead of retransmitted: each tick's batch carries every undecided
command, so a loss is covered by the next packet, the earliest copy wins, and
duplicates cost the server one integer comparison each. Acknowledgments are
cumulative and unreliable (`TurnAck.received_below`), so losing one costs
nothing; the next batch re-triggers it. Bounds: 16 commands per batch and per
outbox, 48 ticks of repetition per command, 600 batches/s per link before the
link is closed.

### B. Missing input and timing

Missing input is no turn: the server overwrites the turn of Lightyear's
repeat-last-input fallback for humans every tick. The brake flag keeps the
fallback (a held brake stays held). Client replay reuses recorded inputs and does
not consume or send anything. The late policy reports `TooLate` rejections and
never replays stale turns after a stall (they expire after the 12-tick window).
Still unmeasured: input starvation under client frame hitches, and long stalls.

## 6. Collision Authority

The server decides collisions from its simulation, not a client's claimed kill,
cutoff or escape. There is no agreed "favor the attacker" rule and no historical
hitbox rewind for trails. Simultaneous-growth resolution and stale opponent
geometry in client prediction remain separate fairness work in `NETWORK.md`.
