# `crates/client-ui`

No 3D rendering (`client-render`), no audio (`client-audio`), no embedded server
(`client-host`). egui is only for `dev/` (and for asking whether egui has the
pointer). The client-wide rules (text colors, cameras, menu opening and rebuild,
buttons, input) are in `../client/AGENTS.md`: read them too.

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
Themes: `.theme-grid82` and `.theme-arcade` on `UiRoot`; always style via semantic CSS custom properties (`--surface-*`, `--border-*`, `--accent`, `--ink-*`, `--intent-*`).

- A button or clickable row that cannot act says so with `widgets::ControlState` (ready, busy, disabled with a reason), never with a class or a flag of its own: it drives `InteractionDisabled`, which the stylesheet reads as `:disabled` and the press observer refuses. Activation stays on pointer press (not `bevy_ui_widgets::Button`: a rebuild between press and release would lose the click).
- An icon-only button takes a label (`spawn_icon_button`), shown as its tooltip; a disabled control's reason shows the same way unless it is written next to it (`tooltip::ReasonWritten`).
- **Alert** (`notice::Notices::push_alert` / `alert_ok`): something breaks the user's flow (connection failure, unexpected disconnect) or needs a choice. It traps Escape and menu input while open.
- **Toast** (`Notices::toast_info` / `toast_warn` / `toast_error`): non-blocking feedback.
- **No idle status chrome:** no persistent "Offline" / "Not connected" pills or footer status lines. Raise an alert when an attempt actually fails.
- Sliders (`widgets::spawn_slider_row`) for continuous ranges; `-` / `+` steppers (`widgets::spawn_stepper_row`) only for small discrete lists.
- **Taffy gotcha:** never combine `justify-content: space-between` on a flex row with `margin-left: auto` on a child (double-offsets the child off-screen when wide).
- The look preview is a second camera over a transparent slot (`menu::input::sync_look_preview_viewport`), not a UI node: it ignores UI clipping, so its rect is cut to the menu stage.
