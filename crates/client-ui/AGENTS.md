# `crates/client-ui`

Native `bevy_ui` + `bevy_flair` client UI (desktop + `wasm32`) and egui dev overlays. No 3D rendering (`client-render`), no audio (`client-audio`), and no embedded server (`client-host`).

## Layering & rendering invariants

- `UiRoot` (`shell.rs`) mounts on the main 3D world camera (`order: 0`, `IsDefaultUiCamera`, `Msaa::Sample4`) with three stacked full-screen layers in paint order:
  1. `OverlayLayer` — in-game HUD, chat, round bar, scoreboard, death card, tutorial, projected rider name tags.
  2. `MenuLayer` — Arena Command menu (`menu.rs`).
  3. `NoticeLayer` — global blocking `Alert` modals and corner `Toast` stack (`notice.rs`).
- Overlay cameras above `order: 0` (`LookPreview` at `order: 2`, egui at `order: 3`) use `Msaa::Off` and `ClearColorConfig::Custom(Color::NONE)` so they render to a clean transparent offscreen target and alpha-blend over the swapchain without resolving MSAA over `bevy_ui`.

## Design system & UX rules

Stylesheet: `crates/client/assets/ui/app.css` (hot-reloads under `--features workbench`).
Themes: `.theme-grid82` and `.theme-arcade` on `UiRoot`; always style via semantic CSS custom properties (`--surface-*`, `--border-*`, `--accent`, `--ink-*`, `--intent-*`).
Fonts: `JetBrains Mono` / `JetBrains Mono Bold` + `Lucide` icon font (`icons.rs`).

### Choosing the right component

- **Alert modal (`notice::Notices::push_alert` / `alert_ok`):** use when something breaks the user's flow (connection failure, unexpected disconnect) or requires an explicit choice (confirmations). Supports single `OK` or multiple `AlertButton`s with `AlertResolved`. Traps `Escape` and menu input while open.
- **Toast (`Notices::toast_info` / `toast_warn` / `toast_error`):** use for non-blocking, auto-dismissing feedback (`Info`, `Warning`, `Error`) in the bottom-right corner.
- **No idle status chrome:** do not display persistent "Offline" / "Not connected" pills or footer status lines when idle. Surface connection problems via an `Alert` when an attempt actually fails.
- **Continuous vs. discrete controls:** use click-and-drag sliders (`spawn_slider_row` / `drag_sliders`) for continuous ranges (Audio mixer faders, Rider HSV), and `-` / `+` steppers (`spawn_stepper_row`) only for small discrete lists (Interface Scale, Perf Overlay).
- **Dynamic text colors:** `bevy_flair` treats `TextColor` as inherited CSS and overwrites hand-set `TextColor`. Always use `shell::ink(rgb, alpha)` (`InlineStyle`) for code-chosen text colors.
- **Flexbox layout gotcha (Taffy):** never combine `justify-content: space-between` on a flex row with `margin-left: auto` on a child (double-offsets the child off-screen when wide).

## Testing

```bash
cargo nextest run -p citronad-client-ui
```
