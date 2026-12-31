# Replay

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

The replay system records matches and lets the viewer watch, inspect, and
capture them after the fact. It covers recording, storage, playback, timeline
navigation, cameras, inspection overlays, takeover practice, and sharing on
desktop and browser platforms. Out of scope: the simulation rules
([mechanics.md](gameplay/mechanics.md), [brake.md](gameplay/brake.md)), round
and match rules ([match.md](gameplay/match.md)), how live
matches are networked ([netcode.md](netcode.md)), fog rules themselves
([fog.md](../to_handle/fog.md)), menu navigation and entry types
([menu.md](menu.md)), audio mixing details ([audio.md](../to_handle/audio.md)),
and browser hosting ([web.md](../to_handle/web.md)).

> Not normative: not built yet are pin and rename (`REC-5` to `REC-7`), marker
> filters, round jumps and the markers beyond rounds and deaths (`TL-3` to
> `TL-5`, `TL-9`), bookmarks (`TL-10` to `TL-14`), every camera mode but rider
> follow and picking a rider by list or click (`CAM`), clean feed, overlay
> toggles, fog views and spatial guides (`OVL`; the rider card stands in for
> `OVL-7` and `OVL-8`, without cruise speed and grind), takeover (`TAKE`) and
> sharing (`SHARE`).

## Terms

- **Viewer:** the person watching or managing a replay.
- **Player, online match, local game, in-game overlay, menu:** as defined in
  [menu.md](menu.md).
- **Rider, arena, trail, speed, cruise speed, grind, grinding side, grind
  range, rubber, rubber zone, gap, alive, dead, placement:** as defined in
  [mechanics.md](gameplay/mechanics.md).
- **Brake, brake strength, brake tank:** as defined in
  [brake.md](gameplay/brake.md).
- **Tick, platform, build identity, room settings, retired:** as defined in
  [netcode.md](netcode.md).
- **Round:** one round of a match ([match.md](gameplay/match.md)).
- **App:** the Citronad client on either platform.
- **Recorded match:** an online match or a local practice match (excluding
  tutorials).
- **Replay:** a saved recording of one recorded match, together with its
  metadata (title, date, duration, rider list, room settings, and build
  identity).
- **Pinned replay:** a replay the viewer marked to keep, exempt from automatic
  pruning.
- **Replay library:** the list of replays stored by the app.
- **Replay viewer:** the mode of the app that plays back a replay.
- **Playhead:** the current tick position within the open replay.
- **Playback speed:** the rate at which replay time advances relative to real
  time. **Normal speed** matches real time; **slow motion** is slower than real
  time; **fast forward** is faster than real time.
- **Timeline:** the visual bar representing the full tick span of the open
  replay, showing the playhead, round boundaries, event markers, and bookmarks.
- **Event marker:** an automatic mark on the timeline pointing to a recorded
  match event: a round start, a round end, a rider death, a rider placement, or
  a near-death save.
- **Near-death save:** a life interval during which a rider's rubber drops below
  the near-death threshold and rises back above that threshold without dying
  (counting once per drop below and recovery above the threshold).
- **Bookmark:** a viewer-created mark at a specific tick of a replay, with an
  optional label.
- **Camera mode:** the rule controlling the viewer's viewpoint in the world:
  **rider follow**, **orbit**, **overhead**, **free camera**, **auto-director**,
  or **camera path**.
- **Target rider:** the rider currently focused by rider follow, orbit, rider
  fog view, or rider-specific inspection overlays.
- **Camera bookmark:** a saved camera position, orientation, and field of view
  for the current replay.
- **Camera path:** a named sequence of keyframes, ordered by tick, that drives
  the camera across a span of replay time.
- **Keyframe:** a point on a camera path binding one tick to a camera position,
  orientation, field of view, and transition curve.
- **Clean feed:** a display state in which all replay controls, inspection
  overlays, and in-game overlays are hidden, leaving only the world.
- **Fog view:** while the playhead is in a tick where fog is active
  ([fog.md](../to_handle/fog.md)), the choice between **omniscient view** (no
  fog) and **rider fog view** (the fog, ghosts, and sparks seen by the target
  rider).
- **Inspection overlay:** a toggleable visual layer showing rider state values,
  recorded inputs, or spatial mechanics guides over the replay.
- **Takeover:** a playable local practice session initialized from the arena
  state at the current playhead, with the viewer controlling the target rider.
- **Replay package:** a portable representation of a replay (a file or share
  code) that another instance of the app can open, optionally carrying
  bookmarks and camera paths.
- **Clip:** a time range of a replay bounded by an in-point tick and a later
  out-point tick.

