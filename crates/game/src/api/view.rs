//! What a mode reads of one tick: [`ModeView`].

use std::collections::BTreeMap;

use shared::{ArenaSize, MatchPhase, SimParams};

use super::{DeathView, HumanInputView, RiderHandle, RiderView, ZoneHandle, ZoneView};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModeView {
    /// Ticks the mode has run, paused ones included; in a match, `Playing`
    /// ticks.
    pub tick: u64,
    pub hz: f64,
    pub dt: f32,
    /// Nothing is sent anywhere.
    pub is_local: bool,
    pub arena_size: ArenaSize,
    pub physics: SimParams,
    pub paused: bool,
    pub finished: bool,
    /// Without a match, humans by join order then spawned riders by handle; in
    /// a match, the match's own order (bots by seat, then humans).
    pub riders: Vec<RiderView>,
    /// Every human's input on this tick.
    pub inputs: BTreeMap<RiderHandle, HumanInputView>,
    pub deaths: Vec<DeathView>,
    pub zones: Vec<ZoneView>,
    pub zone_events: Vec<ZoneEventView>,
    /// `None` without a match.
    pub match_view: Option<MatchPhaseView>,
    pub no_humans: bool,
}

impl ModeView {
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

    /// The first human's input.
    pub fn player_input(&self) -> Option<HumanInputView> {
        self.inputs.get(&self.player()?.handle).copied()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneEventView {
    pub zone: ZoneHandle,
    pub kind: ZoneEventKind,
    /// Who entered or exited; for a conquest, only a conqueror with no team.
    pub rider: Option<RiderHandle>,
    /// The conquering team, or the rider's.
    pub team: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneEventKind {
    Entered,
    Exited,
    Conquered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchPhaseView {
    pub phase: MatchPhase,
    /// From 1.
    pub round: u32,
    pub rounds: u32,
    pub secs_left: Option<u32>,
    pub time_up: bool,
}
