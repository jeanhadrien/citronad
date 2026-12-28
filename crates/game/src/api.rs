//! The Engine API: the plain-Rust vocabulary a mode is written against. A mode
//! reads an [`EngineView`] of the tick and queues [`EngineCommand`]s through
//! [`EngineApi`]; the runner ([`crate::experience`]) applies them. Riders and
//! zones are named by handles, never by entity.

use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use bevy_math::{Rect, Vec2};
use serde::{Deserialize, Serialize};
use shared::{ArenaSize, SimParams, Turn};
use tracing::warn;

/// A scripted move and a start heading, as a [`SpawnRiderSpec`] takes them, and
/// the reader of written scripts.
pub use scene::{Action, Heading, Time, parse_script};

/// Most commands one tick may queue; the rest are dropped.
pub const MAX_COMMANDS_PER_TICK: usize = 256;

/// A rider, for the whole experience. Never reused.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct RiderHandle(pub u32);

impl RiderHandle {
    /// The human of a solo experience.
    pub const PLAYER: Self = Self(0);
}

/// A zone, by its place in the room's list.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ZoneHandle(pub u32);

/// The world as a mode sees it on one tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineView {
    /// Ticks elapsed in the experience, paused ones included.
    pub tick: u64,
    pub hz: f64,
    pub dt: f32,
    pub arena_size: ArenaSize,
    pub physics: SimParams,
    pub paused: bool,
    /// Humans by join order, then spawned riders by handle.
    pub riders: Vec<RiderView>,
    pub human_input: HumanInputView,
    /// This tick's deaths.
    pub deaths: Vec<DeathView>,
    pub zones: Vec<ZoneView>,
    pub time_up: bool,
    pub no_humans: bool,
}

impl EngineView {
    pub fn rider(&self, handle: RiderHandle) -> Option<&RiderView> {
        self.riders.iter().find(|rider| rider.handle == handle)
    }

    /// The first rider of that name.
    pub fn rider_by_name(&self, name: &str) -> Option<&RiderView> {
        self.riders.iter().find(|rider| rider.name == name)
    }

    /// The first human rider.
    pub fn player(&self) -> Option<&RiderView> {
        self.riders.iter().find(|rider| rider.is_human)
    }