## Rules

### Recording and library

- **REC-1** While automatic recording is enabled, when a recorded match ends
  (reaches match over), the app MUST save a replay of that match to the replay
  library.
- **REC-2** While automatic recording is enabled, if the player leaves or is
  disconnected from a recorded match before it ends after at least one round
  has started, then the app MUST save the portion of the match observed up to
  departure.
- **REC-3** Recording a match MUST NOT change any simulation state or outcome
  of the match.
- **REC-4** When saving a new unpinned replay causes the number of unpinned
  replays in the replay library to exceed the unpinned replay limit (50), the app
  MUST delete the least recently saved unpinned replay first until the count
  is within the limit. When a replay was saved, which also orders the library
  and dates each entry, is the time of this machine when it first saved it,
  never a date a file carries.
- **REC-5** During automatic pruning, the app MUST NOT delete a pinned replay.
- **REC-6** While viewing the replay library, the viewer MUST be able to pin
  and unpin any stored replay.
- **REC-7** While viewing the replay library, the viewer MUST be able to rename
  any stored replay.
- **REC-8** While viewing the replay library, the viewer MUST be able to delete
  any stored replay.
- **REC-9** While viewing the replay library, the app MUST display each
  replay's title, date, duration, rider list, and format compatibility status.
- **REC-10** While the replay library is empty, the app MUST display an empty
  state indicating that no replays are stored.
- **REC-11** If a stored replay is corrupted or unreadable, then the app MUST
  mark it as unreadable in the replay library and prevent opening it.
- **REC-12** If a stored replay is in a file format the app cannot read, then
  the app MUST mark it as incompatible in the replay library and prevent
  opening it. A replay recorded by another build in a readable format MUST stay
  watchable.
- **REC-13** A recorded match MUST start when the match leaves its waiting
  phase and MUST end two seconds into the match-over phase (or when that phase
  ends, if sooner), or when the match falls back to waiting. Free riding while
  the room waits is not recorded. A recording with no round played MUST NOT be
  saved.
- **REC-14** The replay of a match MUST hold two independent tracks, each
  written by one side from what it saw alone: the **truth track**, written by
  whoever runs the simulation (the server online, the app for a local
  practice), and, for an online match, the **client track**, what that client
  predicted, received and showed, for netcode debugging. Each is its own file;
  both carry the match id, and the library MUST list them as one replay.
- **REC-15** The app MUST play back the truth track when present unless the
  viewer selects a client viewpoint for debugging (`DBG-11`). Without truth
  (before downloading it from the lobby manager, after it expires, or when the
  server records no replays), the app MUST play back the client track. During
  client playback, values the client never received (another rider's rubber,
  brake tank, turn cooldown and inputs) MUST read as unknown, never as a
  default value. A player who leaves early keeps their client track and MAY
  download the truth track on demand once the match ends, until it expires on
  the manager.
- **REC-16** A server setting MUST turn match recording off. Truth files from
  registered servers are uploaded out-of-band to the lobby manager; an embedded
  local host saves its truth file directly on the host machine.
- **REC-17** A replay MUST NOT hold chat messages or network addresses.
- **REC-18** A recording too long to keep whole MUST keep its newest part.
- **REC-19** An online client MUST NOT save a recording shorter than 10
  seconds of its own time, so that a server cannot fill the library.
- **REC-20** The replay library MUST keep at most one file per track of a
  match. Of several, such as after the player leaves a match and rejoins it, it
  MUST keep the longest.

### Entering and leaving the replay viewer

- **VIEW-1** While viewing the replay library, when the viewer selects a
  compatible replay, the app MUST open it in the replay viewer.
- **VIEW-2** While the replay viewer is open, the app MUST NOT send match
  results, statistics, or rating updates for the replayed match.
- **VIEW-3** While the app plays the truth track, at every tick of the replay,
  every rider's position, heading, trail, alive or dead state, and round
  outcome MUST match the recorded authoritative state for that tick.
- **VIEW-4** While the replay viewer is open and clean feed is inactive, when
  the viewer presses Escape, the app MUST open the menu over the replay viewer
  and pause playback.
- **VIEW-5** While the replay viewer is open, when the viewer leaves the replay
  viewer from the menu, the app MUST close the replay and return to the menu
  ([menu.md](menu.md)).

- **VIEW-6** While a game is on screen, a connection is in progress or the app
  is in the ranked queue, the app MUST NOT open a replay.
- **VIEW-7** On desktop, while viewing the replay library, the viewer MUST be
  able to open a replay from disk without adding it to the library, even when
  the library is empty.

