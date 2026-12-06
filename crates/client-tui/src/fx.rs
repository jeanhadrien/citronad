//! Short effects (`tachyonfx`) applied to the frame after the draws and
//! before the raster. The frame is redrawn from scratch every frame, so a
//! running effect re-applies itself each frame and its cells stay dirty until
//! it ends. All are dropped while [`FxSettings::enabled`] is off.

use bevy::platform::cell::SyncCell;
use bevy::prelude::*;
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::fx::{self, Glitch};
use tachyonfx::{Duration, Effect, EffectManager, Interpolation, Motion};

use super::Tui;
use client_core::settings::FxSettings;

// Rgb on purpose: the raster paints any other colour as the default text
// colour, and `Color::Black` as the translucent backing (`raster.rs`).
const WHITE: Color = Color::Rgb(255, 255, 255);
const BLACK: Color = Color::Rgb(0, 0, 0);

/// What an effect is for; starting one replaces the running one of the same
/// kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    #[default]
    Screen,
    Death,
    Rubber,
    Banner,
    Chat,
    /// The menu logo sweeps in.
    Title,
}

/// Menu screen appears cell by cell: duration.
pub const SCREEN_COALESCE_MS: u32 = 150;
/// Death panel: the panel coalesces over this long...
pub const DEATH_COALESCE_MS: u32 = 300;
/// ...while a glitch runs over it for this long.
pub const DEATH_GLITCH_MS: u32 = 400;
/// Share of the cells the death glitch touches.
pub const GLITCH_CELL_RATIO: f32 = 0.15;
/// Latest start of a glitch action after the effect begins (from 0).
pub const GLITCH_DELAY_MAX_MS: u32 = 80;
/// Shortest glitch action.
pub const GLITCH_ACTION_MIN_MS: u32 = 60;
/// Longest glitch action.
pub const GLITCH_ACTION_MAX_MS: u32 = 160;
/// The rubber gauge flashes white and settles over this long.
pub const RUBBER_FADE_MS: u32 = 400;
/// Round banner sweep: width of the soft edge.
pub const BANNER_SWEEP_WIDTH: u16 = 8;
/// Round banner sweep: randomness of the edge.
pub const BANNER_SWEEP_RANDOMNESS: u16 = 0;
/// Round banner sweep: duration.
pub const BANNER_SWEEP_MS: u32 = 300;
/// A new chat line fades in over this long.
pub const CHAT_FADE_MS: u32 = 250;
/// Menu logo: the sweep it appears with.
pub const TITLE_SWEEP_MS: u32 = 600;
/// Menu logo: width of the sweep's soft edge, in cells.
pub const TITLE_SWEEP_WIDTH: u16 = 20;

/// The numbers behind [`effect`]; a resource so the workbench can edit them.
/// A change shows from the next effect started.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct FxParams {
    #[reflect(@0.0..=1000.0)]
    pub screen_coalesce_ms: u32,
    #[reflect(@0.0..=1000.0)]
    pub death_coalesce_ms: u32,
    #[reflect(@0.0..=1500.0)]
    pub death_glitch_ms: u32,
    #[reflect(@0.0..=1.0)]
    pub glitch_cell_ratio: f32,
    #[reflect(@1.0..=500.0)]
    pub glitch_delay_max_ms: u32,
    #[reflect(@0.0..=500.0)]
    pub glitch_action_min_ms: u32,
    #[reflect(@1.0..=500.0)]
    pub glitch_action_max_ms: u32,
    #[reflect(@0.0..=1500.0)]
    pub rubber_fade_ms: u32,
    #[reflect(@0.0..=40.0)]
    pub banner_sweep_width: u16,
    #[reflect(@0.0..=40.0)]
    pub banner_sweep_randomness: u16,
    #[reflect(@0.0..=1500.0)]
    pub banner_sweep_ms: u32,
    #[reflect(@0.0..=1500.0)]
    pub chat_fade_ms: u32,
    #[reflect(@0.0..=3000.0)]
    pub title_sweep_ms: u32,
    #[reflect(@1.0..=80.0)]
    pub title_sweep_width: u16,
}

impl Default for FxParams {
    fn default() -> Self {
        FxParams {
            screen_coalesce_ms: SCREEN_COALESCE_MS,
            death_coalesce_ms: DEATH_COALESCE_MS,
            death_glitch_ms: DEATH_GLITCH_MS,
            glitch_cell_ratio: GLITCH_CELL_RATIO,
            glitch_delay_max_ms: GLITCH_DELAY_MAX_MS,
            glitch_action_min_ms: GLITCH_ACTION_MIN_MS,
            glitch_action_max_ms: GLITCH_ACTION_MAX_MS,
            rubber_fade_ms: RUBBER_FADE_MS,
            banner_sweep_width: BANNER_SWEEP_WIDTH,
            banner_sweep_randomness: BANNER_SWEEP_RANDOMNESS,
            banner_sweep_ms: BANNER_SWEEP_MS,
            chat_fade_ms: CHAT_FADE_MS,
            title_sweep_ms: TITLE_SWEEP_MS,
            title_sweep_width: TITLE_SWEEP_WIDTH,
        }
    }
}

