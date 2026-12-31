//! Native vs. browser differences, kept in one place.
//!
//! Browsers have no process environment, no config directory and no way to
//! quit, so the web build reads settings from `localStorage` and, on a local
//! dev host only, from URL query parameters.

/// The default server port and the next few, for running several servers locally
/// (shared between LAN discovery in `client-lobby` and embedded hosting in `client-host`).
pub const LOCAL_PORTS: std::ops::RangeInclusive<u16> = 5000..=5003;

/// Seconds since the Unix epoch; 0 in the browser, which saves no replays.
pub fn unix_secs() -> u64 {
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    }
    #[cfg(target_family = "wasm")]
    {
        0
    }
}

/// A runtime setting: the process environment natively, the page's URL query
/// parameter of the same name in the browser (`?CITRONAD_AUTOCONNECT=host:port`).
///
/// Query parameters are honored only when the page itself is served from a
/// local dev host ([`is_local_dev_host`]). On the production origin a crafted
/// link must not be able to repoint the lobby or auto-join a stranger's
/// server, so there only the build-time defaults and saved preferences apply.
pub fn env_var(key: &str) -> Option<String> {
    #[cfg(not(target_family = "wasm"))]
    {
        std::env::var(key).ok()
    }
    #[cfg(target_family = "wasm")]
    {
        let location = web_sys::window()?.location();
        if !is_local_dev_host(&location.hostname().ok()?) {
            return None;
        }
        let search = location.search().ok()?;
        web_sys::UrlSearchParams::new_with_str(&search)
            .ok()?
            .get(key)
    }
}

/// Whether a page hostname is a local development host: `localhost`,
/// `*.localhost`, `127.0.0.1` or `[::1]` (as `Location::hostname` spells it).
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub fn is_local_dev_host(hostname: &str) -> bool {
    let host = hostname.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "127.0.0.1"
        || host == "[::1]"
        || host == "::1"
}

/// Whether this is a browser build on a page served from a local dev host
/// ([`is_local_dev_host`]); always `false` natively.
pub fn served_locally() -> bool {
    #[cfg(target_family = "wasm")]
    {
        web_sys::window()
            .and_then(|window| window.location().hostname().ok())
            .is_some_and(|host| is_local_dev_host(&host))
    }
    #[cfg(not(target_family = "wasm"))]
    {
        false
    }
}

/// Whether the player can quit the app (there is no such thing in a browser tab).
pub const CAN_QUIT: bool = cfg!(not(target_family = "wasm"));

/// Whether the player can host a server (a browser cannot bind a socket).
pub const CAN_HOST: bool = cfg!(not(target_family = "wasm"));

/// The browser build: fewer rider voices (audio runs on the main thread).
pub const IS_WEB: bool = cfg!(target_family = "wasm");

/// Whether the page holds the pointer lock, in the browser: it grants a lock
/// only on a click and drops it on its own (Escape, a tab switch), and the
/// window reports neither. `None` natively, where a grab holds until released.
pub fn pointer_locked() -> Option<bool> {
    #[cfg(target_family = "wasm")]
    {
        let document = web_sys::window()?.document()?;
        Some(document.pointer_lock_element().is_some())
    }
    #[cfg(not(target_family = "wasm"))]
    {
        None
    }
}

/// The page's keyboard layout: a JSON map from key code (`"KeyA"`) to what the
/// key prints, left by `web/index.html` where the browser tells it.
#[cfg(target_family = "wasm")]
pub fn keyboard_layout() -> Option<String> {
    let page = web_sys::window()?.document()?.document_element()?;
    page.get_attribute("data-layout")
}

/// Part of a shipped asset file and the file's whole length.
pub struct AssetRange {
    pub bytes: Vec<u8>,
    pub total: u64,
}

/// Path to the `assets/` folder on desktop: `AssetPlugin`'s default (`"assets"`),
/// except inside a macOS `.app` bundle (`*.app/Contents/MacOS/<bin>`) where
/// Apple's layout keeps data in `../Resources/assets`.
#[cfg(not(target_family = "wasm"))]
pub fn asset_file_path() -> String {
    #[cfg(target_os = "macos")]
    if std::env::var_os("BEVY_ASSET_ROOT").is_none()
        && std::env::var_os("CARGO_MANIFEST_DIR").is_none()
        && let Ok(exe) = std::env::current_exe()
        && let Some(resources) = bundle_assets_dir(&exe)
        && resources.is_dir()
    {
        return resources.to_string_lossy().into_owned();
    }
    bevy::asset::AssetPlugin::default().file_path
}