### Playback and time control

- **PLAY-1** When a replay opens, the app MUST position the playhead at the
  first tick and begin playback at normal speed.
- **PLAY-2** While the replay viewer is open, the viewer MUST be able to pause
  and resume playback.
- **PLAY-3** While the replay viewer is open, the viewer MUST be able to change
  the playback speed among slow motion presets, normal speed, and fast forward
  presets.
- **PLAY-4** While playing in slow motion, the app MUST interpolate rider and
  camera poses on rendered frames between consecutive ticks.
- **PLAY-5** While the replay is paused and the playhead is not at the final
  tick, when the viewer triggers step forward, the playhead MUST advance by one
  tick.
- **PLAY-6** While the replay is paused and the playhead is at the final tick,
  when the viewer triggers step forward, the playhead MUST remain at the final
  tick.
- **PLAY-7** While the replay is paused and the playhead is not at the first
  tick, when the viewer triggers step backward, the playhead MUST move back by
  one tick.
- **PLAY-8** While the replay is paused and the playhead is at the first tick,
  when the viewer triggers step backward, the playhead MUST remain at the first
  tick.
- **PLAY-9** When playback reaches the final tick of the replay without an
  active clip, the app MUST pause at the final tick.
- **PLAY-10** While paused at the final tick without an active clip, when the
  viewer resumes playback, the app MUST move the playhead to the first tick and
  begin playback.
- **PLAY-11** While the replay is paused or being scrubbed, the app MUST
  silence all gameplay sound effects.

### Timeline, events, and bookmarks

- **TL-1** While the replay viewer is open and clean feed is inactive, the app
  MUST display the timeline with the current playhead position, total duration,
  and current playback speed.
- **TL-2** While the timeline is displayed, the timeline MUST display round
  boundaries for every round in the replay.
- **TL-3** While the timeline is displayed, the timeline MUST display event
  markers for every round start, round end, rider death, rider placement, and
  near-death save that matches the active marker filters.
- **TL-4** While the replay viewer is open, the viewer MUST be able to filter
  displayed event markers by event type.
- **TL-5** While the replay viewer is open, the viewer MUST be able to filter
  displayed event markers by rider.
- **TL-6** When the viewer clicks or releases a scrub on any position of the
  timeline, the playhead MUST move to that tick and the arena MUST display the
  recorded state for that tick, including all active trails, rider states, and
  scores.
- **TL-7** While the replay viewer is open and at least one visible event
  marker exists ahead of the playhead, when the viewer triggers next event, the
  playhead MUST jump to the next visible event marker.
- **TL-9** While the replay viewer is open and at least one round exists, the
  viewer MUST be able to jump the playhead directly to the start tick of any
  round.
- **TL-10** While the replay viewer is open, the viewer MUST be able to add a
  bookmark at the current playhead tick.
- **TL-11** While the replay viewer is open, the viewer MUST be able to label
  and remove any existing bookmark in the replay.
- **TL-12** While the timeline is displayed, the timeline MUST display every
  bookmark in the replay.
- **TL-13** While the replay viewer is open, when the viewer selects a
  bookmark, the playhead MUST jump to that bookmark's tick.
- **TL-14** Bookmarks MUST persist with the replay across sessions.

### Cameras and cinematography

- **CAM-1** While the replay viewer is open, the viewer MUST be able to switch
  among rider follow, orbit, overhead, free camera, auto-director, and camera
  path modes.
- **CAM-2** While the replay viewer is open (whether playing or paused), the
  viewer MUST be able to switch camera modes and change the target rider.
- **CAM-3** While in rider follow or orbit mode, the viewer MUST be able to
  change the target rider by cycling through riders, selecting from a rider
  list, or clicking a rider in the arena.
- **CAM-4** While in rider follow mode and the target rider is alive, the
  camera MUST match the gameplay camera perspective used when playing that
  rider.
- **CAM-5** While in rider follow or orbit mode, if the target rider dies,
  retires, or leaves the match, then the camera MUST remain at the target
  rider's last position until that rider is placed again or the viewer selects
  another target rider.
- **CAM-6** While in overhead mode, the camera MUST frame the entire arena from
  above.
- **CAM-7** While in free camera mode (whether playing or paused), the viewer
  MUST be able to move the camera in three dimensions, rotate look direction,
  adjust movement speed, and adjust field of view.
- **CAM-8** While in auto-director mode and at least one rider is alive, the
  app MUST automatically select the target rider and camera framing based on
  recorded events (preferring riders with the lowest rubber, active grinding,
  or imminent recorded death within a lookahead window).
