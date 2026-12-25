//! On-demand download of server truth replays from `server-manager`.
//!
//! Authenticated with the player's anonymous manager account (created lazily on
//! first download if the player has never joined a ranked room), then fetches
//! the `.ctrp` bytes from the signed download URL and hands them to
//! [`ReplayStore::save_received_with`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use citronad_replay::MAX_FILE_BYTES;
use client_core::replays::ReplayStore;
use serde::Deserialize;

use crate::account::{
    Accounts, SavedAccount, Slot, create_account, parse_json, send, take, with_credential,
};
use crate::browser::ManagerConfig;

/// Longest the file itself may take: as long as its signed URL lasts.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStatus {
    Pending,
    Done,
    /// Server returned 404 (expired, or the server did not record/upload).
    Unavailable,
    /// Transient failure (still uploading, network error, etc.); retryable.
    Failed(String),
}

enum MetaOutcome {
    Ready(MetaResponse),
    Unavailable,
}

enum Step {
    Account(Slot<SavedAccount>),
    Meta(Slot<MetaOutcome>),
    Bytes(Slot<Vec<u8>>),
    Saving(Slot<()>),
}

struct InFlight {
    match_id: u64,
    step: Step,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaResponse {
    download_url: String,
    bytes: u64,
}

/// Tracks on-demand truth-replay downloads triggered from the Replays menu.
#[derive(Resource, Default)]
pub struct ReplayDownloads {
    in_flight: Vec<InFlight>,
    statuses: HashMap<u64, DownloadStatus>,
    /// Incremented whenever a download starts, finishes, or fails so the UI
    /// knows to refresh.
    generation: u64,
    /// Set to true when a truth file was freshly saved to disk; cleared by the
    /// UI after reloading the replay list.
    needs_list_refresh: bool,
}

impl ReplayDownloads {
    pub fn status(&self, match_id: u64) -> Option<&DownloadStatus> {
        self.statuses.get(&match_id)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn take_list_refresh(&mut self) -> bool {
        std::mem::take(&mut self.needs_list_refresh)
    }

    /// Start downloading the server truth replay for `match_id` if not already
    /// in flight.
    pub fn request(
        &mut self,
        match_id: u64,
        player_name: &str,
        config: &ManagerConfig,
        accounts: &Accounts,
    ) {
        if self.in_flight.iter().any(|f| f.match_id == match_id) {
            return;
        }
        let step = match accounts.0.get(&config.base_url) {
            Some(account) => Step::Meta(fetch_meta(config, account, match_id)),
            None => Step::Account(create_account(config, player_name)),
        };
        self.in_flight.push(InFlight { match_id, step });
        self.statuses.insert(match_id, DownloadStatus::Pending);
        self.generation = self.generation.wrapping_add(1);
    }
}

fn fetch_meta(config: &ManagerConfig, account: &SavedAccount, match_id: u64) -> Slot<MetaOutcome> {
    let url = format!("{}/api/replays/{match_id:016x}", config.base_url);
    let request = with_credential(ehttp::Request::get(url), Some(&account.credential));
    let slot: Slot<MetaOutcome> = Arc::default();
    let out = Arc::clone(&slot);
    ehttp::fetch(request, move |result| {
        let outcome = match result {
            Ok(response) if response.ok => {
                parse_json::<MetaResponse>(&response.bytes).and_then(|meta| {
                    if meta.bytes > MAX_FILE_BYTES as u64 {
                        Err("The server replay is too large.".into())
                    } else {
                        Ok(MetaOutcome::Ready(meta))
                    }
                })
            }
            Ok(response) if response.status == 404 => Ok(MetaOutcome::Unavailable),
            Ok(response) if response.status == 409 => {
                Err("Server replay is still uploading — try again in a moment.".into())
            }
            Ok(response) => {
                #[derive(Deserialize)]
                struct ApiError {
                    error: String,
                }
                let msg = serde_json::from_slice::<ApiError>(&response.bytes)
                    .ok()
                    .map(|e| e.error)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("HTTP {}", response.status));
                Err(msg)
            }
            Err(err) => Err(format!("Could not reach the lobby manager: {err}")),
        };
        if let Ok(mut guard) = out.lock() {
            *guard = Some(outcome);
        }
    });
    slot
}

fn fetch_bytes(url: String) -> Slot<Vec<u8>> {
    let request = ehttp::Request::get(url).with_timeout(Some(DOWNLOAD_TIMEOUT));
    send(request, |bytes| Ok(bytes.to_vec()))
}

/// Advance in-flight replay downloads each frame.
pub fn poll_replay_downloads(
    mut downloads: ResMut<ReplayDownloads>,
    mut accounts: ResMut<Accounts>,
    config: Res<ManagerConfig>,
    store: Option<Res<ReplayStore>>,
) {
    let mut i = 0;
    while i < downloads.in_flight.len() {
        let match_id = downloads.in_flight[i].match_id;
        enum Action {
            Wait,
            Next(Step),
            Done,
            Unavailable,
            Fail(String),
        }
        let action = match &downloads.in_flight[i].step {
            Step::Account(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(account)) => {
                    // Another request may have signed up meanwhile: keep that account.
                    let account = accounts.0.entry(config.base_url.clone()).or_insert(account);
                    let next = fetch_meta(&config, account, match_id);
                    Action::Next(Step::Meta(next))
                }
                Some(Err(err)) => Action::Fail(err),
            },
            Step::Meta(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(MetaOutcome::Ready(meta))) => {
                    Action::Next(Step::Bytes(fetch_bytes(meta.download_url)))
                }
                Some(Ok(MetaOutcome::Unavailable)) => Action::Unavailable,
                Some(Err(err)) => Action::Fail(err),
            },
            Step::Bytes(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(bytes)) => match store.as_deref() {
                    Some(store) => {
                        let done_slot: Slot<()> = Arc::default();
                        let out = Arc::clone(&done_slot);
                        store.save_received_with(bytes, match_id, move |res| {
                            if let Ok(mut guard) = out.lock() {
                                *guard = Some(res);
                            }
                        });
                        Action::Next(Step::Saving(done_slot))
                    }
                    None => {
                        Action::Fail("Replay storage is not available on this platform.".into())
                    }
                },
                Some(Err(err)) => Action::Fail(err),
            },
            Step::Saving(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(())) => Action::Done,
                Some(Err(err)) => Action::Fail(err),
            },
        };
        match action {
            Action::Wait => i += 1,
            Action::Next(next) => {
                downloads.in_flight[i].step = next;
                i += 1;
            }
            Action::Done => {
                downloads.in_flight.remove(i);
                downloads.statuses.insert(match_id, DownloadStatus::Done);
                downloads.needs_list_refresh = true;
                downloads.generation = downloads.generation.wrapping_add(1);
            }
            Action::Unavailable => {
                downloads.in_flight.remove(i);
                downloads
                    .statuses
                    .insert(match_id, DownloadStatus::Unavailable);
                downloads.generation = downloads.generation.wrapping_add(1);
            }
            Action::Fail(err) => {
                downloads.in_flight.remove(i);
                downloads
                    .statuses
                    .insert(match_id, DownloadStatus::Failed(err));
                downloads.generation = downloads.generation.wrapping_add(1);
            }
        }
    }
}
