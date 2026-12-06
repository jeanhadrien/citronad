# Audio

Client only. The server, the lab and `nettest` make no sound. Engine:
[`bevy_seedling`](https://github.com/CorvusPrudens/bevy_seedling) 0.8
(Firewheel 0.12), on desktop and in the browser.

## What you hear

- **Your engine:** a low hum. Pitch and brightness rise with your speed.
- **Other engines:** the same hum, quieter, panned left/right by where the rider
  is on screen and fainter with distance. Each rider has a small pitch offset
  from its color. A subtle doppler on fast passes. Riders grinding your trail
  get a voice first, then the riders on screen, then the nearest.
- **Grinding:** a sizzle on the side you grind, louder in a tunnel (both ears).
  Grind is in range or not (`docs/specs/gameplay/mechanics.md` GRIND), so the sizzle
  does not change with the distance to the trail. A wall sounds brighter than
  a trail. A rider grinding *your* trail hisses brighter, higher and louder.
- **Rubber:** pushing into an obstacle squeals, louder as the rubber drains;
  low rubber beeps, faster as it drains.
- Pitch changes glide (speed, turns, doppler), so nothing steps or zips.
- **Moments:** your turns click, deaths derez, respawns rezz, speed tiers
  whoosh, the kill feed ticks, your kills chime on the beat (higher with each
  kill since you were last dead, so each round starts low).
- **Match:** 3-2-1 ticks, a riser into GO, round stingers (win, lose, draw),
  a "final round" and a "duel" stinger, ticks in a round's last seconds. The
  match ends on a match stinger: win if you took the final round, else over
  (no match winner is replicated; it follows the banner). How many seconds
  tick is in the bank (`countdown_secs`, `last_secs`).
- **Music:** four stems (`bed`, `pulse`, `drums`, `peak`) that fade in and
  out with the match. `pulse`, `drums` and `peak` are short loops, started
  together once all are loaded. The `bed` is a long track, streamed: it
  starts on its own once its first chunk is in, pauses while it is silent
  (in a round, Music at 0, muted) and goes on where it stopped; at its end it
  starts again. The
  state is the first that holds: menu (no game on screen), tutorial,
  spectator (you are out during a round or while waiting), duel (a round down
  to two riders, from more), heat (the last 15 s of a round, or the whole
  final round), round, countdown (match countdown, or the riser's last
  seconds of a break), break, match over, waiting. Each state is its layers,
  filter, trim, landing (`now`, next `beat` or `bar`) and fade in
  `sounds.toml`; the ramp of a match is the layers they add. GO lands at
  once, whatever the state. Dead and spectating: the music sits behind glass
  (quieter, low-passed). Low rubber closes the music down a little more.
- **Menu:** short blips for move, confirm, back, toggle and errors.

Rules:

- **Sound follows the picture.** A rider hidden by fog makes no sound at all
  (`docs/to_handle/fog.md`); it is heard as soon as part of its body shows.
  Hidden, its voice is silent at once (a fade out would let you follow it);
  shown, it fades in over `fog_fade_ms`. Its death is only heard as the
  kill-feed tick.
  Without fog, off-screen riders are heard, fainter with distance.
- **The listener is the rider the camera follows** (you, or the rider you
  spectate). Left of the screen is the left ear, also with camera rotation.
- **Sound reads what is drawn.** A predicted death that the server takes back
  cuts its derez within 50 ms; a death re-predicted a few ticks later keeps
  its derez (no second one). The survivors retired at a round's end (and
  every rider at a match start) make no derez: outside a round, only a death
  with a kill line derezzes.
- **One loud thing at a time:** stingers and deaths win over engines, engines
  over clicks. A limiter sits on the master bus.
- A local game paused by the menu silences the world; music and menu keep going.
  A dead rider's engine stops at once (also at round end: survivors are retired).
- No output device at start: the game runs silent. A device lost while
  playing: silent until the game restarts (no crash).

## Event catalog (v1)

| Group | Events |
|---|---|
| Riding (continuous) | own engine, others' engines (nearest 6, 4 in the browser), grind (own, others, on your trail), own squeal, rubber alarm |
| Riding (moments) | own turn, own death, others' death, kill-feed tick, your kill, own respawn, others' respawn, respawn refused, speed tier, spectate switch |
| Match | countdown tick, riser, GO, round win / lose / draw, final round, duel, match win / over, last seconds |
| Interface | menu move / confirm / back / toggle / error, menu open / close, chat line, rider joins / leaves, connected / lost, tutorial tick / pass / fail / done |

Not in v1: other riders' turn clicks, other riders' squeal, "muffled presence"
through fog.

## Mix