- **CAM-9** While the replay viewer is open, the viewer MUST be able to save
  camera bookmarks.
- **CAM-10** While the replay viewer is open, the viewer MUST be able to recall
  any saved camera bookmark, moving the camera to its saved position,
  orientation, and field of view.
- **CAM-11** While the replay viewer is open, the viewer MUST be able to
  create, name, select, and delete camera paths.
- **CAM-12** While editing a camera path, the viewer MUST be able to add a
  keyframe at the current playhead tick, edit a keyframe's camera state or
  transition curve, and delete a keyframe.
- **CAM-13** While camera path mode is active and the active camera path has at
  least two keyframes, the camera MUST interpolate position, orientation, and
  field of view along the keyframes' transition curves as the playhead moves
  forward or backward; before the first keyframe or after the last keyframe,
  the camera MUST hold the nearest endpoint keyframe's state.
- **CAM-14** While camera path mode is active and the active camera path has
  one keyframe, the camera MUST hold that keyframe's state.
- **CAM-15** While camera path mode is active and the active camera path has
  zero keyframes, the camera MUST remain at its current pose.
- **CAM-16** Camera paths MUST persist with the replay across sessions.

### HUD, visibility, and inspection overlays

- **OVL-1** While the replay viewer is open, the viewer MUST be able to toggle
  clean feed with a single action.
- **OVL-2** While clean feed is active, the app MUST hide the timeline,
  playback controls, inspection overlays, and all in-game overlays.
- **OVL-3** While clean feed is active, when the viewer presses Escape, the app
  MUST exit clean feed rather than leaving the viewer without visible controls.
- **OVL-4** While clean feed is inactive, the viewer MUST be able to
  independently toggle each in-game overlay (scoreboard, kill feed, chat, rider
  nameplates, and round banner).
- **OVL-5** While the playhead is at a tick where fog is active, the viewer
  MUST be able to switch between omniscient view and rider fog view for the
  target rider.
- **OVL-6** While the playhead is at a tick where fog is inactive, the fog view
  toggle MUST be unavailable.
- **OVL-7** While the replay viewer is open and a living target rider is
  selected, the viewer MUST be able to toggle a state overlay displaying the
  target rider's speed, cruise speed, rubber, and grind; where brake strength
  is greater than zero ([brake.md](gameplay/brake.md)), the state overlay MUST
  also display the target rider's brake tank.
- **OVL-8** While the replay viewer is open and a target rider is selected, the
  viewer MUST be able to toggle an input overlay displaying the target rider's
  recorded turn inputs, and brake inputs where brake strength is greater than
  zero.
- **OVL-9** While the replay viewer is open, the viewer MUST be able to toggle
  spatial mechanics guides displaying each living rider's grind range, rubber
  zone, and gap (excluding riders hidden by fog in rider fog view).

### Replay takeover

- **TAKE-1** While the replay viewer is open and a living target rider is
  selected, the viewer MUST be able to start a takeover at the current playhead
  tick. A takeover MUST be available only for a replay recorded by the same
  build identity as the app.
- **TAKE-2** While no living target rider is selected, the takeover action MUST
  be unavailable.
- **TAKE-3** When a takeover starts, the app MUST launch a playable local
  session initialized to the exact arena state, trails, fog rules, and rider
  states at the takeover tick, handing control of the target rider to the
  viewer.
- **TAKE-4** A takeover session MUST NOT be auto-recorded to the replay library
  and MUST NOT modify the source replay.
- **TAKE-5** While in a takeover session, when the viewer triggers retry, the
  app MUST reset the takeover session to the same takeover tick.
- **TAKE-6** While in a takeover session, when the viewer exits the takeover,
  the app MUST return to the replay viewer paused at the takeover tick.

### Sharing and export

- **SHARE-1** While viewing the replay library or replay viewer, the viewer
  MUST be able to export any stored replay as a replay package.
- **SHARE-2** While viewing the replay library, the viewer MUST be able to
  import a replay package into the replay library.
- **SHARE-3** When exporting a replay package, the viewer MUST be able to
  choose whether to include viewer-created bookmarks and camera paths.
- **SHARE-4** If an imported replay package is malformed or in a file format the
  app cannot read, then the app MUST reject the import and display the reason
  (malformed package or unreadable format).
- **SHARE-5** While the replay viewer is open, the viewer MUST be able to set
  an in-point tick and a later out-point tick to define a clip.
- **SHARE-6** While a clip is active and playback is running, when the playhead
  reaches the out-point tick, playback MUST loop back to the in-point tick.
