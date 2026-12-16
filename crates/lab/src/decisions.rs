//! A hash of every bot decision of a run: the oracle for refactors that must
//! keep the bots exact (`tests/decisions.rs`).
//!
//! Each look folds in the tick, the rider, the steering action and, when the
//! look planned, the whole `Report` (goal, phase and goal target included)
//! with floats as raw bits. It does not
//! depend on the thread count (looks run in seat order inside one game, and
//! games are folded in game order) or on the build's rating id.

use bots::Decision;
use bots::plan::Action;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Running 64-bit FNV-1a over the words of the decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecisionHash(u64);

impl Default for DecisionHash {
    fn default() -> Self {
        Self(FNV_OFFSET)
    }
}

impl DecisionHash {
    pub fn value(self) -> u64 {
        self.0
    }

    fn word(&mut self, word: u32) {
        for byte in word.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
        }
    }

    /// Fold in one look of the rider `rider` at `tick`. A report names its
    /// target by entity bits, which depend on how many entities the world held
    /// before the riders (every resource is one): `rider_of` turns them into
    /// the run's own numbering, so the hash does not move when the world gains
    /// a resource.
    pub fn look(
        &mut self,
        tick: u32,
        rider: usize,
        decision: &Decision,
        rider_of: impl Fn(u64) -> u64,
    ) {
        self.word(tick);
        self.word(rider as u32);
        self.word(match decision.action {
            Action::Hold => 0,
            Action::Left => 1,
            Action::Right => 2,
        });
        let Some(report) = &decision.report else {
            self.word(0);
            return;
        };
        self.word(1);
        self.word(report.kind as u32);
        self.word(u32::from(report.mode.to_u8()));
        for score in report.scores {
            self.word(score.to_bits());
        }
        self.word(report.area);
        self.word(report.open);
        for term in report.terms.values() {
            self.word(term.to_bits());
        }
        self.word(report.horizon);
        self.rider(report.target.map(&rider_of));
        self.word(report.goal as u32);
        self.word(report.phase as u32);
        self.rider(report.goal_target.map(&rider_of));
    }

    fn rider(&mut self, rider: Option<u64>) {
        match rider {
            None => self.word(0),
            Some(rider) => {
                self.word(1);
                self.word(rider as u32);
                self.word((rider >> 32) as u32);
            }
        }
    }

    /// Fold in another hash (a game's, into a setup's), in call order.
    pub fn fold(&mut self, other: DecisionHash) {
        self.word(other.0 as u32);
        self.word((other.0 >> 32) as u32);
    }
}
