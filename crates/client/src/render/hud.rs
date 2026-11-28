//! Rubber and speed gauges (bottom-left) and ping badge (top-right), drawn
//! into the terminal grid (`tui/`).
//!
//! Values come from the local predicted rider; the gauges show only while
//! Playing, menu closed, local rider alive.

use bevy::prelude::*;
use lightyear::prelude::{Client, Link};
use ratatui::layout::{Alignment, Margin, Rect};
use shared::{Arena, IsAlive, Player, Rubber, SimParams, SpeedMult};

use crate::audio::AudioSettings;
use crate::menu::MenuState;
use crate::play::{GameView, LocalRider};
use crate::sim::NetSim;
use crate::theme::{RUBBER_AMBER_MAX, RUBBER_RED_MAX, Theme};
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{GAUGE_CELLS, backed, gauge, stack, text};
use crate::tui::{Tui, TuiSet};

/// The ping is re-read this often: a live value would redraw every frame.
const PING_REFRESH_SECS: f64 = 2.0;
/// The `SPD` number is re-read this often (about 4 Hz) for the same reason.
const SPEED_REFRESH_SECS: f64 = 0.25;

/// The HUD's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct HudParams {
    #[reflect(@0.05..=5.0)]
    pub ping_refresh_secs: f64,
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
            ping_refresh_secs: PING_REFRESH_SECS,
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

// Measured round-trip time as "ping 21ms"; empty until Lightyear has a sample.
pub fn format_ping(rtt: std::time::Duration) -> Option<String> {
    (!rtt.is_zero()).then(|| format!("ping {}ms", rtt.as_millis()))
}

/// The ping text and when it was read.
#[derive(Default)]
pub struct PingShown {
    at: f64,
    text: Option<String>,
}

/// Top-right badge while playing: measured ping and (loudly) whether the
/// network is being simulated, so it is never mistaken for real conditions,
/// and whether the sound is muted.
/// Unlike the gauges it stays up while dead.
pub fn draw_status_badge(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<HudParams>,
    time: Res<Time<Real>>,
    sim: Option<Res<NetSim>>,
    audio: Option<Res<AudioSettings>>,
    links: Query<&Link, With<Client>>,
    mut shown: Local<PingShown>,
) {
    if !view.live() || menu.open {
        return;
    }
    let now = time.elapsed_secs_f64();
    if now - shown.at >= params.ping_refresh_secs {
        shown.at = now;
        shown.text = links
            .iter()
            .next()
            .and_then(|link| format_ping(link.stats.rtt));
    }
    let mut lines = vec![];
    if let Some(ping) = &shown.text {
        lines.push(backed(vec![text(ping.clone(), theme.body)]));
    }
    if let Some(sim) = sim {
        lines.push(backed(vec![text(sim.label(), theme.warn)]));
    }
    if audio.is_some_and(|audio| audio.muted) {
        lines.push(backed(vec![text("MUTED", theme.warn)]));
    }
    let area = tui.area().inner(Margin::new(1, 1));
    stack(&mut tui.buf, area, Alignment::Right, false, lines);
}

/// The `RUB` and `SPD` gauges.
pub fn draw_hud(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<HudParams>,
    arena: Query<&SimParams, With<Arena>>,
    players: Query<(&Rubber, &SpeedMult, &IsAlive), (With<Player>, With<LocalRider>)>,
    mut fx: ResMut<Effects>,
    time: Res<Time<Real>>,
    mut was_red: Local<bool>,
    mut readout: Local<(f64, f32)>,
) {
    let local = players.iter().next();
    if !hud_visible(view.live(), menu.open, local.map(|(_, _, alive)| alive.0)) {
        return;
    }
    let Some((rubber, speed, _)) = local else {
        return;
    };
    let physics = room_physics(&arena);
    let fraction = rubber_fraction(rubber.0, physics.base_rubber);
    let now = time.elapsed_secs_f64();
    if now - readout.0 >= params.speed_refresh_secs {
        *readout = (now, speed.0);
    }
    let lines = vec![
        gauge(
            "RUB",
            fraction,
            &format!("{}%", rubber_percent(fraction)),
            theme.rubber_color(fraction, params.rubber_red_max, params.rubber_amber_max),
            &theme,
            params.gauge_cells,
        ),
        gauge(
            "SPD",
            speed.0 / physics.max_speed_mult,
            &format!("{:.1}x", readout.1),
            theme.accent,
            &theme,
            params.gauge_cells,
        ),
    ];
    let area = tui.area().inner(Margin::new(1, 1));
    let rub = Rect::new(
        area.x,
        area.bottom().saturating_sub(2),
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
    use lightyear::prelude::{Connected, Controlled, PeerId, Predicted, RemoteId};

    #[test]
    fn ping_text_waits_for_a_sample() {
        assert_eq!(format_ping(std::time::Duration::ZERO), None);
        assert_eq!(
            format_ping(std::time::Duration::from_millis(21)).as_deref(),
            Some("ping 21ms")
        );
    }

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
        world.spawn((Player, Rubber(1.0), IsAlive(true)));
        let rider = world
            .spawn((
                Player,
                Controlled,
                Predicted,
                LocalRider,
                Rubber(SimParams::DEFAULT.base_rubber / 2.0),
                SpeedMult(1.5),
                IsAlive(true),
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

        world.entity_mut(rider).insert(Rubber(0.0));
        world.run_system_once(update_probe).unwrap();
        assert_eq!(world.resource::<Probe>().1, Some(0));

        world.resource_mut::<MenuState>().open = true;
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world.resource_mut::<MenuState>().open = false;
        world.entity_mut(rider).insert(IsAlive(false));
        world.run_system_once(update_probe).unwrap();
        assert!(!world.resource::<Probe>().0);

        world
            .entity_mut(rider)
            .insert((IsAlive(true), Rubber(SimParams::DEFAULT.base_rubber)));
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
        players: Query<(&Rubber, &SpeedMult, &IsAlive), (With<Player>, With<LocalRider>)>,
        arena: Query<&SimParams, With<Arena>>,
        probe: Option<ResMut<Probe>>,
    ) {
        let local = players.iter().next();
        let visible = hud_visible(view.live(), menu.open, local.map(|(_, _, alive)| alive.0));
        let Some(mut probe) = probe else { return };
        probe.0 = visible;
        let Some((rubber, _, _)) = local.filter(|_| visible) else {
            return;
        };
        probe.1 = Some(rubber_percent(rubber_fraction(
            rubber.0,
            room_physics(&arena).base_rubber,
        )));
    }
}
