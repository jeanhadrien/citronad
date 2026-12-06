//! Rubber, brake and speed gauges (bottom-left) and status badge (top-right),
//! drawn into the terminal grid (`tui/`).
//!
//! Values come from the local predicted rider; the gauges show only while
//! Playing, menu closed, local rider alive. The brake gauge only in a room with
//! a brake (`docs/specs/gameplay/brake.md` BRK-14, BRK-24).

use bevy::prelude::*;
use ratatui::layout::{Alignment, Margin, Rect};
use shared::{Arena, Drive, Life, Player, SimParams, SpeedMult};

use crate::audio::AudioSettings;
use crate::menu::MenuState;
use crate::play::{GameView, LocalRider};
use crate::sim::NetSim;
use crate::theme::{RUBBER_AMBER_MAX, RUBBER_RED_MAX, Theme};
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{GAUGE_CELLS, backed, gauge, stack, text};
use crate::tui::{Tui, TuiSet};

/// The `SPD` number is re-read this often (about 4 Hz): a live value would
/// redraw every frame.
const SPEED_REFRESH_SECS: f64 = 0.25;

/// The HUD's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct HudParams {
    #[reflect(@0.02..=2.0)]
    pub speed_refresh_secs: f64,
    #[reflect(@2.0..=24.0)]
    pub gauge_cells: usize,
    #[reflect(@0.0..=1.0)]
    pub rubber_red_max: f32,
    #[reflect(@0.0..=1.0)]
    pub rubber_amber_max: f32,
}

impl Default for HudParams {
    fn default() -> Self {
        HudParams {
            speed_refresh_secs: SPEED_REFRESH_SECS,
            gauge_cells: GAUGE_CELLS,
            rubber_red_max: RUBBER_RED_MAX,
            rubber_amber_max: RUBBER_AMBER_MAX,
        }
    }
}

pub fn hud_visible(live: bool, menu_open: bool, alive: Option<bool>) -> bool {
    live && !menu_open && alive.is_some_and(|a| a)
}

/// The room's physics as the HUD scales by it: the replicated `SimParams` of
/// the arena, the compiled defaults before it has arrived.
pub fn room_physics(arena: &Query<&SimParams, With<Arena>>) -> SimParams {
    arena.single().copied().unwrap_or_default()
}

// Rubber fraction clamped to [0, 1] of the room's `base_rubber`.
pub fn rubber_fraction(rubber: f32, base_rubber: f32) -> f32 {
    (rubber / base_rubber).clamp(0.0, 1.0)
}

pub fn rubber_percent(fraction: f32) -> u32 {
    (fraction * 100.0).round() as u32
}

/// A room whose brake strength is zero has no brake, hence no gauge.
pub fn has_brake(physics: &SimParams) -> bool {
    physics.brake_decel_per_sec != 0.0
}

/// Top-right badge while playing: (loudly) whether the network is being
/// simulated, so it is never mistaken for real conditions, and whether the
/// sound is muted. Unlike the gauges it stays up while dead.
pub fn draw_status_badge(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    sim: Option<Res<NetSim>>,
    audio: Option<Res<AudioSettings>>,
) {
    if !view.live() || menu.open {
        return;
    }
    let mut lines = vec![];
    if let Some(sim) = sim {
        lines.push(backed(vec![text(sim.label(), theme.warn)]));
    }
    if audio.is_some_and(|audio| audio.muted) {
        lines.push(backed(vec![text("MUTED", theme.warn)]));
    }
    let area = tui.area().inner(Margin::new(1, 1));
    stack(&mut tui.buf, area, Alignment::Right, false, lines);
}

/// The `RUB`, `BRK` and `SPD` gauges.
pub fn draw_hud(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<HudParams>,
    arena: Query<&SimParams, With<Arena>>,
    players: Query<(&Drive, &SpeedMult, &Life), (With<Player>, With<LocalRider>)>,
    mut fx: ResMut<Effects>,
    time: Res<Time<Real>>,
    mut was_red: Local<bool>,
    mut readout: Local<(f64, f32)>,
) {
    let local = players.iter().next();
    if !hud_visible(view.live(), menu.open, local.map(|(.., life)| life.alive)) {
        return;
    }
    let Some((drive, speed, _)) = local else {
        return;
    };
    let physics = room_physics(&arena);
    let fraction = rubber_fraction(drive.rubber, physics.base_rubber);
    let now = time.elapsed_secs_f64();
    if now - readout.0 >= params.speed_refresh_secs {
        *readout = (now, speed.0);
    }
    let mut lines = vec![gauge(
        "RUB",
        fraction,
        &format!("{}%", rubber_percent(fraction)),
        theme.rubber_color(fraction, params.rubber_red_max, params.rubber_amber_max),
        &theme,
        params.gauge_cells,
    )];
    if has_brake(&physics) {
        let level = drive.brake_tank.clamp(0.0, 1.0);
        lines.push(gauge(
            "BRK",
            level,
            &format!("{}%", rubber_percent(level)),
            theme.body,
            &theme,
            params.gauge_cells,
        ));
    }
    lines.push(gauge(
        "SPD",
        speed.0 / physics.max_speed_mult,
        &format!("{:.1}x", readout.1),
        theme.accent,
        &theme,
        params.gauge_cells,
    ));
    let area = tui.area().inner(Margin::new(1, 1));
    let rub = Rect::new(
        area.x,
        area.bottom().saturating_sub(lines.len() as u16),
        lines[0].width() as u16,
        1,
    );
    stack(&mut tui.buf, area, Alignment::Left, true, lines);
    // The gauge flashes when rubber drops into the red band.
    let red = fraction <= params.rubber_red_max;
    if red && !*was_red {
        fx.start(Slot::Rubber, rub);
    }
    *was_red = red;
}