/// If `exe` sits in `.../Contents/MacOS/<bin>`, return `.../Contents/Resources/assets`.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_assets_dir(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    Some(contents.join("Resources").join("assets"))
}

/// Read at most `len` bytes of a shipped asset (`path` under `assets/`) from
/// `start`, without loading the rest of the file: a file read on the IO pool
/// natively, an HTTP Range request in the browser. `done` gets the bytes (fewer
/// at the end of the file, the whole rest if the server ignores Range) and the
/// file's length; it may run on another thread.
pub fn read_asset_range(
    path: &str,
    start: u64,
    len: u64,
    done: impl FnOnce(Result<AssetRange, String>) + Send + 'static,
) {
    #[cfg(not(target_family = "wasm"))]
    {
        use bevy::asset::io::file::FileAssetReader;
        use std::io::{Read, Seek, SeekFrom};
        let file = FileAssetReader::new(asset_file_path())
            .root_path()
            .join(path);
        let read = move || -> std::io::Result<AssetRange> {
            let mut handle = std::fs::File::open(&file)?;
            let total = handle.metadata()?.len();
            handle.seek(SeekFrom::Start(start))?;
            let mut bytes = Vec::new();
            handle.take(len).read_to_end(&mut bytes)?;
            Ok(AssetRange { bytes, total })
        };
        bevy::tasks::IoTaskPool::get()
            .spawn(async move { done(read().map_err(|err| err.to_string())) })
            .detach();
    }
    #[cfg(target_family = "wasm")]
    {
        let end = start + len.max(1) - 1;
        let request = ehttp::Request::get(format!("assets/{path}"))
            .with_header("Range", format!("bytes={start}-{end}"));
        ehttp::fetch(request, move |result| {
            done(match result {
                // A server that ignores Range sends the whole file (200): all
                // of it from `start` comes back, more than asked.
                Ok(response) if response.status == 200 => {
                    tracing::warn!(
                        path = %response.url,
                        "The server ignores Range requests: the whole file was downloaded"
                    );
                    Ok(AssetRange {
                        total: response.bytes.len() as u64,
                        bytes: response
                            .bytes
                            .get(start as usize..)
                            .unwrap_or_default()
                            .to_vec(),
                    })
                }
                Ok(response) if response.status == 206 => {
                    // "bytes 0-1023/36225973"
                    let total = response
                        .headers
                        .get("content-range")
                        .and_then(|range| range.rsplit('/').next())
                        .and_then(|total| total.trim().parse().ok());
                    total
                        .map(|total| AssetRange {
                            bytes: response.bytes,
                            total,
                        })
                        .ok_or_else(|| "no file length in Content-Range".to_owned())
                }
                Ok(response) => Err(format!("HTTP {}", response.status)),
                Err(err) => Err(err),
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{bundle_assets_dir, is_local_dev_host};

    #[test]
    fn resolves_macos_app_bundle_resources_assets() {
        assert_eq!(
            bundle_assets_dir(Path::new(
                "/Applications/Citronad.app/Contents/MacOS/citronad-client"
            )),
            Some(PathBuf::from(
                "/Applications/Citronad.app/Contents/Resources/assets"
            ))
        );
        assert_eq!(
            bundle_assets_dir(Path::new("/usr/local/bin/citronad-client")),
            None
        );
        assert_eq!(
            bundle_assets_dir(Path::new("/tmp/MacOS/citronad-client")),
            None
        );
    }

    #[test]
    fn only_local_hosts_may_override_settings() {
        for host in [
            "localhost",
            "LOCALHOST.",
            "app.localhost",
            "127.0.0.1",
            "[::1]",
        ] {
            assert!(is_local_dev_host(host), "{host}");
        }
        for host in [
            "play.citron.ad",
            "localhost.evil.com",
            "evil-localhost",
            "127.0.0.1.evil.com",
            "10.0.0.5",
            "",
        ] {
            assert!(!is_local_dev_host(host), "{host}");
        }
    }
}

/// `localStorage` access for the web build's preferences.
#[cfg(target_family = "wasm")]
pub mod local_storage {
    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn read(key: &str) -> Option<String> {
        storage()?.get_item(key).ok()?
    }

    pub fn write(key: &str, value: &str) -> Result<(), String> {
        storage()
            .ok_or("localStorage is unavailable")?
            .set_item(key, value)
            .map_err(|err| format!("{err:?}"))
    }
}
