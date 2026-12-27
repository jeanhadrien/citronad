# `client-core/` — shared client foundation

Root rules: `../../AGENTS.md`. Client shell: `../client/AGENTS.md`.

## Rules

- **Key bindings:** every rebindable key is a `KeyAction` read from
  `KeyBindings`, never a `KeyCode` in the code that acts on it. Rules and
  validation live in `keys` (`docs/specs/menu.md` § Key bindings). A new action
  never takes a saved key; a saved key the rules refuse is dropped alone.
- **My rider / soldier:** every "my rider" query is `With<LocalRider>`, "my
  soldier" `With<LocalSoldier>`; whether it lives (first-person view) is
  `FirstPerson::active`. Draw systems use `GameView`/`PlayMode`, not
  `ConnectionPhase` or a `Controlled` match.
- **Rider vs player:** what is drawn or heard is a rider (`shared::Rider`) or
  a soldier (`shared::Soldier`); its name, look and team are its player's,
  read through `play::RiderPlayers` (`soldier_*` for soldiers). Never mix the
  two in one query.
- **Room values:** read `SimParams`, `NetParams` and `ArenaSize` from the
  replicated `Arena`, never from `shared::constants`.
- **Menu opening:** only the player and `play::add_menu_follow` (`OnScreen`
  transitions) open or close the menu; other modules never write
  `MenuState.open`.
