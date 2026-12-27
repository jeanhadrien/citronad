# Menu

> Normative. The code implements this spec. Changes need the user's
> explicit acceptance; agents never edit it on their own during
> implementation. A gap or conflict found while implementing is reported
> to the user, not fixed here.
>
> The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be
> interpreted as described in BCP 14 (RFC 2119, RFC 8174) when, and only
> when, they appear in all capitals.

The menu is the player's way in and out of games, and where they change their
settings. It is drawn in a crisp terminal-styled interface, the same on desktop
and in the browser. Out of scope: the in-game overlays themselves (see
[match.md](gameplay/match.md)), the menu's sounds and the meaning of audio
settings ([audio.md](../to_handle/audio.md)), connecting and the room list's data
([netcode.md](netcode.md), [web.md](../to_handle/web.md)), ranked rules and
the leaderboard's data ([matchmaking-elo.md](../to_handle/matchmaking-elo.md)), the content
of the tutorial and of practice, and the content of the rider look, audio,
server browser and leaderboard screens.

## Terms

- **Player:** the person using the app.
- **Rider:** the player's lightcycle (see
  [mechanics.md](gameplay/mechanics.md)).
- **Online match:** a match on a server, with other players or bots.
- **Local game:** a tutorial or a practice match, played by the app alone.
- **Game on screen:** an online match the app has joined and shows, a local
  game that runs, or a replay open in the replay viewer
  ([replay.md](replay.md)).
- **Queue:** the app waits for the lobby to place the player in a ranked
  match. It ends when the connection to the chosen room starts, or fails.
- **Connection in progress:** the app is joining an online match, and the
  match is not on screen yet.
- **Room:** an online server the player can try to join from the server
  browser.
- **In-game overlay:** anything a game draws over the world: HUD, chat, kill
  feed, scoreboard, name tags.
- **Menu:** the screens described here.
- **Screen:** one page of the menu, selected from a persistent top navigation
  bar (`PLAY`, `SERVERS`, `HOST`, `BOARD`, `HISTORY`, player page, `Settings`,
  `Quit`). The **main screen** (`PLAY`) is the default page.
- **Settings screen:** a screen whose entries change settings.
- **Entry:** one line of a screen that offers something to the player.
- **Available entry:** an entry the player can use now. Other entries are
  **unavailable**.
- **Selectable entry:** an available entry, or a room the player cannot join.
- **Selection:** the one entry that keyboard keys act on.
- **Action entry:** an entry that does one thing when used.
- **Choice entry:** an entry that holds one value out of an ordered set.
- **Slider entry:** an entry that holds a value on a range, changed in steps.
- **Text entry:** an entry that holds text the player types.
- **Key entry:** an entry that waits for the next key the player presses.
- **Setting:** a value the player changes in a settings screen.
- **Interface size:** the setting that scales the menu's text and controls.
- **Key list:** the keys bound to one action. On-foot actions also take mouse
  buttons, which "key" includes in the rules about key lists.
- **Key group:** **riding** (turn left, turn right, brake), **on foot** (walk
  forward, back, left, right, fire) or **general** (chat, scoreboard, mute,
  performance overlay).

## Rules

### Opening and closing

- **OPEN-1** While no game is on screen, the menu MUST be open.
- **OPEN-2** While a game is on screen and the menu is closed, when the player
  presses Escape, the menu MUST open.
- **OPEN-3** While an in-game overlay takes the player's typing, when the
  player presses Escape, the menu MUST NOT open.
- **OPEN-4** When the menu opens over a game, it MUST show the main screen.
- **OPEN-5** When the app launches, the menu MUST show the main screen.
- **OPEN-6** When a game ends, the menu MUST show the main screen.
- **OPEN-7** If a connection or a local game fails to start, then the menu
  MUST show the main screen.
- **OPEN-8** While the menu shows a screen other than the main screen, when the
  player presses Escape, the menu MUST return to the main screen.
- **OPEN-9** While a game is on screen and the menu shows the main screen, when
  the player presses Escape, the menu MUST close. Escape is the only way back
  to the game.
- **OPEN-10** While no game is on screen and the menu shows the main screen,
  when the player presses Escape, the menu MUST stay on the main screen.
- **OPEN-11** When a game comes on screen, the menu MUST close.
- **OPEN-12** Leaving a game, ending a connection and quitting the app MUST NOT
  ask for a confirmation.

### Over a game

- **GAME-1** While the menu is open over a game, the in-game overlays MUST be
  hidden.
- **GAME-2** While the menu is open over a game, the game MUST stay visible
  around the menu.
- **GAME-3** While the menu is open over a game, the game MUST look dimmed.
- **GAME-4** While no game is on screen, the menu MUST show over the arena
  floor, with no match riders and no walls (a rider look preview in the menu is
  allowed).
- **GAME-5** While the menu is open over an online match, the match MUST go on.
- **GAME-6** A key pressed while the menu is open MUST NOT turn the rider, while
  the menu is open or after it closes.