    /// The living riders inside the rectangle of two opposite corners.
    pub fn riders_in_rect(&self, min: Vec2, max: Vec2) -> Vec<RiderHandle> {
        let area = Rect::from_corners(min, max);
        self.riders
            .iter()
            .filter(|rider| rider.alive && area.contains(rider.position))
            .map(|rider| rider.handle)
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RiderView {
    pub handle: RiderHandle,
    pub name: String,
    pub is_human: bool,
    pub alive: bool,
    pub position: Vec2,
    pub heading: Vec2,
    /// Realized speed, world units per second (walls slow it).
    pub speed: f32,
    /// Cruise multiplier, what [`EngineApi::set_speed_mult`] sets.
    pub speed_mult: f32,
    pub rubber: f32,
    pub rubber_ratio: f32,
    pub colliding: bool,
    pub braking: bool,
    /// A turn pressed now would be executed.
    pub may_turn: bool,
    pub team: Option<u8>,
    pub score: i32,
    pub kills: u32,
    pub deaths: u32,
}

/// The first human's input on this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HumanInputView {
    pub turn: Turn,
    pub brake: bool,
    /// Pressed on this tick, not held on the last one.
    pub brake_pressed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeathView {
    pub victim: RiderHandle,
    pub victim_name: String,
    /// Whose trail the victim hit; `None` for a wall.
    pub killer: Option<RiderHandle>,
    pub killer_name: Option<String>,
    pub is_wall: bool,
    pub is_self: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZoneView {
    pub handle: ZoneHandle,
    pub name: String,
    pub center: Vec2,
    /// Half the diagonal for a rectangle.
    pub radius: f32,
    pub team: Option<u8>,
    pub progress: f32,
    pub captured: bool,
}

/// What a mode shows the player. Plain data, so it can be replicated.
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// A sound a mode asks for, by name. The client decides what it sounds like.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeCue {
    Tick,
    Pass,
    Fail,
    Done,
    Chime,
    Beep,
    Go,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpawnRiderSpec {
    /// Also seeds a safe spawn and a bot's brain.
    pub name: String,
    pub kind: SpawnKind,
    /// A fixed start; `None` asks for a safe spawn.
    pub at: Option<(Vec2, Heading)>,
    /// Starting cruise multiplier, 1 by default.
    pub speed: Option<f32>,
    /// Starting rubber, the arena's full rubber by default.
    pub rubber: Option<f32>,
    /// Corners laid already, oldest first; needs `at`.
    pub trail: Vec<Vec2>,
}

impl SpawnRiderSpec {
    /// A safe spawn with the default speed and rubber.
    pub fn new(name: impl Into<String>, kind: SpawnKind) -> Self {
        Self {
            name: name.into(),
            kind,
            at: None,
            speed: None,
            rubber: None,
            trail: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpawnKind {
    /// Places the human's rider in a new life.
    Human,
    /// Moves by tick from its placement.
    Scripted { script: BTreeMap<u32, Action> },
    /// `build` is a personality name (`bots::spec::BuildSpec`).
    Bot {
        build: String,
        difficulty: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// The inner walls, `[x1, y1, x2, y2]`; only while nobody rides.
    SetWalls(Vec<[f32; 4]>),
    SetPhysics(Box<SimParams>),
    SetPaused(bool),
    SpawnRider {
        handle: RiderHandle,
        spec: SpawnRiderSpec,
    },
    RetireRider(RiderHandle),
    RetireAll,
    SetSpeedMult {
        handle: RiderHandle,
        mult: f32,
    },
    SetRubber {
        handle: RiderHandle,
        rubber: f32,
    },
    AddScore {
        handle: RiderHandle,
        delta: i32,
    },
    Announce {
        text: String,
        color: u32,
    },
    SetHud(Box<ModeHud>),
    PlayCue(ModeCue),
    EndRound {
        winner: Option<RiderHandle>,
        reason: Option<String>,
    },
    EndExperience,
}

/// One tick of a mode: what it sees, what it asks for, and its randomness.
/// Commands apply in order after the tick's call, so the view does not change.
pub struct EngineApi<'a> {
    view: &'a EngineView,
    commands: Vec<EngineCommand>,
    next_handle: u32,
    rng: &'a mut dyn FnMut() -> u64,
}

impl<'a> EngineApi<'a> {
    /// `next_handle` is the first free rider handle.
    pub fn new(view: &'a EngineView, next_handle: u32, rng: &'a mut dyn FnMut() -> u64) -> Self {
        Self {
            view,
            commands: Vec::new(),
            next_handle,
            rng,
        }
    }

    /// The queued commands and the next free rider handle.
    pub fn finish(self) -> (Vec<EngineCommand>, u32) {
        (self.commands, self.next_handle)
    }

    pub fn view(&self) -> &'a EngineView {
        self.view
    }

    pub fn push(&mut self, command: EngineCommand) {
        if self.commands.len() < MAX_COMMANDS_PER_TICK {
            self.commands.push(command);
        } else {
            warn!(?command, "Mode: too many commands this tick, one dropped");
        }
    }

    /// Drop what this tick queued, for a mode that failed halfway.
    pub fn discard_commands(&mut self) {
        self.commands.clear();
    }

    pub fn set_walls(&mut self, walls: Vec<[f32; 4]>) {
        self.push(EngineCommand::SetWalls(walls));
    }

    pub fn set_physics(&mut self, physics: SimParams) {
        self.push(EngineCommand::SetPhysics(Box::new(physics)));
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.push(EngineCommand::SetPaused(paused));
    }

    /// The handle of the spawned rider ([`RiderHandle::PLAYER`] for the human).
    /// It names nobody if the spawn is refused.
    pub fn spawn_rider(&mut self, spec: SpawnRiderSpec) -> RiderHandle {
        let handle = if spec.kind == SpawnKind::Human {
            RiderHandle::PLAYER
        } else {
            let handle = RiderHandle(self.next_handle);
            self.next_handle = self.next_handle.saturating_add(1);
            handle
        };
        self.push(EngineCommand::SpawnRider { handle, spec });
        handle
    }

    pub fn retire_rider(&mut self, handle: RiderHandle) {
        self.push(EngineCommand::RetireRider(handle));
    }

    pub fn retire_all(&mut self) {
        self.push(EngineCommand::RetireAll);
    }

    pub fn set_speed_mult(&mut self, handle: RiderHandle, mult: f32) {
        self.push(EngineCommand::SetSpeedMult { handle, mult });
    }

    pub fn set_rubber(&mut self, handle: RiderHandle, rubber: f32) {
        self.push(EngineCommand::SetRubber { handle, rubber });
    }

    pub fn add_score(&mut self, handle: RiderHandle, delta: i32) {
        self.push(EngineCommand::AddScore { handle, delta });
    }

    pub fn announce(&mut self, text: impl Into<String>, color: u32) {
        let text = text.into();
        self.push(EngineCommand::Announce { text, color });
    }

    pub fn set_hud(&mut self, hud: ModeHud) {
        self.push(EngineCommand::SetHud(Box::new(hud)));
    }

    pub fn play_cue(&mut self, cue: ModeCue) {
        self.push(EngineCommand::PlayCue(cue));
    }

    pub fn end_round(&mut self, winner: Option<RiderHandle>, reason: Option<String>) {
        self.push(EngineCommand::EndRound { winner, reason });
    }

    pub fn end_experience(&mut self) {
        self.push(EngineCommand::EndExperience);
    }

    /// The next seeded draw.
    pub fn draw_u64(&mut self) -> u64 {
        (self.rng)()
    }

    /// The next seeded draw, in `0.0..1.0`.
    pub fn draw_f32(&mut self) -> f32 {
        // The 24 high bits: every value is exact in an `f32`.
        (self.draw_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_cannot_queue_more_than_the_cap() {
        let view = EngineView::default();
        let mut rng = || u64::MAX;
        let mut api = EngineApi::new(&view, 1, &mut rng);
        assert!(api.draw_f32() < 1.0);
        for _ in 0..MAX_COMMANDS_PER_TICK + 5 {
            api.retire_all();
        }
        assert_eq!(api.finish().0.len(), MAX_COMMANDS_PER_TICK);
    }
}