/// Register [`FxParams`], the manager and its systems.
pub fn add_fx(app: &mut App) {
    app.init_resource::<FxParams>();
    app.init_resource::<Effects>();
    app.add_systems(
        Update,
        (
            sync_params.run_if(resource_changed::<FxParams>),
            run.in_set(super::TuiSet::Fx),
        )
            .chain(),
    );
}

#[derive(Resource)]
/// The manager, the part of a millisecond not yet fed to it (tachyonfx counts
/// whole milliseconds) and a copy of the [`FxParams`] new effects are built
/// from.
pub struct Effects(SyncCell<EffectManager<Slot>>, std::time::Duration, FxParams);

impl Default for Effects {
    fn default() -> Self {
        Effects(
            SyncCell::new(EffectManager::default()),
            Default::default(),
            FxParams::default(),
        )
    }
}

impl Effects {
    /// Start the effect for `kind` over `area` (the cells it may touch).
    pub fn start(&mut self, kind: Slot, area: Rect) {
        let effect = effect(kind, &self.2).with_area(area);
        self.0.get().add_unique_effect(kind, effect);
    }

    /// End the running effect for `kind`, if any.
    pub fn stop(&mut self, kind: Slot) {
        self.0.get().cancel_unique_effect(kind);
    }
}

fn sync_params(params: Res<FxParams>, mut effects: ResMut<Effects>) {
    effects.2 = params.clone();
}

/// The effect of each kind: short, and fixed in length.
fn effect(kind: Slot, p: &FxParams) -> Effect {
    match kind {
        // A menu screen appears cell by cell.
        Slot::Screen => fx::coalesce(p.screen_coalesce_ms),
        Slot::Death => fx::parallel(&[
            fx::coalesce(p.death_coalesce_ms),
            fx::with_duration(
                Duration::from_millis(p.death_glitch_ms),
                Effect::new(
                    Glitch::builder()
                        .cell_glitch_ratio(p.glitch_cell_ratio)
                        .action_start_delay_ms(0..p.glitch_delay_max_ms)
                        .action_ms(p.glitch_action_min_ms..p.glitch_action_max_ms)
                        .build(),
                ),
            ),
        ]),
        // The gauge flashes white and settles to its colour.
        Slot::Rubber => fx::fade_from_fg(WHITE, (p.rubber_fade_ms, Interpolation::SineOut)),
        Slot::Banner => fx::sweep_in(
            Motion::LeftToRight,
            p.banner_sweep_width,
            p.banner_sweep_randomness,
            BLACK,
            (p.banner_sweep_ms, Interpolation::QuadOut),
        ),
        Slot::Chat => fx::fade_from_fg(BLACK, (p.chat_fade_ms, Interpolation::Linear)),
        Slot::Title => fx::sweep_in(
            Motion::LeftToRight,
            p.title_sweep_width,
            0,
            BLACK,
            (p.title_sweep_ms, Interpolation::QuadOut),
        ),
    }
}

/// Apply the running effects to the frame, by the real time since last frame.
pub fn run(
    mut effects: ResMut<Effects>,
    mut tui: ResMut<Tui>,
    time: Res<Time<Real>>,
    settings: Res<FxSettings>,
) {
    if !settings.enabled {
        *effects.0.get() = EffectManager::default();
        return;
    }
    if effects.0.get().is_running() {
        let total = effects.1 + time.delta();
        let ms = total.as_millis() as u32;
        effects.1 = total - std::time::Duration::from_millis(ms.into());
        let area = tui.area();
        effects
            .0
            .get()
            .process_effects(Duration::from_millis(ms), &mut tui.buf, area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use tachyonfx::Duration;

    const AREA: Rect = Rect::new(0, 0, 20, 4);

    fn frame() -> Buffer {
        let mut buf = Buffer::empty(AREA);
        for y in 0..AREA.height {
            buf.set_string(0, y, "x".repeat(20), ratatui::style::Style::new());
        }
        buf
    }

    #[test]
    fn an_effect_touches_only_its_area_and_ends() {
        let mut fx = Effects::default();
        let area = Rect::new(5, 1, 6, 2);
        fx.start(Slot::Screen, area);
        let manager = fx.0.get();
        let mut buf = frame();
        // Past the effect's length: everything is back, and it has ended.
        manager.process_effects(Duration::from_millis(75), &mut buf, AREA);
        let blanked: Vec<_> = (0..4)
            .flat_map(|y| (0..20).map(move |x| (x, y)))
            .filter(|&(x, y)| buf[(x, y)].symbol() == " ")
            .collect();
        assert!(!blanked.is_empty());
        assert!(blanked.iter().all(|&(x, y)| area.contains((x, y).into())));
        let mut buf = frame();
        manager.process_effects(Duration::from_millis(200), &mut buf, AREA);
        assert!(!manager.is_running());
    }

    #[test]
    fn every_kind_ends() {
        for kind in [
            Slot::Screen,
            Slot::Death,
            Slot::Rubber,
            Slot::Banner,
            Slot::Chat,
            Slot::Title,
        ] {
            let mut fx = Effects::default();
            fx.start(kind, Rect::new(0, 0, 10, 2));
            let manager = fx.0.get();
            let mut buf = frame();
            for _ in 0..40 {
                manager.process_effects(Duration::from_millis(50), &mut buf, AREA);
            }
            assert!(!manager.is_running(), "{kind:?} did not end");
        }
    }
}
