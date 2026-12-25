//! On-demand download of server truth replays from `server-manager`.
//!
//! Authenticated with the player's anonymous manager account (created lazily on
//! first download if the player has never joined a ranked room), then fetches
//! the `.ctrp` bytes from the signed download URL and hands them to
//! [`ReplayStore::save_received_with`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use client_core::replays::ReplayStore;
use serde::Deserialize;

use crate::account::{Accounts, SavedAccount};
use crate::browser::ManagerConfig;

type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStatus {
    Pending,
    Done,
    Failed(String),
}

enum Step {
    Account(Slot<SavedAccount>),
    Meta(Slot<MetaResponse>),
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

fn send<T: Send + 'static>(
    request: ehttp::Request,
    parse: impl FnOnce(&[u8]) -> Result<T, String> + Send + 'static,
) -> Slot<T> {
    let slot: Slot<T> = Arc::default();
    let out = Arc::clone(&slot);
    ehttp::fetch(request, move |result| {
        let outcome = match result {
            Ok(response) if response.ok => parse(&response.bytes),
            Ok(response) => Err(error_text(response.status, &response.bytes)),
            Err(err) => Err(format!("Could not reach the lobby manager: {err}")),
        };
        if let Ok(mut guard) = out.lock() {
            *guard = Some(outcome);
        }
    });
    slot
}

fn take<T>(slot: &Slot<T>) -> Option<Result<T, String>> {
    slot.lock().ok()?.take()
}

fn error_text(status: u16, body: &[u8]) -> String {
    if status == 404 {
        return "Server replay not available (expired or not uploaded).".into();
    }
    #[derive(Deserialize)]
    struct ApiError {
        error: String,
    }
    if let Ok(err) = serde_json::from_slice::<ApiError>(body)
        && !err.error.is_empty()
    {
        return err.error;
    }
    format!("HTTP {status}")
}

fn create_account(config: &ManagerConfig, name: &str) -> Slot<SavedAccount> {
    let url = format!("{}/api/accounts", config.base_url);
    let body = serde_json::to_vec(&serde_json::json!({ "displayName": name })).unwrap_or_default();
    let mut req = ehttp::Request::post(url, body);
    req.headers.insert("Content-Type", "application/json");
    send(req, |bytes| {
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid account response: {e}"))
    })
}

fn fetch_meta(config: &ManagerConfig, account: &SavedAccount, match_id: u64) -> Slot<MetaResponse> {
    let url = format!("{}/api/replays/{match_id:016x}", config.base_url);
    let mut req = ehttp::Request::get(url);
    req.headers
        .insert("Authorization", format!("Bearer {}", account.credential));
    send(req, |bytes| {
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid replay metadata: {e}"))
    })
}

fn fetch_bytes(url: String) -> Slot<Vec<u8>> {
    send(ehttp::Request::get(url), |bytes| Ok(bytes.to_vec()))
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
            Fail(String),
        }
        let action = match &downloads.in_flight[i].step {
            Step::Account(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(account)) => {
                    let next = fetch_meta(&config, &account, match_id);
                    accounts.0.insert(config.base_url.clone(), account);
                    Action::Next(Step::Meta(next))
                }
                Some(Err(err)) => Action::Fail(err),
            },
            Step::Meta(slot) => match take(slot) {
                None => Action::Wait,
                Some(Ok(meta)) => Action::Next(Step::Bytes(fetch_bytes(meta.download_url))),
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
