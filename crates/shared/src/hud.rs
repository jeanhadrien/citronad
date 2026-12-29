//! What a mode shows and sounds: plain data with wire caps.

use bevy_ecs::prelude::{Component, Message};
use bevy_math::{Rect, Vec2};
use serde::{Deserialize, Serialize};

/// Longest HUD or announcement string, in characters: a script writes them and
/// they are replicated to every client.
pub const MAX_HUD_TEXT: usize = 256;
/// Longest script error kept, in characters.
pub const MAX_HUD_ERROR: usize = 512;
pub const MAX_HUD_COUNTERS: usize = 8;
pub const MAX_HUD_BARS: usize = 4;

/// Cut `text` to `max` characters.
pub fn clip_text(text: &mut String, max: usize) {
    if let Some((end, _)) = text.char_indices().nth(max) {
        text.truncate(end);
    }
}

impl ModeHud {
    /// Held to the wire caps, its bars in range and its area finite.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.counters.truncate(MAX_HUD_COUNTERS);
        self.bars.truncate(MAX_HUD_BARS);
        let texts = [&mut self.message, &mut self.prompt, &mut self.objective];
        let texts = texts
            .into_iter()
            .flatten()
            .chain(self.banner.as_mut().map(|banner| &mut banner.text))
            .chain(
                self.counters
                    .iter_mut()
                    .flat_map(|c| [&mut c.label, &mut c.value]),
            )
            .chain(self.bars.iter_mut().map(|bar| &mut bar.label));
        for text in texts {
            clip_text(text, MAX_HUD_TEXT);
        }
        if let Some(error) = &mut self.error {
            clip_text(error, MAX_HUD_ERROR);
        }
        for bar in &mut self.bars {
            bar.fraction = if bar.fraction.is_nan() {
                0.0
            } else {
                bar.fraction.clamp(0.0, 1.0)
            };
        }
        self.goal_area = self
            .goal_area
            .filter(|area| area.min.iter().chain(&area.max).all(|v| v.is_finite()));
        self
    }
}

/// What a mode shows the player, on the match status entity.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModeHud {
    /// (step from 1, number of steps).
    pub step: Option<(u32, u32)>,
    /// A card over the scene; may hold `{left}`, `{right}`, `{brake}`.
    pub message: Option<String>,
    /// What to press to go on.
    pub prompt: Option<String>,
    /// Whether the message listens yet.
    pub input_ready: bool,
    /// A short line while riding.
    pub objective: Option<String>,
    pub banner: Option<HudBanner>,
    pub show_keys: bool,
    /// Draw the eye to the rubber gauge.
    pub pulse_rubber: bool,
    /// An area of the world to highlight.
    pub goal_area: Option<HudRect>,
    pub secs_left: Option<u32>,
    pub counters: Vec<HudCounter>,
    pub bars: Vec<HudBar>,
    /// A script's syntax or runtime error.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudBanner {
    pub text: String,
    pub kind: BannerKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BannerKind {
    #[default]
    Info,
    Pass,
    Fail,
    Done,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HudRect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl HudRect {
    pub fn to_rect(self) -> Rect {
        Rect::from_corners(Vec2::from(self.min), Vec2::from(self.max))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudCounter {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HudBar {
    pub label: String,
    /// 0 empty to 1 full.
    pub fraction: f32,
}

/// The state of the running mode, on its status entity.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldStatus {
    /// Mode display name (clipped to [`MAX_HUD_TEXT`]).
    pub mode_name: String,
    /// True while the simulation is held (a match countdown or a mode's pause).
    pub paused: bool,
    /// The server tick a scheduled countdown ends on (MATCH-12).
    pub unfreeze_tick: Option<u32>,
    /// True once a mode without a match finished (it holds on its end HUD).
    pub finished: bool,
}

impl WorldStatus {
    /// Whether `tick` is still held by a scheduled or open-ended pause.
    pub fn frozen(&self, tick: u32) -> bool {
        self.unfreeze_tick
            .is_some_and(|resume| (tick.wrapping_sub(resume) as i32) < 0)
            || (self.paused && self.unfreeze_tick.is_none())
    }
}

/// A sound a mode asks for, by name. The client decides what it sounds like.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModeCue {
    Tick,
    Pass,
    Fail,
    Done,
    Chime,
    Beep,
    Go,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_holds_until_its_resume_tick_across_a_wrap() {
        let scheduled = WorldStatus {
            paused: true,
            unfreeze_tick: Some(1),
            ..WorldStatus::default()
        };
        assert!(scheduled.frozen(u32::MAX));
        assert!(!scheduled.frozen(1));
        let open = WorldStatus {
            paused: true,
            ..WorldStatus::default()
        };
        assert!(open.frozen(0));
        assert!(!WorldStatus::default().frozen(0));
    }

    #[test]
    fn a_hud_is_held_to_the_wire_caps() {
        let long = "é".repeat(MAX_HUD_ERROR + 1);
        let hud = ModeHud {
            objective: Some(long.clone()),
            error: Some(long.clone()),
            counters: vec![
                HudCounter {
                    label: long.clone(),
                    value: long.clone(),
                };
                MAX_HUD_COUNTERS + 1
            ],
            bars: [f32::NAN, 7.0, -1.0, 0.5, 0.5]
                .map(|fraction| HudBar {
                    label: long.clone(),
                    fraction,
                })
                .to_vec(),
            goal_area: Some(HudRect {
                min: [f32::INFINITY, 0.0],
                max: [1.0, 1.0],
            }),
            ..ModeHud::default()
        }
        .sanitized();
        let chars = |text: &Option<String>| text.as_deref().map(|t| t.chars().count());
        assert_eq!(chars(&hud.objective), Some(MAX_HUD_TEXT));
        assert_eq!(chars(&hud.error), Some(MAX_HUD_ERROR));
        assert_eq!(hud.counters.len(), MAX_HUD_COUNTERS);
        assert_eq!(hud.counters[0].value.chars().count(), MAX_HUD_TEXT);
        assert_eq!(hud.bars.len(), MAX_HUD_BARS);
        let fractions: Vec<f32> = hud.bars.iter().map(|bar| bar.fraction).collect();
        assert_eq!(fractions, [0.0, 1.0, 0.0, 0.5]);
        assert_eq!(hud.goal_area, None);
    }
}
