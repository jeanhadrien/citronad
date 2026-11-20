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
use crate::render::FxSettings;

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
}

#[derive(Resource)]
/// The manager, and the part of a millisecond not yet fed to it (tachyonfx counts
/// whole milliseconds).
pub struct Effects(SyncCell<EffectManager<Slot>>, std::time::Duration);

impl Default for Effects {
    fn default() -> Self {
        Effects(SyncCell::new(EffectManager::default()), Default::default())
    }
}

impl Effects {
    /// Start the effect for `kind` over `area` (the cells it may touch).
    pub fn start(&mut self, kind: Slot, area: Rect) {
        self.0
            .get()
            .add_unique_effect(kind, effect(kind).with_area(area));
    }
}

/// The effect of each kind: short, and fixed in length.
fn effect(kind: Slot) -> Effect {
    match kind {
        // A menu screen appears cell by cell.
        Slot::Screen => fx::coalesce(150),
        Slot::Death => fx::parallel(&[
            fx::coalesce(300),
            fx::with_duration(
                Duration::from_millis(400),
                Effect::new(
                    Glitch::builder()
                        .cell_glitch_ratio(0.15)
                        .action_start_delay_ms(0..80)
                        .action_ms(60..160)
                        .build(),
                ),
            ),
        ]),
        // The gauge flashes white and settles to its colour.
        Slot::Rubber => fx::fade_from_fg(WHITE, (400, Interpolation::SineOut)),
        Slot::Banner => fx::sweep_in(
            Motion::LeftToRight,
            8,
            0,
            BLACK,
            (300, Interpolation::QuadOut),
        ),
        Slot::Chat => fx::fade_from_fg(BLACK, (250, Interpolation::Linear)),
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
