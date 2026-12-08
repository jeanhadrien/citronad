//! The color a rider is drawn in: its own, shifted into its team's band
//! (`docs/specs/gameplay/match.md` TEAM-9). Every display of a rider reads it.

use bevy::color::{Hsla, Srgba};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use shared::{Profile, Standing, TeamId, TeamInfo, Teams};

/// A rider with less color than this is given it, so a grey one shows its team.
pub const MIN_SATURATION: f32 = 0.7;
/// Lightness limits of a tinted rider: white and black have no hue to read.
pub const MIN_LIGHTNESS: f32 = 0.4;
pub const MAX_LIGHTNESS: f32 = 0.7;
/// Saturation and lightness of a team's own color (its zones, its scoreboard).
pub const TEAM_SATURATION: f32 = 0.9;
pub const TEAM_LIGHTNESS: f32 = 0.55;

/// The tint's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct TeamTintParams {
    #[reflect(@0.0..=1.0)]
    pub min_saturation: f32,
    #[reflect(@0.0..=1.0)]
    pub min_lightness: f32,
    #[reflect(@0.0..=1.0)]
    pub max_lightness: f32,
    #[reflect(@0.0..=1.0)]
    pub team_saturation: f32,
    #[reflect(@0.0..=1.0)]
    pub team_lightness: f32,
}

impl Default for TeamTintParams {
    fn default() -> Self {
        TeamTintParams {
            min_saturation: MIN_SATURATION,
            min_lightness: MIN_LIGHTNESS,
            max_lightness: MAX_LIGHTNESS,
            team_saturation: TEAM_SATURATION,
            team_lightness: TEAM_LIGHTNESS,
        }
    }
}

fn hsla(color: u32) -> Hsla {
    let [_, r, g, b] = color.to_be_bytes();
    Hsla::from(Srgba::rgb_u8(r, g, b))
}

fn pack(color: Hsla) -> u32 {
    let [r, g, b, _] = Srgba::from(color).to_u8_array();
    u32::from_be_bytes([0, r, g, b])
}

/// `color` (packed RGB) in `team`'s band: its hue, read around the whole wheel,
/// lands at the same place across the band.
pub fn tint(color: u32, team: &TeamInfo, params: &TeamTintParams) -> u32 {
    let own = hsla(color);
    let hue = team.hue + (own.hue.rem_euclid(360.0) / 360.0 - 0.5) * team.spread;
    let low = params.min_lightness;
    pack(Hsla::new(
        hue.rem_euclid(360.0),
        own.saturation.max(params.min_saturation),
        // `max` first: crossed limits must not panic `clamp`.
        own.lightness.clamp(low, params.max_lightness.max(low)),
        1.0,
    ))
}

/// The team's own color (packed RGB): the middle of its band.
pub fn team_color(team: &TeamInfo, params: &TeamTintParams) -> u32 {
    pack(Hsla::new(
        team.hue.rem_euclid(360.0),
        params.team_saturation,
        params.team_lightness,
        1.0,
    ))
}

/// The room's teams and the tint, for whatever draws a rider.
#[derive(SystemParam)]
pub struct RiderColors<'w, 's> {
    teams: Query<'w, 's, &'static Teams>,
    params: Option<Res<'w, TeamTintParams>>,
}

impl RiderColors<'_, '_> {
    fn params(&self) -> TeamTintParams {
        self.params.as_deref().cloned().unwrap_or_default()
    }

    /// The room's teams, empty without.
    pub fn teams(&self) -> &[TeamInfo] {
        self.teams.iter().next().map_or(&[], |teams| &teams.0)
    }

    fn info(&self, id: TeamId) -> Option<&TeamInfo> {
        self.teams().iter().find(|team| team.id == id)
    }

    /// The color (packed RGB) to draw a rider in.
    pub fn of(&self, profile: &Profile, standing: Option<&Standing>) -> u32 {
        match standing.and_then(|s| s.team).and_then(|id| self.info(id)) {
            Some(team) => tint(profile.color.0, team, &self.params()),
            None => profile.color.0,
        }
    }

    /// A team's own color (packed RGB), `None` for a team the room does not have.
    pub fn team(&self, id: TeamId) -> Option<u32> {
        self.info(id).map(|team| team_color(team, &self.params()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teammates_stay_apart_inside_their_band_whatever_color_they_chose() {
        let params = TeamTintParams::default();
        let team = TeamInfo {
            hue: 215.0,
            spread: 40.0,
            ..TeamInfo::default()
        };
        let tinted = [0xFF2D2D, 0x3CFF3C, 0x2D8CFF, 0xFFFFFF, 0x000000]
            .map(|color| tint(color, &team, &params));
        for color in tinted {
            // Rounding to 8 bits costs under a degree.
            assert!(
                (hsla(color).hue - team.hue).abs() <= team.spread / 2.0 + 1.0,
                "{color:06X}"
            );
        }
        assert_ne!(tinted[0], tinted[1]);
        assert_ne!(tinted[1], tinted[2]);
    }
}
