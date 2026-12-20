//! The HOST tab's `Load`: a native or browser file picker (`rfd`), awaited on
//! the IO task pool so it never blocks a frame. The picked file's text becomes
//! the editor's unsaved buffer (after a discard confirmation if needed).

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::tasks::IoTaskPool;

use super::actions::request_replace;
use super::host_configs::{HostConfigStore, PendingReplace};
use super::state::MenuUiState;
use crate::notice::Notices;

/// Largest file `Load` accepts: room configs are a few kilobytes.
const MAX_IMPORT_BYTES: usize = 256 * 1024;

/// A picked file's name and text; `None` when the picker was cancelled.
type Picked = Result<Option<(String, String)>, String>;

/// The `Load` picker's progress.
#[derive(Resource, Default)]
pub(super) struct HostImport {
    requested: bool,
    pending: Option<Mutex<Receiver<Picked>>>,
}

impl HostImport {
    /// Ask for the picker (ignored while one is open).
    pub fn request(&mut self) {
        if self.pending.is_none() {
            self.requested = true;
        }
    }

    pub fn busy(&self) -> bool {
        self.requested || self.pending.is_some()
    }
}

/// Open the picker `Load` asked for. On the main thread: macOS dialogs need it.
pub(super) fn open_import_dialog(_main: NonSendMarker, mut import: ResMut<HostImport>) {
    if !import.requested {
        return;
    }
    import.requested = false;
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Load a room config")
        .add_filter("Room config (TOML)", &["toml"])
        .pick_file();
    let (tx, rx) = channel();
    IoTaskPool::get()
        .spawn(async move {
            let result = match picked.await {
                None => Ok(None),
                Some(file) => {
                    let name = file.file_name();
                    let bytes = file.read().await;
                    if bytes.len() > MAX_IMPORT_BYTES {
                        Err(format!("{name} is too large for a room config."))
                    } else {
                        String::from_utf8(bytes)
                            .map(|text| Some((name.clone(), text)))
                            .map_err(|_| format!("{name} is not a text file."))
                    }
                }
            };
            // The receiver is gone only if the app is closing.
            let _ = tx.send(result);
        })
        .detach();
    import.pending = Some(Mutex::new(rx));
}

/// Take the picked file into the editor once the picker closes.
pub(super) fn poll_import_dialog(
    mut import: ResMut<HostImport>,
    mut store: ResMut<HostConfigStore>,
    mut notices: Option<ResMut<Notices>>,
    mut ui: ResMut<MenuUiState>,
) {
    let Some(rx) = import.pending.as_mut().and_then(|rx| rx.get_mut().ok()) else {
        return;
    };
    let picked = match rx.try_recv() {
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Ok(None),
        Ok(picked) => picked,
    };
    import.pending = None;
    match picked {
        Ok(None) => return,
        Ok(Some((name, text))) => request_replace(
            &mut store,
            notices.as_deref_mut(),
            PendingReplace::Import { name, text },
        ),
        Err(err) => match notices.as_deref_mut() {
            Some(notices) => notices.toast_error(err),
            None => store.feedback = Some(err),
        },
    }
    ui.dirty = true;
}
