# `crates/client-ui`

No 3D rendering (`client-render`), no audio (`client-audio`), no embedded server
(`client-host`). New UI builds on `bevy_ui` + `bevy_flair`, never egui (egui is
only for `dev/` — debug panel, F3 and netcode overlays — plus `client-workbench`
and checking whether egui wants input). Read `../client-core/AGENTS.md` for
`MenuState.open`, key bindings, and `RiderPlayers`.

## Layering

`UiRoot` (`shell.rs`) holds three full-screen layers, in paint order:
`OverlayLayer` (in-game), `MenuLayer`, `NoticeLayer` (alerts and toasts). Spawn
into the right one. Build with the primitives in `widgets.rs`.

## Text fields

- Every menu text field is Bevy's `TextInput` (`EditableText`) spawned by `menu::fields::spawn_text_field` and bound to state by its `TextField` kind. Caret, selection, clipboard, IME and scrolling are Bevy's; never hand-roll key editing.
- Typed values stay out of `state_hash`: a rebuild would drop focus, caret and scroll. `fields::pull_fields` copies edits into state right after Bevy applies them; `fields::push_fields` shows state changed by code. Anything those values drive is updated in place (`host::update_host_indicators`, `player::update_tab_label`), not by a rebuild.
- "Editing" means a `TextField` has `InputFocus` (`fields::FieldFocus`). Q/E tab switching and other menu keys skip while one has it; Escape and Enter (one line) end the edit; menu/screen transitions and alerts blur it. Escape ending an edit never navigates (`fields::on_field_escape` covers either system order).
- Bevy has no password masking: `RoomPassword` shows `•` and maps edits back (`fields::unmask_edit`).
- There are no fields while the menu is closed.

## A closed menu costs nothing

Every per-frame menu system is gated on the menu being open (`menu::add_menu_systems`); only Escape (`menu_controls`) and cheap run conditions look at a closed menu. Whatever a system leaves behind (entities, viewport, edit, capture, drag, queued input) is undone once in `menu::close_menu`. Alert answers are the exception: an alert can outlive the menu.

## Design system & UX rules

Stylesheet: `crates/client/assets/ui/app.css` (hot-reloads under `--features workbench`).
Themes: `.theme-grid82` and `.theme-arcade` on `UiRoot`; always style via semantic CSS custom properties (`--surface-*`, `--border-*`, `--accent`, `--ink-*`, `--intent-*`). Sizes, places and theme colors live in the stylesheet; layouts must hold at every interface size (media widths are in UI units, after `UiScale`).

- **Text colors from code:** `bevy_flair` owns `TextColor` (an inherited CSS property) and overwrites one inserted by hand. A color chosen in code (a rider's, a team's, a fade) is an inline style: `shell::ink`.
- **Menu rebuild:** the menu tree rebuilds only when `menu::state_hash` changes or an action marks it dirty: anything a screen shows goes into the hash, except what the player types into a text field (§ Text fields). In-game overlays that change every frame (HUD, name tags) spawn once and mutate in place.
- **Menu input:** the key that ends a rebind capture belongs to the capture. A text edit or capture ends when the menu closes, changes screen or a game comes or goes.
- **egui input:** egui absorbs the clicks and keys it takes. A system reading keys or mouse buttons in `PreUpdate` runs `.after(EguiPreUpdateSet::ProcessInput)`; menu hover checks `EguiWantsInput` (the absorb leaves the cursor).
- **Buttons:** clickable nodes are `widgets::UiButton` (CSS `:hover` comes from `Hovered`). Presses arrive through `PointerPress` observers; menu ones are queued and applied by `menu_keyboard_and_clicks`, behind its alert, egui and rebind guards.
- **UI over the world:** name tags run after `client_render::follow_player` and read the drawn `Rendered` head, never the sim `Pose`. The look preview viewport is measured after UI layout (`client_core::ui::LookPreviewSet`).
- **Display only:** UI text states what the server said; never re-derive game state. Frame and network figures are read from `client_session`'s `stats`, never recomputed.
- A button or clickable row that cannot act says so with `widgets::ControlState` (ready, busy, disabled with a reason), never with a class or a flag of its own: it drives `InteractionDisabled`, which the stylesheet reads as `:disabled` and the press observer refuses. Activation stays on pointer press (not `bevy_ui_widgets::Button`: a rebuild between press and release would lose the click).
- An icon-only button takes a label (`spawn_icon_button`), shown as its tooltip; a disabled control's reason shows the same way unless it is written next to it (`tooltip::ReasonWritten`).
- **Alert** (`notice::Notices::push_alert` / `alert_ok`): something breaks the user's flow (connection failure, unexpected disconnect) or needs a choice. It traps Escape and menu input while open.
- **Toast** (`Notices::toast_info` / `toast_warn` / `toast_error`): non-blocking feedback.
- **No idle status chrome:** no persistent "Offline" / "Not connected" pills or footer status lines. Raise an alert when an attempt actually fails.
- Sliders (`widgets::spawn_slider_row`) for continuous ranges; `-` / `+` steppers (`widgets::spawn_stepper_row`) only for small discrete lists.
- **Taffy gotcha:** never combine `justify-content: space-between` on a flex row with `margin-left: auto` on a child (double-offsets the child off-screen when wide).
- The look preview is a second camera over a transparent slot (`menu::input::sync_look_preview_viewport`), not a UI node: it ignores UI clipping, so its rect is cut to the menu stage.