```
master (limiter)
 ├─ music      stems (through the music filter),      slider "Music"
 │             stingers (beside it)
 ├─ effects    deaths, rezz, tiers, clicks, countdown  slider "Effects"
 ├─ engines    every rider voice                      slider "Engines"
 └─ interface  menu, kill feed, chat, joins           slider "Interface"
```

The stems duck under stingers and kill chimes (the engines a little under
stingers), which stay clear of the music filter (menu, glass, tension); music, engines
and effects duck while the menu is open online; the
other riders duck while you are dead or under the amber rubber band. Round
results, the duel and your kill chime wait for the next beat. Levels, ducks,
distances and voice counts are all in the sound bank, not in code.

## Settings

**Settings > Audio**: Master, Music, Effects, Engines, Interface (sliders, a
perceptual curve, 0% is silence) and Mute. Defaults: 80 / 60 / 80 / 70 / 60 %.
Moving a slider plays a sample on its bus. **F8** mutes anywhere (not while
typing in chat or rebinding a key); `MUTED` shows in the top-right badge.
Saved with the other preferences (`client.json`, `localStorage` in the
browser).

In the browser, sound starts at your first click or key press (browser rule).

## Assets

Loaded from `crates/client/assets/audio/` (not embedded). Desktop releases
ship the `assets/` folder next to the exe; the web build copies it to
`web/dist/assets/` and the browser fetches files on demand. Every file is
decoded whole into memory when the bank loads, except the bed: it is read in
256 KiB chunks as it plays (HTTP Range requests in the browser) and only a
few seconds of it are ever decoded.

```
assets/audio/
  sounds.toml     the sound bank: mix, spatial, voices, music, one table per event
  CREDITS.txt     author and license of every file that is not ours
  sfx/  ui/       one-shots (WAV or OGG, mono)
  engine/         voice loops (seamless WAV)
  music/          the bed (OGG Vorbis, any length)
  music/grid/     the other stems (OGG, all the same length) and stingers
```

- An event names its files: `[event.death] files = ["sfx/derez.wav", "sfx/derez.2.wav"]`
  (played in turn, with a small random pitch).
- Event names are a fixed list in code. An unknown key in `sounds.toml` is
  reported (file, key, line) and the last good bank stays.
- The shipped sounds are **placeholders** generated by `just audio-placeholders`
  (ffmpeg). Real sounds and music replace them file by file.
- Loudness: stems together around -16 LUFS, one-shot peaks at -3 dBFS, nothing
  above -1 dBTP. `sounds.toml` sets the final levels.

## Dev loop

Desktop with the workbench (`just client`): saved files reload live (files
under `crates/client/assets/`, Bevy's file watcher).

- A one-shot: used by its next play. A loop or a stem: what plays restarts
  (stems together, from bar 1). The bed restarts only when `sounds.toml`
  names another file. `sounds.toml`: applied at once; a new loop
  or stem file name, or a new `bpm`, restarts it too. `[spatial]` reaches a
  playing loop when it restarts.
- A `sounds.toml` that does not parse: the last good bank keeps playing, the
  log has a warning with the key and line, and F10 > Audio shows it in red.
- **F10 > Audio** edits the bank live (mix, spatial, voices, music states,
  every event), plays any event, shows the last cues and the music state, and
  overrides your own voice (speed, grind, squeal) to hear 3x in a tunnel from
  the menu. **Save tab** writes only the values you changed into `sounds.toml`;
  comments, order and spacing stay. **Reload** reads the file again (undo).
  **Reset** goes back to the file. **Export changes** lists what Save would
  write.
- The release build (no `workbench` feature) has no file watcher and no Save.
- Browser: no live reload; rebuild and refresh.

Add a sound in 3 steps:

1. Make the file (see Tools) and put it in `assets/audio/sfx/`.
2. Point the event at it in `sounds.toml`: `[event.death] files = ["sfx/mine.wav"]`.
3. Tune it in F10 > Audio, then Save tab.

A moment that is not in the catalog needs code (a new cue).

### Tools

| Tool | For | Link |
|---|---|---|
| sfxr.me (jsfxr) | quick one-shots, export WAV | https://sfxr.me |
| rFXGen | the same, desktop, batch export | https://github.com/raysan5/rfxgen |
| ChipTone | richer retro one-shots | https://sfbgames.itch.io/chiptone |
| Reaper | compose stems, host synths, render loops and stingers | https://www.reaper.fm |
| Surge XT | free synth: engine loops, pads, risers | https://surge-synthesizer.github.io |
| Audacity | trim, loop points, normalize, export OGG | https://www.audacityteam.org |
| ffmpeg | `just audio-placeholders`, batch convert | https://ffmpeg.org (`winget install Gyan.FFmpeg`) |

Sample and preset packs each have their own license: record it in `CREDITS.txt`.
