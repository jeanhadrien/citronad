//! Seeded draws: with a seed, every draw a runner makes alone (bot brains, bot
//! and human spawn spots, round-start spots) is one function of the seed, what
//! is drawn, the round or life, and the rider's index, so a match with the same
//! seed replays. Without a seed the runner's entropy source decides.
//!
//! The rider index is the bot's seat or the human's join order, never entity
//! bits: those follow spawn order, which differs from run to run. This is the
//! one derivation for every runner that plays a match (the server, the
//! client's practice, the lab's matches); only a scene's tick-0 placement
//! (`scene::{rider_seed, brain_seed}`) is another.
//!
//! The discriminants of [`Draw`] and the order of the hash inputs are part of
//! the replay contract: never change them.

use bevy_ecs::prelude::*;

/// Where a game's draws come from. The runner inserts it: the server a seed
/// from its config (else entropy), a test or an experience a seed.
#[derive(Resource, Clone, Copy, Debug)]
pub enum Draws {
    /// Every draw is [`draw`] over this seed.
    Seeded(u64),
    /// Every draw is a call of this function (the runner's `rand::random`).
    Entropy(fn() -> u64),
}

impl Draws {
    /// The seed, when the game is seeded.
    pub fn seed(&self) -> Option<u64> {
        match self {
            Self::Seeded(seed) => Some(*seed),
            Self::Entropy(_) => None,
        }
    }

    /// Whether draws replay.
    pub fn is_seeded(&self) -> bool {
        self.seed().is_some()
    }

    /// The draw `what` for `rider` in its `count`-th round or life: seeded, or
    /// the entropy source's.
    pub fn pick(&self, what: Draw, count: u64, rider: RiderIndex) -> u64 {
        match self {
            Self::Seeded(seed) => draw(*seed, what, count, rider),
            Self::Entropy(source) => source(),
        }
    }
}

/// What a draw is for. The discriminant enters the hash: never reorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draw {
    /// A seated bot's first brain (`setup_bots`, a seat added by a roster swap).
    SeatBrain = 1,
    /// A bot's brain when it rides again in a round (`reborn`).
    RespawnBrain = 2,
    /// A bot's brain at a round start (`reborn`).
    RoundBrain = 3,
    /// A bot's spot when it rides again in a round.
    RespawnSpot = 4,
    /// Any rider's spot at a round start.
    RoundSpot = 5,
    /// A human's spot on a respawn (or a first placement outside a round start).
    HumanSpot = 6,
    /// The deal of the teams at a new match.
    Teams = 7,
    /// A draw asked by an experience's director.
    Experience = 8,
}

/// Who a draw is for: a bot by its seat, a human by its join order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiderIndex {
    Seat(usize),
    Admitted(u64),
}

/// A human's place in the order of joins (0 for the first), the index its
/// seeded draws use. The runner sets it on every human.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinOrder(pub u64);

/// The draw `what` for `rider` in its `count`-th round or life, from `seed`:
/// a SplitMix64 finalizer over each input in turn.
pub fn draw(seed: u64, what: Draw, count: u64, rider: RiderIndex) -> u64 {
    let (kind, index) = match rider {
        RiderIndex::Seat(seat) => (1, seat as u64),
        RiderIndex::Admitted(order) => (2, order),
    };
    [what as u64, count, kind, index]
        .into_iter()
        .fold(mix(seed), |hash, part| mix(hash ^ mix(part)))
}

/// SplitMix64's finalizer: a bijection that spreads every input bit.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draw_depends_on_every_input_and_nothing_else() {
        let base = draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(2));
        assert_eq!(base, draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(2)));
        for other in [
            draw(8, Draw::RoundSpot, 3, RiderIndex::Seat(2)),
            draw(7, Draw::RoundBrain, 3, RiderIndex::Seat(2)),
            draw(7, Draw::RoundSpot, 4, RiderIndex::Seat(2)),
            draw(7, Draw::RoundSpot, 3, RiderIndex::Seat(3)),
            draw(7, Draw::RoundSpot, 3, RiderIndex::Admitted(2)),
        ] {
            assert_ne!(base, other);
        }
        assert_eq!(
            Draws::Seeded(7).pick(Draw::RoundSpot, 3, RiderIndex::Seat(2)),
            base
        );
    }

    #[test]
    fn entropy_draws_come_from_the_runners_source() {
        let draws = Draws::Entropy(|| 99);
        assert!(!draws.is_seeded());
        assert_eq!(draws.pick(Draw::HumanSpot, 1, RiderIndex::Admitted(0)), 99);
    }
}
