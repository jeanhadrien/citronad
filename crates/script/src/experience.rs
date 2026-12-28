//! A script as the director of an experience.

use game::api::{BannerKind, EngineApi, HudBanner, ModeHud};
use game::experience::ExperienceDirector;
use tracing::warn;

use crate::ScriptRuntime;

/// A scripted experience. A script that fails pauses it and shows the error.
pub struct ScriptExperience {
    name: String,
    runtime: ScriptRuntime,
    reported: bool,
}

impl ScriptExperience {
    /// `name` is what error traces call the script.
    pub fn from_source(name: &str, source: &str) -> Result<Self, String> {
        Ok(Self {
            name: name.to_owned(),
            runtime: ScriptRuntime::new(name, source)?,
            reported: false,
        })
    }

    pub fn last_error(&self) -> Option<&str> {
        self.runtime.error()
    }
}

impl ExperienceDirector for ScriptExperience {
    fn on_tick(&mut self, api: &mut EngineApi) {
        if self.reported {
            return;
        }
        let Err(error) = self.runtime.tick(api) else {
            return;
        };
        self.reported = true;
        warn!(script = %self.name, "Script failed: {error}");
        // Half a tick is not a state the script meant, and a full queue would
        // drop the report.
        api.discard_commands();
        api.set_paused(true);
        api.set_hud(error_hud(error));
    }
}

/// What a failed script shows.
pub(crate) fn error_hud(error: String) -> ModeHud {
    ModeHud {
        banner: Some(HudBanner {
            text: "Script error".to_owned(),
            kind: BannerKind::Error,
        }),
        error: Some(error),
        ..ModeHud::default()
    }
}