- **GAME-7** While the menu is open over a local game, the local game MUST be
  paused.
- **GAME-8** When the menu closes over a local game, the local game MUST resume
  where it paused.

### Entries and selection

- **NAV-1** A screen MUST show all of its entries for the current context,
  available or not (over a game, the main screen collapses to a pause dock and
  omits entries that start a new game).
- **NAV-2** An unavailable entry MUST look dimmed.
- **NAV-3** The selection MUST NOT land on an entry that is not selectable.
- **NAV-4** While the selection is on a room the player cannot join, the screen
  MUST show why the room cannot be joined.
- **NAV-5** The selection MUST be highlighted so that it reads apart from every
  other entry.
- **NAV-6** When the player presses Up or Down, the selection MUST move to the
  previous or next selectable entry.
- **NAV-7** When the selected entry becomes unavailable, the selection MUST move
  to the nearest selectable entry.
- **NAV-8** While the player holds Up, Down, Left or Right, the key MUST repeat.
- **NAV-9** While the player holds Enter, the key MUST NOT repeat.
- **NAV-10** When the player presses Enter on an action entry, the entry MUST do
  its action.
- **NAV-11** When the player presses Left or Right on an action entry, the press
  MUST have no effect, sound included.
- **NAV-12** When the player presses Left or Right on a choice entry, the entry
  MUST take the previous or next value.
- **NAV-13** When the player presses Left on the first value or Right on the
  last value of a choice entry, the entry MUST keep its value.
- **NAV-14** When the player presses Enter on a choice entry, the entry MUST
  take the next value.
- **NAV-15** When the player presses Enter on the last value of a choice entry,
  the entry MUST take the first value.
- **NAV-16** When the player presses Left or Right on a slider entry, the entry
  MUST step down or up.
- **NAV-17** When the player presses Left at the bottom or Right at the top of a
  slider entry, the entry MUST keep its value.
- **NAV-18** When the pointer moves onto a selectable entry, the selection MUST
  move to that entry.
- **NAV-19** While the pointer does not move, the selection MUST stay where the
  keyboard put it.
- **NAV-20** When the player clicks or taps a selectable entry, the selection
  MUST move to that entry.
- **NAV-21** When the player clicks or taps an available action entry, the
  entry MUST do its action.

### Text and key input

- **INPUT-1** When the player types a printable character on a text entry that
  is not being edited, the entry MUST start editing and add that character
  after its text.
- **INPUT-2** When the player presses Enter on a text entry that is not being
  edited, the entry MUST start editing.
- **INPUT-3** While a text entry is being edited, the player's keys MUST go to
  its text.
- **INPUT-4** While a text entry is being edited, the player's keys MUST NOT
  move the selection.
- **INPUT-5** While a text entry is being edited, the entry MUST show a
  blinking caret.
- **INPUT-7** When an edit ends, the text entry MUST keep the text as typed.
- **INPUT-8** A text entry MUST drop the characters typed beyond its length
  limit.
- **INPUT-9** While a key entry waits, the next key other than Escape MUST go to
  that entry.
- **INPUT-10** While a key entry waits, the key it receives MUST NOT act on the
  menu.
- **INPUT-14** While a key entry of an on-foot action waits, the next mouse
  button pressed MUST go to that entry. The click that started the wait MUST
  NOT.
- **INPUT-11** While a key entry waits, when the player presses Escape, the wait
  MUST end with nothing changed.
- **INPUT-12** While a text entry is being edited or a key entry waits, when the
  player presses Escape, the menu MUST NOT change screen.
- **INPUT-13** While a text entry is being edited or a key entry waits, when the
  player presses Escape, the menu MUST NOT close.

### Main screen

- **MAIN-1** The main screen MUST show the game's logo.
- **MAIN-2** The main screen MUST show whether the app is offline, connecting
  or in an online match.
- **MAIN-3** If a tutorial or a practice match fails to start, then the main
  screen MUST show why.
- **MAIN-4** If a connection fails or ends without the player asking for it,
  then the main screen MUST show why.
- **MAIN-6** While no game is on screen, the main screen MUST offer one ranked
  entry. It cancels the connection in progress if there is one, else it leaves
  the queue if the app is in it, else it plays a ranked match in a room picked
  for the player. Its label MUST name what it does now.
- **MAIN-7** While a game is on screen, the main screen MUST offer an entry
  that leaves the game. While a local game is on screen and the app is in the
  queue, it MUST also offer an entry that leaves the queue.
- **MAIN-10** The top navigation bar MUST offer an entry to open the server
  browser.
- **MAIN-11** The top navigation bar MUST offer an entry to open the
  leaderboard.
- **MAIN-12** The main screen MUST offer an entry to start the tutorial.
- **MAIN-13** The main screen MUST offer an entry to start a practice match.
- **MAIN-14** The top navigation bar MUST offer an entry to open the settings.
- **MAIN-15** Where the app can host a server, the Host screen MUST offer an
  entry that starts the hosted server, or stops it while it runs.
