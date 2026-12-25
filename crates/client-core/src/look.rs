//! The player's chosen rider look: its color.

use bevy::color::{ColorToPacked, Hsva, Srgba};
use bevy::prelude::Resource;
use shared::PlayerColor;

/// What this player's rider looks like. Local source of truth: the client's
/// network layer forwards it to the server, which replicates it to everyone.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// Packed RGB.
    pub color: u32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            color: PlayerColor::DEFAULT.0,
        }
    }
}

/// A random vivid look: random hue at full saturation and value.
pub fn random_look() -> Look {
    look_from(rand::random::<f32>())
}

/// Deterministic core of [`random_look`]: `hue` in `[0, 1)`.
fn look_from(hue: f32) -> Look {
    let rgb = Srgba::from(Hsva::new(hue * 360.0, 1.0, 1.0, 1.0));
    let [r, g, b, _] = rgb.to_u8_array();
    Look {
        color: u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_looks_are_vivid() {
        assert_eq!(look_from(0.0).color, 0xFF0000);
        let green = look_from(1.0 / 3.0).color;
        assert_eq!(green >> 16 & 0xFF, 0);
        assert_eq!(green >> 8 & 0xFF, 0xFF);
        for _ in 0..50 {
            let color = random_look().color;
            let [r, g, b] = [16, 8, 0].map(|shift| color >> shift & 0xFF);
            assert_eq!(r.max(g).max(b), 0xFF, "full value");
            assert_eq!(r.min(g).min(b), 0, "full saturation");
        }
    }
}
