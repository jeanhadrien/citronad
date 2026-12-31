//! HOST loads a room into the editor; HISTORY opens a replay in place.

#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::tasks::IoTaskPool;
#[cfg(not(target_family = "wasm"))]
use client_session::replay_file::ReplayFile;

use super::actions::request_replace;
use super::host_configs::PendingReplace;
use super::state::{Ctx, MenuUiState};
#[cfg(not(target_family = "wasm"))]
use super::{MenuScreen, MenuState};

/// Largest file `Load` accepts: room configs are a few kilobytes.
const MAX_IMPORT_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy)]
pub(super) enum Pick {
    Room,
    #[cfg(not(target_family = "wasm"))]
    Replay,
}

enum Picked {
    Room(Result<(String, String), String>),
    #[cfg(not(target_family = "wasm"))]
    Replay(PathBuf, Box<Result<ReplayFile, citronad_replay::Error>>),
}

#[derive(Resource, Default)]
pub(super) struct FilePicker {
    requested: Option<Pick>,
    pending: Option<Mutex<Receiver<Picked>>>,
    #[cfg(not(target_family = "wasm"))]
    replay_dir: Option<PathBuf>,
}

impl FilePicker {
    pub fn request(&mut self, kind: Pick) {
        if !self.busy() {
            self.requested = Some(kind);
        }
    }

    pub fn busy(&self) -> bool {
        self.requested.is_some() || self.pending.is_some()
    }
}

/// macOS dialogs must open on the main thread.
pub(super) fn open(_main: NonSendMarker, mut picker: ResMut<FilePicker>) {
    let Some(kind) = picker.requested.take() else {
        return;
    };
    let dialog = rfd::AsyncFileDialog::new();
    let picked = match kind {
        Pick::Room => dialog
            .set_title("Load a room config")
            .add_filter("Room config (TOML)", &["toml"]),
        #[cfg(not(target_family = "wasm"))]
        Pick::Replay => {
            let mut dialog = dialog
                .set_title("Open a replay")
                .add_filter("Citronad replay", &["ctrp"]);
            if let Some(dir) = &picker.replay_dir {
                dialog = dialog.set_directory(dir);
            }
            dialog
        }
    }
    .pick_file();
    let (tx, rx) = channel();
    IoTaskPool::get()
        .spawn(async move {
            let Some(file) = picked.await else {
                return;
            };
            let result = match kind {
                Pick::Room => {
                    let name = file.file_name();
                    let bytes = file.read().await;
                    Picked::Room(if bytes.len() > MAX_IMPORT_BYTES {
                        Err(format!("{name} is too large for a room config."))
                    } else {
                        String::from_utf8(bytes)
                            .map(|text| (name.clone(), text))
                            .map_err(|_| format!("{name} is not a text file."))
                    })
                }
                #[cfg(not(target_family = "wasm"))]
                Pick::Replay => {
                    let path = file.path();
                    Picked::Replay(path.to_owned(), Box::new(ReplayFile::read(path)))
                }
            };
            let _ = tx.send(result);
        })
        .detach();
    picker.pending = Some(Mutex::new(rx));
}

pub(super) fn poll(
    mut picker: ResMut<FilePicker>,
    mut ctx: Ctx,
    mut ui: ResMut<MenuUiState>,
    #[cfg(not(target_family = "wasm"))] mut menu: ResMut<MenuState>,
    #[cfg(not(target_family = "wasm"))] mut commands: Commands,
) {
    let Some(rx) = picker.pending.as_mut().and_then(|rx| rx.get_mut().ok()) else {
        return;
    };
    let picked = match rx.try_recv() {
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => None,
        Ok(picked) => Some(picked),
    };
    picker.pending = None;
    match picked {
        None => return,
        Some(Picked::Room(Ok((name, text)))) => request_replace(
            &mut ctx.host_store,
            ctx.notices.as_deref_mut(),
            PendingReplace::Import { name, text },
        ),
        Some(Picked::Room(Err(err))) => match ctx.notices.as_deref_mut() {
            Some(notices) => notices.toast_error(err),
            None => ctx.host_store.feedback = Some(err),
        },
        #[cfg(not(target_family = "wasm"))]
        Some(Picked::Replay(path, result)) => {
            picker.replay_dir = path.parent().map(PathBuf::from);
            if menu.screen != MenuScreen::History || !ctx.activity().idle() {
                return;
            }
            menu.block_this_frame = true;
            ui.replay_error = None;
            commands.queue(move |world: &mut World| {
                match result
                    .map_err(|e| e.to_string())
                    .and_then(|file| file.open(world))
                {
                    Ok(warnings) => {
                        if let Some(mut notices) =
                            world.get_resource_mut::<crate::notice::Notices>()
                        {
                            for warning in warnings {
                                notices.toast_warn(warning);
                            }
                        }
                    }
                    Err(error) => {
                        world.resource_mut::<MenuUiState>().replay_error =
                            Some(format!("Cannot open: {error}."));
                    }
                }
            });
        }
    }
    ui.dirty = true;
}