- **MAIN-16** Where the app can host a server and a hosted server is running,
  the Host screen MUST offer an entry to join the hosted server.
- **MAIN-17** Where the app can host a server, the Host screen MUST show the
  hosted server's state.
- **MAIN-18** Where the app can quit, the top navigation bar MUST offer an
  entry to quit.
- **MAIN-19** While a game is on screen, a connection is in progress or the
  app is in the queue, the entry that joins the hosted server MUST be
  unavailable.
- **MAIN-26** While a game is on screen, a connection is in progress or the
  app is in the queue, the name entry on the player page MUST be unavailable.
- **MAIN-20** While no game is on screen and a connection is in progress, the
  entries that start the tutorial and start a practice match MUST be
  unavailable. The queue leaves them available.
- **MAIN-22** While no hosted server runs, the Host screen MAY omit the entry
  that joins the hosted server.
- **MAIN-24** Where the app keeps replays, the top navigation bar MUST offer an
  entry to open the History screen.
- **MAIN-25** While a game is on screen, a connection is in progress or the app
  is in the queue, the History screen MUST stay available and the entries that
  start a replay MUST be unavailable.
- **MAIN-23** When the queue ends with a connection while a local game runs,
  the local game MUST end.

### History screen

- **REPL-1** The History screen MUST list the saved replays, newest first.
- **REPL-2** Each replay MUST show its date, duration, riders and result.
- **REPL-3** A replay that only holds what this app saw (REC-15 of
  [replay.md](replay.md)) MUST be marked as partial.
- **REPL-4** When the player presses Enter on a replay, or clicks it, the app
  MUST open it in the replay viewer.
- **REPL-5** The player MUST be able to delete a replay, after a confirmation.
- **REPL-6** While there is no saved replay, the screen MUST say so.
- **REPL-7** An unreadable replay MUST stay listed, say that it is unreadable,
  and not open.

### Settings

- **SET-1** When the player changes a setting, its entry MUST show the new
  value at once.
- **SET-2** When the player changes a setting, the setting MUST take effect
  without a restart of the app.
- **SET-3** When the player changes a setting, the new value MUST persist
  across launches.
- **SET-4** Changing a setting MUST NOT ask for a confirmation.
- **SET-5** A settings screen MUST offer an entry that resets the settings of
  that screen to their defaults.
- **SET-6** The default rider look MUST be a random color: its reset entry
  draws a new one.
- **SET-7** The settings screen MUST have these tabs, in this order: General,
  Controls, On foot, Graphics, Audio, Telemetry.
- **SET-8** Where the app runs in the browser, there MUST be no Graphics tab.
- **SET-9** A tab's reset entry MUST reset what that tab shows and nothing
  else. A default key that another tab's action holds MUST stay there.
- **SET-10** The Controls tab MUST show the riding and general key lists. The
  On foot tab MUST show the on-foot key lists, the mouse sensitivity and the
  vertical inversion of the mouse.
- **SET-11** The Graphics tab MUST offer the window mode (windowed by default,
  or borderless fullscreen), the monitor, vertical sync (on by default) and a
  frame rate cap (off by default).
- **SET-12** While the saved monitor is not connected, the app MUST leave the
  choice of the monitor to the system and keep the saved one.

### Key bindings

- **KEYS-1** A key MUST NOT be in two lists of one key group.
- **KEYS-2** A key of a general action MUST NOT be in any other list. A riding
  and an on-foot action MAY share a key.
- **KEYS-3** Escape and F10 MUST NOT be bound. Shift MUST NOT be bound to the
  performance overlay. A key of the replay viewer
  ([replay.md](replay.md)) MUST NOT be bound to the scoreboard, mute or the
  performance overlay.
- **KEYS-4** Text on screen that names a bound key MUST name the current one.
- **KEYS-5** The key that opens the chat MUST NOT be typed into it. Enter MUST
  send the message whatever the chat key is.
- **KEYS-6** While a text entry is being edited, the mute and performance
  overlay keys MUST NOT act.
- **KEYS-7** When the app loads preferences saved without an action's keys,
  the action MUST get its default keys, without those that the player's saved
  keys already take.

### Size and scaling

- **SIZE-2** The display's scaling MUST scale the menu's text and controls the
  way the interface size does.
- **SIZE-3** The menu MUST adapt its layout to the window's size and aspect
  ratio so its controls remain reachable without overlapping.
- **SIZE-4** Where the app runs in its own window, the window MUST NOT shrink
  below a usable minimum size.

## Open questions

- At the first or last selectable entry, does Up or Down stop or wrap around?
  (NAV-6)
- Is a setting that cannot take effect in the current launch shown
  unavailable, with the reason? Does a reset ask for a confirmation, and does
  it reset unavailable settings? (SET-4, SET-5)
- What does a click, tap or drag do on a choice entry or a slider entry?
  (NAV-20, NAV-21)
- Do lists longer than the window scroll, and how? (SIZE-3)
