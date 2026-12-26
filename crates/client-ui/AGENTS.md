# `crates/client-ui`

Native `bevy_ui` + `bevy_flair` client UI (desktop + `wasm32`) and egui dev overlays. No 3D rendering (`client-render`), no audio (`client-audio`), and no embedded server (`client-host`).

## Layering & rendering invariants

- `UiRoot` (`shell.rs`) mounts on the main 3D world camera (`order: 0`, `IsDefaultUiCamera`, `Msaa::Sample4`) with three stacked full-screen layers in paint order:
  1. `OverlayLayer` — in-game overlays (`overlay/`: `hud`, `round`, `scoreboard`, `death`, `chat`, `nametags`, `sight`, `tutorial`, `replay`).
  2. `MenuLayer` — Arena Command menu (`menu/`: `mod`, `state`, `actions`, `input`, `fields`, `play`, `rooms`, `host`, `host_configs`, `host_import`, `board`, `player`, `settings`, `replays`).
  3. `NoticeLayer` — global blocking `Alert` modals and corner `Toast` stack (`notice.rs`).
- Shared UI primitives live in `widgets.rs` (`spawn_box`, `spawn_icon`, `spawn_button`, `spawn_icon_button`, `spawn_text_button`, `spawn_card_header`, `spawn_selectable_row`, `spawn_toggle_row`, `spawn_slider_row`, `spawn_stepper_row`, `set_visible`, `ControlState`, `spawn_list_state`) alongside `icons.rs` and `tooltip.rs`.
- Developer egui overlays live in `dev/` (`perf`, `debug_panel`, `netdebug`).
- Overlay cameras above `order: 0` (`LookPreview` at `order: 2`, egui at `order: 3`) use `Msaa::Off` and `ClearColorConfig::Custom(Color::NONE)` so they render to a clean transparent offscreen target and alpha-blend over the swapchain without resolving MSAA over `bevy_ui`.

## Text fields

- Every menu text field is Bevy's `TextInput` (`EditableText`) spawned by `menu::fields::spawn_text_field` and bound to state by its `TextField` kind. Caret, selection, clipboard, IME and scrolling are Bevy's; never hand-roll key editing.
- Typed values stay out of `state_hash`: a rebuild would drop focus, caret and scroll. `fields::pull_fields` copies edits into state right after Bevy applies them; `fields::push_fields` shows state changed by code. Anything those values drive is updated in place (`host::update_host_indicators`, `player::update_tab_label`), not by a rebuild.
- "Editing" means a `TextField` has `InputFocus` (`fields::FieldFocus`). Q/E tab switching and other menu keys skip while one has it; Escape and Enter (one line) end the edit; menu/screen transitions and alerts blur it. Escape ending an edit never navigates (`fields::on_field_escape` covers either system order).
- Bevy has no password masking: `RoomPassword` shows `•` and maps edits back (`fields::unmask_edit`).
- There are no fields while the menu is closed.

## A closed menu costs nothing

Every per-frame menu system is gated on the menu being open (`menu::add_menu_systems`); only Escape (`menu_controls`) and cheap run conditions look at a closed menu. Whatever a system leaves behind (entities, viewport, edit, capture, drag, queued input) is undone once in `menu::close_menu`.

## Design system & UX rules

Stylesheet: `crates/client/assets/ui/app.css` (hot-reloads under `--features workbench`).
Themes: `.theme-grid82` and `.theme-arcade` on `UiRoot`; always style via semantic CSS custom properties (`--surface-*`, `--border-*`, `--accent`, `--ink-*`, `--intent-*`).
Fonts: `JetBrains Mono` / `JetBrains Mono Bold` + `Lucide` icon font (`icons.rs`).

### Controls that cannot act

A button or clickable row says so with `widgets::ControlState` (ready, busy, disabled with a reason), never with a class or a flag of its own: it drives `InteractionDisabled`, which the stylesheet reads as `:disabled` and the press observer refuses. Activation stays on pointer press (not `bevy_ui_widgets::Button`: a rebuild between press and release would lose the click).

An icon-only button takes a label (`spawn_icon_button`), shown as its tooltip; a disabled control's reason shows the same way unless it is written next to it (`tooltip::ReasonWritten`).

### Choosing the right component

- **Alert modal (`notice::Notices::push_alert` / `alert_ok`):** use when something breaks the user's flow (connection failure, unexpected disconnect) or requires an explicit choice (confirmations). Supports single `OK` or multiple `AlertButton`s with `AlertResolved`. Traps `Escape` and menu input while open.
- **Toast (`Notices::toast_info` / `toast_warn` / `toast_error`):** use for non-blocking, auto-dismissing feedback (`Info`, `Warning`, `Error`) in the bottom-right corner.
- **No idle status chrome:** do not display persistent "Offline" / "Not connected" pills or footer status lines when idle. Surface connection problems via an `Alert` when an attempt actually fails.
- **Continuous vs. discrete controls:** use click-and-drag sliders (`widgets::spawn_slider_row` / `menu::input::drag_sliders`) for continuous ranges (Audio mixer faders, player color HSV), and `-` / `+` steppers (`widgets::spawn_stepper_row`) only for small discrete lists (Interface Scale, Perf Overlay).
- **Dynamic text colors:** `bevy_flair` treats `TextColor` as inherited CSS and overwrites hand-set `TextColor`. Always use `shell::ink(rgb, alpha)` (`InlineStyle`) for code-chosen text colors.
- **Flexbox layout gotcha (Taffy):** never combine `justify-content: space-between` on a flex row with `margin-left: auto` on a child (double-offsets the child off-screen when wide).

The look preview is a second camera over a transparent slot (`menu::input::sync_look_preview_viewport`), not a UI node: it ignores UI clipping, so its rect is cut to the menu stage.

## Testing

```bash
cargo nextest run -p citronad-client-ui
```
