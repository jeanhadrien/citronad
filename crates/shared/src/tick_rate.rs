//! The fixed-timestep rate of a session.
//!
//! The compiled default is [`TICK_HZ`] (120). A session may run at another
//! rate (`[session] tick_hz` of a server config, the workbench's Session tab,
//! `CITRONAD_TICK_HZ`): every duration written in seconds is turned into ticks at
//! that rate where it is read, and every tick count stays a count. A rate is a
//! property of a session, never changed within one: histories, stamps,
//! cooldowns and the match clock are all counted in ticks of one length.
//! Both peers must run the same rate; the hello carries it
//! ([`crate::protocol::session_protocol_id`]).

use core::time::Duration;

use bevy_ecs::prelude::Resource;

use crate::constants::TICK_HZ;

/// Ticks per second of this session. A resource on the server and on the
/// client (`Default` is [`TICK_HZ`]; an app without one runs at the default).
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct TickRate(f64);

/// The env var that sets the rate of a process: the server's (over its
/// config's `[session] tick_hz`) and the client's (which must match the server
/// it joins). Unset or empty: the config, else the compiled rate.
pub const TICK_HZ_ENV: &str = "CITRONAD_TICK_HZ";

impl TickRate {
    /// The compiled rate, 120 Hz.
    pub const DEFAULT: Self = Self(TICK_HZ);

    /// The rate [`TICK_HZ_ENV`] asks for: `Ok(None)` when it is unset or
    /// blank, an error naming the variable when it is not a number. A number
    /// that is no rate (0, negative) is for [`TickRate::or_keep`] to refuse.
    pub fn from_env() -> Result<Option<f64>, String> {
        match std::env::var(TICK_HZ_ENV) {
            Ok(text) if !text.trim().is_empty() => text
                .trim()
                .parse::<f64>()
                .map(Some)
                .map_err(|_| format!("{TICK_HZ_ENV}={text:?} is not a number")),
            _ => Ok(None),
        }
    }

    /// The rate `hz`; `None` for what cannot be made into a timestep (not
    /// finite, or zero or negative). The one value the workbench cannot
    /// apply as given.
    pub fn new(hz: f64) -> Option<Self> {
        (hz.is_finite() && hz > 0.0).then_some(Self(hz))
    }

    /// `hz` if it is a rate, else this rate kept; `false` when it was refused
    /// (the caller says so with a `warn!`).
    #[must_use]
    pub fn or_keep(self, hz: f64) -> (Self, bool) {
        match Self::new(hz) {
            Some(rate) => (rate, true),
            None => (self, false),
        }
    }

    pub fn hz(self) -> f64 {
        self.0
    }

    /// One tick in seconds, as the physics reads it. At 120 Hz this is
    /// [`crate::constants::TICK_SECS`] bit for bit (pinned by a test).
    pub fn tick_secs(self) -> f32 {
        (1.0 / self.0) as f32
    }

    /// One tick as a duration, for Lightyear and Bevy's fixed timestep.
    pub fn duration(self) -> Duration {
        Duration::from_secs_f64(1.0 / self.0)
    }

    /// `secs` in ticks, rounded to the nearest (a negative or NaN value is 0,
    /// a huge one saturates).
    pub fn ticks(self, secs: f64) -> u32 {
        (secs * self.0).round().max(0.0) as u32
    }

    /// `secs` in ticks, rounded up, with slack for `0.1 * 120.0` landing a
    /// hair above 12: the shortest count of ticks that lasts `secs`.
    pub fn ticks_up(self, secs: f64) -> u64 {
        let exact = secs * self.0;
        let whole = if exact > 0.0 { exact as u64 } else { 0 };
        if (whole as f64) < exact - 1e-9 {
            whole + 1
        } else {
            whole
        }
    }

    /// `ticks` in seconds.
    pub fn secs(self, ticks: u32) -> f64 {
        f64::from(ticks) / self.0
    }

    /// Whole seconds in `ticks`, rounded up (a countdown).
    pub fn whole_secs_up(self, ticks: u32) -> u32 {
        (f64::from(ticks) / self.0).ceil() as u32
    }
}

impl Default for TickRate {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::TICK_SECS;

    /// The rate's tick length at the default is the literal the goldens were
    /// recorded with, so no special case is needed.
    #[test]
    fn the_default_tick_is_the_compiled_literal_bit_for_bit() {
        assert_eq!(TickRate::DEFAULT.tick_secs().to_bits(), TICK_SECS.to_bits());
    }

    #[test]
    fn a_rate_that_cannot_be_a_timestep_is_refused_and_the_old_one_kept() {
        let sixty = TickRate::new(60.0).unwrap();
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(TickRate::new(bad), None, "{bad}");
            assert_eq!(sixty.or_keep(bad), (sixty, false), "{bad}");
        }
        assert_eq!(sixty.or_keep(240.0), (TickRate::new(240.0).unwrap(), true));
    }

    #[test]
    fn seconds_become_ticks_at_the_rate() {
        for (hz, ticks) in [(60.0, 6), (120.0, 12), (240.0, 24)] {
            let rate = TickRate::new(hz).unwrap();
            assert_eq!(rate.ticks(0.1), ticks, "{hz}");
            assert_eq!(rate.ticks_up(0.1), u64::from(ticks), "{hz}");
            assert_eq!(rate.secs(ticks), f64::from(ticks) / hz);
        }
        let rate = TickRate::new(60.0).unwrap();
        assert_eq!(rate.ticks(-1.0), 0);
        assert_eq!(rate.ticks(f64::NAN), 0);
        assert_eq!(rate.ticks_up(0.04), 3, "a turn never comes sooner");
        assert_eq!(rate.whole_secs_up(90), 2);
        assert_eq!(rate.duration(), Duration::from_secs_f64(1.0 / 60.0));
    }
}