pub fn add_hud(app: &mut App) {
    app.init_resource::<HudParams>();
    // After the round bar (it wins on a narrow grid), before the scoreboard.
    app.add_systems(
        Update,
        (draw_hud, draw_status_badge)
            .in_set(TuiSet::Draw)
            .after(super::round::draw_round)
            .before(super::scoreboard::draw_scoreboard),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectionPhase, Session};
    use bevy::ecs::system::RunSystemOnce;
    use lightyear::prelude::{Client, Connected, Controlled, PeerId, Predicted, RemoteId};

    #[test]
    fn rubber_math_matches_old_meters() {
        assert_eq!(rubber_fraction(60.0, 120.0), 0.5);
        // A room with another cap scales by it.
        assert_eq!(rubber_fraction(60.0, 240.0), 0.25);
        assert_eq!(rubber_percent(0.5), 50);
        assert_eq!(rubber_percent(1.0), 100);
    }

    #[test]
    fn hud_shows_only_while_playing_with_live_rider() {
        assert!(hud_visible(true, false, Some(true)));
        assert!(!hud_visible(true, true, Some(true)));
        assert!(!hud_visible(true, false, Some(false)));
        assert!(!hud_visible(true, false, None));
        assert!(!hud_visible(false, false, Some(true)));
    }

    #[test]
    fn meters_follow_local_prediction_and_session_lifecycle() {
        let mut world = World::new();
        world.init_resource::<Session>();
        world.init_resource::<MenuState>();
        world.init_resource::<Probe>();

        // No client yet: nothing visible.
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world.spawn((Client::default(), RemoteId(PeerId::Server), Connected));
        // Confirmed/remote copies must never supply the HUD values.
        world.spawn((
            Player,
            Drive {
                rubber: 1.0,
                ..Drive::default()
            },
            Life::living(None),
        ));
        let rider = world
            .spawn((
                Player,
                Controlled,
                Predicted,
                LocalRider,
                Drive {
                    rubber: SimParams::DEFAULT.base_rubber / 2.0,
                    ..Drive::default()
                },
                SpeedMult(1.5),
                Life::living(None),
            ))
            .id();
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world.resource_mut::<MenuState>().open = false;
        world.run_system_once(update_probe).unwrap();
        let probe = world.resource::<Probe>();
        assert!(probe.0);
        assert_eq!(probe.1, Some(50));

        world.get_mut::<Drive>(rider).unwrap().rubber = 0.0;
        world.run_system_once(update_probe).unwrap();
        assert_eq!(world.resource::<Probe>().1, Some(0));

        world.resource_mut::<MenuState>().open = true;
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world.resource_mut::<MenuState>().open = false;
        world.get_mut::<Life>(rider).unwrap().alive = false;
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world.get_mut::<Life>(rider).unwrap().alive = true;
        world.get_mut::<Drive>(rider).unwrap().rubber = SimParams::DEFAULT.base_rubber;
        world.run_system_once(update_probe).unwrap();
        let probe = world.resource::<Probe>();
        assert!(probe.0);
        assert_eq!(probe.1, Some(100));

        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Disconnecting);
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world.despawn(rider);
        world
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);
    }

    // Mirrors draw_hud's lookup + visibility without needing a frame.
    #[derive(Resource, Default)]
    struct Probe(bool, Option<u32>);

    fn update_probe(
        view: GameView,
        menu: Res<MenuState>,
        players: Query<(&Drive, &SpeedMult, &Life), (With<Player>, With<LocalRider>)>,
        arena: Query<&SimParams, With<Arena>>,
        probe: Option<ResMut<Probe>>,
    ) {
        let local = players.iter().next();
        let visible = hud_visible(view.live(), menu.open, local.map(|(_, _, life)| life.alive));
        let Some(mut probe) = probe else { return };
        probe.0 = visible;
        let Some((drive, _, _)) = local.filter(|_| visible) else {
            return;
        };
        probe.1 = Some(rubber_percent(rubber_fraction(
            drive.rubber,
            room_physics(&arena).base_rubber,
        )));
    }
}
