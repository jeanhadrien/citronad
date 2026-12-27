# Audio

Client only. The server, the lab and `nettest` make no sound. Levels, ducks,
distances, voice counts and music states are in the sound bank
(`crates/client/assets/audio/sounds.toml`), not in code.

## What you hear

- **Your engine:** a low hum. Pitch and brightness rise with your speed.
- **Other engines:** the same hum, quieter, panned by where the rider is on
  screen and fainter with distance. A rider's color gives a small pitch offset.
  A subtle doppler on fast passes. There are only a few voices: riders grinding
  your trail get one first, then the riders on screen, then the nearest.
- **Grinding:** a sizzle on the side you grind, louder in a tunnel (both ears).
  Grind is in range or not (`docs/specs/gameplay/mechanics.md` GRIND), so the
  sizzle does not change with distance to the trail. A wall sounds brighter
  than a trail. A rider grinding *your* trail hisses brighter, higher and
  louder.
- **Rubber:** pushing into an obstacle squeals, louder as the rubber drains;
  low rubber beeps, faster as it drains.
- Pitch changes glide, so nothing steps or zips.
- **Moments:** turns click, deaths derez, respawns rezz, speed tiers whoosh,
  the kill feed ticks. Your kills chime on the beat, higher with each kill
  since you were last dead, so each round starts low.
- **Match:** countdown ticks, a riser into GO, round stingers (win, lose,
  draw), "final round" and "duel" stingers, ticks in a round's last seconds.
  The match ends on a win stinger if you took the final round, else on an
  "over" stinger.
- **Music:** layers that follow the match ramp (waiting, countdown, round, last
  seconds or final round, duel), with their own mixes for menu, tutorial,
  spectating, breaks and match end. Changes land on the beat or bar; GO lands
  at once. Dead and spectating, the music sits behind glass (quieter,
  low-passed). Low rubber closes it down a little more.
- **Menu:** short blips for move, confirm, back, toggle and errors.

Not in v1: other riders' turn clicks, other riders' squeal, "muffled presence"
through fog.

## Rules

- **Sound follows the picture.** A rider hidden by fog makes no sound
  (`docs/to_handle/fog.md`); it is heard as soon as part of its body shows.
  Hidden, its voice is silent at once (a fade out would let you follow it);
  shown, it fades in. Its death is only heard as the kill-feed tick. Without
  fog, off-screen riders are heard, fainter with distance.
- **The listener is the rider the camera follows** (you, or the rider you
  spectate). Left of the screen is the left ear, also with camera rotation.
- **Sound reads what is drawn**, never the sim. A predicted death that the
  server takes back cuts its derez within 50 ms; a death re-predicted a few
  ticks later keeps its derez (no second one). Survivors retired at a round's
  end make no derez: outside a round, only a death with a kill line derezzes.
- **One loud thing at a time:** stingers and deaths win over engines, engines
  over clicks. Music ducks under stingers and kill chimes, which stay clear of
  the music filter. Music, engines and effects duck while the menu is open
  online. Other riders duck while you are dead or low on rubber. A limiter
  sits on the master bus.
- A local game paused by the menu silences the world; music and menu keep
  going. A dead rider's engine stops at once.
- No output device at start: the game runs silent. A device lost while playing:
  silent until the game restarts (no crash).
- In the browser, sound starts at your first click or key press (browser rule).

## Settings

**Settings > Audio** has a slider per bus and a mute. Moving a slider plays a
sample on its bus. The mute key (F8 by default) works anywhere except while
typing in chat or rebinding; `MUTED` shows in the top-right badge.

## Assets

- Loaded from `crates/client/assets/audio/`, not embedded. Desktop releases
  ship `assets/` next to the exe; the web build copies it to `web/dist/assets/`.
- Every file is decoded whole into memory, so long tracks must go in the
  music bed: it is streamed (HTTP Range requests in the browser).
- The other music stems must all have the same length, in whole bars.
- Loudness: stems together around -16 LUFS, one-shot peaks at -3 dBFS, nothing
  above -1 dBTP.
- Most sounds are placeholders (`just audio-placeholders`). Every file that is
  not ours is listed with its license in `CREDITS.txt`.
- A `sounds.toml` that does not parse keeps the last good bank (the log and
  F10 > Audio say why). Desktop workbench builds reload saved files live; the
  browser needs a rebuild.

Add a sound: put the file in `assets/audio/sfx/`, point its
`[event.<name>]` at it in `sounds.toml`, tune it in F10 > Audio, then Save tab.
A new moment needs code.

| Tool | For | Link |
|---|---|---|
| sfxr.me (jsfxr) | quick one-shots, export WAV | https://sfxr.me |
| rFXGen | the same, desktop, batch export | https://github.com/raysan5/rfxgen |
| ChipTone | richer retro one-shots | https://sfbgames.itch.io/chiptone |
| Reaper | compose stems, render loops and stingers | https://www.reaper.fm |
| Surge XT | free synth: engine loops, pads, risers | https://surge-synthesizer.github.io |
| Audacity | trim, loop points, normalize, export OGG | https://www.audacityteam.org |
| ffmpeg | placeholders, batch convert | https://ffmpeg.org (`winget install Gyan.FFmpeg`) |
