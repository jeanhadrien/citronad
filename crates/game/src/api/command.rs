//! What a mode asks for: [`ModeCommand`]s, queued through [`ModeApi`] and
//! applied in order after the tick's call.

use shared::SimParams;
use tracing::warn;

use super::{
    MAX_COMMANDS_PER_TICK, ModeCue, ModeHud, ModeView, RiderHandle, SpawnKind, SpawnRiderSpec,
    ZoneSpec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundWinner {
    Rider(RiderHandle),
    Team(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModeCommand {
    // Arena.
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
    // Zones.
    AddZone(Box<ZoneSpec>),
    ClearZones,
    // Match.
    AddScore {
        handle: RiderHandle,
        delta: i32,
    },
    AddTeamScore {
        team: u8,
        delta: i32,
    },
    /// Different winners on one tick are a draw (RULE-3).
    EndRound {
        winner: Option<RoundWinner>,
        reason: Option<String>,
        end_match: bool,
    },
    // Hud.
    SetHud(Box<ModeHud>),
    Announce {
        text: String,
        color: u32,
    },
    PlayCue(ModeCue),
    // Session.
    /// The mode is over: it holds on its end HUD, the world stays.
    Finish,
}

/// One tick of a mode: what it sees, what it asks for, and its randomness.
/// Commands apply in order after the tick's call, so the view does not change.
pub struct ModeApi<'a> {
    view: &'a ModeView,
    commands: Vec<ModeCommand>,
    /// Commands over the cap this tick.
    dropped: u32,
    next_handle: u32,
    rng: &'a mut dyn FnMut() -> u64,
}

impl<'a> ModeApi<'a> {
    /// `next_handle` is the first free rider handle.
    pub fn new(view: &'a ModeView, next_handle: u32, rng: &'a mut dyn FnMut() -> u64) -> Self {
        Self {
            view,
            commands: Vec::new(),
            dropped: 0,
            next_handle,
            rng,
        }
    }

    /// The queued commands and the next free rider handle.
    pub fn finish_tick(self) -> (Vec<ModeCommand>, u32) {
        if self.dropped > 0 {
            warn!(
                dropped = self.dropped,
                "Mode: too many commands this tick, the rest dropped"
            );
        }
        (self.commands, self.next_handle)
    }

    pub fn view(&self) -> &'a ModeView {
        self.view
    }

    pub fn push(&mut self, command: ModeCommand) {
        if self.commands.len() < MAX_COMMANDS_PER_TICK {
            self.commands.push(command);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    /// Drop what this tick queued, for a mode that failed halfway.
    pub fn discard_commands(&mut self) {
        self.commands.clear();
    }

    pub fn set_walls(&mut self, walls: Vec<[f32; 4]>) {
        self.push(ModeCommand::SetWalls(walls));
    }

    pub fn set_physics(&mut self, physics: SimParams) {
        self.push(ModeCommand::SetPhysics(Box::new(physics)));
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.push(ModeCommand::SetPaused(paused));
    }

    /// The handle of the spawned rider: for a human its own, the first human's
    /// without a target. It names nobody if the spawn is refused.
    pub fn spawn_rider(&mut self, spec: SpawnRiderSpec) -> RiderHandle {
        let handle = if let SpawnKind::Human { target } = spec.kind {
            target
                .or_else(|| self.view.player().map(|rider| rider.handle))
                .unwrap_or(RiderHandle::PLAYER)
        } else {
            let handle = RiderHandle(self.next_handle);
            self.next_handle = self.next_handle.saturating_add(1);
            handle
        };
        self.push(ModeCommand::SpawnRider { handle, spec });
        handle
    }

    pub fn retire_rider(&mut self, handle: RiderHandle) {
        self.push(ModeCommand::RetireRider(handle));
    }

    pub fn retire_all(&mut self) {
        self.push(ModeCommand::RetireAll);
    }

    pub fn add_zone(&mut self, zone: ZoneSpec) {
        self.push(ModeCommand::AddZone(Box::new(zone)));
    }

    pub fn clear_zones(&mut self) {
        self.push(ModeCommand::ClearZones);
    }

    pub fn add_score(&mut self, handle: RiderHandle, delta: i32) {
        self.push(ModeCommand::AddScore { handle, delta });
    }

    pub fn add_team_score(&mut self, team: u8, delta: i32) {
        self.push(ModeCommand::AddTeamScore { team, delta });
    }

    pub fn end_round(
        &mut self,
        winner: Option<RoundWinner>,
        reason: Option<String>,
        end_match: bool,
    ) {
        self.push(ModeCommand::EndRound {
            winner,
            reason,
            end_match,
        });
    }

    pub fn set_hud(&mut self, hud: ModeHud) {
        self.push(ModeCommand::SetHud(Box::new(hud)));
    }

    pub fn announce(&mut self, text: impl Into<String>, color: u32) {
        let text = text.into();
        self.push(ModeCommand::Announce { text, color });
    }

    pub fn play_cue(&mut self, cue: ModeCue) {
        self.push(ModeCommand::PlayCue(cue));
    }

    pub fn finish(&mut self) {
        self.push(ModeCommand::Finish);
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
