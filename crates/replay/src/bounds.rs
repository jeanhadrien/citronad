//! What one recording covers. A match starts when the status leaves `Free`
//! and ends [`END_TAIL_SECS`] into `MatchOver` (or when `MatchOver` ends
//! sooner), or when the room falls back to `Free`. Free riding is not
//! recorded. The truth and the client recorders share this.

use crate::frame::Phase;

/// Seconds of the end screen a recording keeps: the last death is seen, and
/// the file leaves while players are still there.
pub const END_TAIL_SECS: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchSignal {
    /// Nothing to record on this tick.
    Idle,
    /// Record this tick; `new` starts a recording.
    Record { new: bool },
    /// The open recording ends; this tick is not part of it.
    End,
}

#[derive(Debug, Default)]
pub struct MatchBounds {
    open: bool,
    /// Ticks of `MatchOver` seen.
    over: u32,
    /// The open or last recording saw a round being played.
    played: bool,
    /// The open or last recording reached `MatchOver`.
    complete: bool,
    /// `MatchOver` already closed its recording.
    closed: bool,
}

impl MatchBounds {
    pub fn tick(&mut self, phase: Phase, hz: f64) -> MatchSignal {
        if phase != Phase::MatchOver {
            self.closed = false;
        }
        match phase {
            Phase::Free => self.close(),
            Phase::MatchOver if self.open => {
                self.complete = true;
                self.over += 1;
                if f64::from(self.over) > END_TAIL_SECS * hz {
                    self.closed = true;
                    self.close()
                } else {
                    MatchSignal::Record { new: false }
                }
            }
            // Closed already, or joined on the end screen.
            Phase::MatchOver => MatchSignal::Idle,
            // The end screen was shorter than the tail: end now, the next
            // match starts on the next tick.
            _ if self.open && self.over > 0 => self.close(),
            _ => {
                let new = !self.open;
                if new {
                    self.open = true;
                    self.played = false;
                    self.complete = false;
                }
                self.played |= phase == Phase::Playing;
                MatchSignal::Record { new }
            }
        }
    }

    /// Stop the open recording, if any.
    pub fn close(&mut self) -> MatchSignal {
        if std::mem::take(&mut self.open) {
            self.over = 0;
            MatchSignal::End
        } else {
            MatchSignal::Idle
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the last recording is worth keeping: a round was played.
    pub fn played(&self) -> bool {
        self.played
    }

    pub fn complete(&self) -> bool {
        self.complete
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: f64 = 60.0;

    fn run(bounds: &mut MatchBounds, phase: Phase, ticks: u32) -> Vec<MatchSignal> {
        (0..ticks).map(|_| bounds.tick(phase, HZ)).collect()
    }

    #[test]
    fn a_match_ends_after_the_tail_of_its_end_screen_and_the_next_one_starts() {
        let mut bounds = MatchBounds::default();
        assert_eq!(bounds.tick(Phase::Free, HZ), MatchSignal::Idle);
        assert_eq!(
            bounds.tick(Phase::Break, HZ),
            MatchSignal::Record { new: true }
        );
        run(&mut bounds, Phase::Playing, 10);
        let tail = (END_TAIL_SECS * HZ) as u32;
        let over = run(&mut bounds, Phase::MatchOver, tail + 3);
        assert_eq!(over[tail as usize], MatchSignal::End);
        assert_eq!(over[tail as usize + 1], MatchSignal::Idle);
        assert!(bounds.played() && bounds.complete());
        assert_eq!(
            bounds.tick(Phase::Break, HZ),
            MatchSignal::Record { new: true }
        );
        assert!(!bounds.played() && !bounds.complete());
    }

    #[test]
    fn a_short_end_screen_or_an_abandoned_room_ends_the_recording() {
        let mut bounds = MatchBounds::default();
        run(&mut bounds, Phase::Playing, 2);
        run(&mut bounds, Phase::MatchOver, 2);
        assert_eq!(bounds.tick(Phase::Break, HZ), MatchSignal::End);
        assert_eq!(
            bounds.tick(Phase::Break, HZ),
            MatchSignal::Record { new: true }
        );
        assert_eq!(bounds.tick(Phase::Free, HZ), MatchSignal::End);
        assert!(!bounds.played(), "no round was played");
    }
}
