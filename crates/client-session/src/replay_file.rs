//! Desktop replays opened in place, outside the replay library.

use std::path::{Path, PathBuf};

use bevy::prelude::World;
use citronad_replay::{Error, Kind, Replay};
use client_core::replays::{ReplayStore, client_track_of};

use crate::viewer;

pub struct ReplayFile {
    replay: Replay,
    client: Option<PathBuf>,
    scenario: Option<[Result<Replay, Error>; 2]>,
}

impl ReplayFile {
    /// Read and validate the selected file and any scenario tracks off the UI thread.
    pub fn read(path: &Path) -> Result<Self, Error> {
        let replay = ReplayStore::open(path)?;
        let truth = replay.summary().kind == Kind::Truth;
        let scenario =
            (truth && path.file_name().is_some_and(|name| name == "server.ctrp")).then(|| {
                ["A.ctrp", "B.ctrp"].map(|name| ReplayStore::open(&path.with_file_name(name)))
            });
        let client = if truth && scenario.is_none() {
            client_track_of(path)
        } else {
            None
        };
        Ok(Self {
            replay,
            client,
            scenario,
        })
    }

    /// Return non-fatal warnings for individual viewpoints.
    pub fn open(self, world: &mut World) -> Result<Vec<String>, String> {
        let Some([a, b]) = self.scenario else {
            viewer::open(world, self.replay, self.client)?;
            return Ok(Vec::new());
        };
        let mut warnings = Vec::new();
        let clients = [("A", a), ("B", b)].map(|(name, file)| match file {
            Ok(track) => Some(track),
            Err(error) => {
                warnings.push(format!("POV {name} unavailable: {error}."));
                None
            }
        });
        warnings.extend(viewer::open_scenario(world, self.replay, clients)?);
        Ok(warnings)
    }
}