- **SHARE-7** Where the platform supports offline media encoding, the viewer
  MAY render an active clip to a video file at a chosen resolution and frame
  rate.

### Netcode debugging

The **drawer** shows the replay's two tracks together (`REC-14`). Its
**timelines** are: **predicted** (the own rider as the client simulated it),
**drawn** (the other riders where the client showed them), **received** (their
states as they arrived) and **server** (the truth track). A **ghost** is a
rider as a client timeline had it, drawn in the world.

- **DBG-1** While the replay viewer is open, the viewer MUST be able to open and
  close the drawer with one key, at the top of the screen, clear of the
  followed rider and the timeline. Where the replay has no client track, the
  drawer MUST say so.
- **DBG-2** While the drawer is open, it MUST show one lane per timeline with
  the timeline's tick and its offset from the server's.
- **DBG-3** The viewer MUST be able to switch between **same moment** (what each
  side showed or knew at one real instant) and **same tick** (every timeline's
  version of one tick).
- **DBG-4** While the drawer is open, the app MUST draw the ghosts of the shown
  playhead with their trails, told apart from the server's riders and from each
  other by timeline. A ghost MUST NOT count for the camera, the HUD, audio or
  fog.
- **DBG-5** In same tick, a line MUST join each ghost to the server's rider,
  labelled with their distance. A ghost taken from another tick MUST say so.
- **DBG-6** Where the server corrected the client's own rider, whether or not
  ticks were simulated again, the app MUST show what the client believed before
  and after it. A renumbering of the client's ticks is not a correction.
- **DBG-7** The lanes MUST mark rollbacks (every correction, with its range and
  depth, which may be zero), late and rejected
  turns and timeline resyncs. The viewer MUST be able to move the playhead to
  the next and previous of them, and the app MUST then state what happened in
  numbers.
- **DBG-8** The drawer MUST follow playback: play, pause, step, seek and speed.
- **DBG-9** In same moment, the server's time is the client's own estimate: the
  app MUST show its uncertainty.
- **DBG-10** Where the replay has no truth track, the server's riders MUST read
  as unknown.
- **DBG-11** When the viewer opens a netcode scenario's truth track, the app
  MUST offer a choice between server truth and each matching client viewpoint.
- **DBG-12** When the viewer switches viewpoints, the app MUST preserve the
  playhead, playback speed and whether playback is paused.
- **DBG-13** While a client viewpoint is selected, the app MUST identify the
  client and show the world that client recorded at the same moment (`DBG-9`).
- **DBG-14** If the playhead is outside the selected client's recorded
  coverage, then the app MUST indicate that the viewpoint is unavailable.
- **DBG-15** While a client viewpoint is selected, the drawer MUST compare
  that client's track with server truth.
- **DBG-16** If an expected client track is missing, unreadable or belongs to
  a different match or rider, then the app MUST explain why that viewpoint is
  unavailable without preventing playback of the other tracks.

## Open questions

- **Takeover opponent behaviour:** During a takeover (`TAKE-3`), should other
  riders switch to bots immediately, replay their recorded inputs until they
  diverge, or let the viewer choose? Touches `TAKE-3`.
- **Storage and pruning on browser vs desktop:** Should the browser platform
  persist replays in browser storage with a smaller unpinned limit, or offer
  download-only export after a match? Also, what happens if storage is full
  with all replays pinned (`REC-4`, `REC-5`)? Touches `REC-1`, `REC-4`,
  `REC-5`, and `SHARE-1`.
- **Share codes vs file packages:** Should `SHARE-1` and `SHARE-2` support
  server-hosted short share codes (requiring lobby/storage infrastructure) in
  addition to local replay files? Touches `SHARE-1`, `SHARE-2`, and `SHARE-3`.
- **In-engine video export:** Should offline video rendering (`SHARE-7`) be
  built into the desktop client, or left out in favour of clean-feed playback
  captured with external recorders? Touches `SHARE-7`.
- **Replay settings in the menu:** Which replay settings (automatic recording)
  does [menu.md](menu.md) offer (`SET-*`)? Touches `REC-1`.
- **Camera bookmark persistence:** Should camera bookmarks (`CAM-9`, `CAM-10`)
  persist with the replay across sessions like timeline bookmarks (`TL-14`), or
  remain session-only? Touches `CAM-9` and `CAM-10`.
- **Fog ghosts on scrub:** In rider fog view (`OVL-5`), when scrubbing
  backward or jumping on the timeline (`TL-6`), should accumulated trail memory
  (ghosts) be reconstructed from the start of the round? Touches `TL-6` and
  `OVL-5`.
