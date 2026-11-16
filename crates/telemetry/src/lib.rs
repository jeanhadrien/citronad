//! Telemetry plumbing shared by the server and the client: who is sending
//! (resource attributes), what must never be sent (the privacy [`scrub`]),
//! and, with the `otlp` feature, the native OTLP/HTTP export ([`Telemetry`]).
//!
//! Knows no game crate. The figures themselves are computed by the runners
//! (`server::stats`) and written to the `metrics` facade; this crate only
//! ships them. Plan and privacy rules: `plans/telemetry.md`.

pub mod scrub;

#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
mod logs;
#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
pub use logs::LogLayer;

#[cfg(all(feature = "otlp", not(target_arch = "wasm32")))]
mod otlp;
#[cfg(all(feature = "otlp", not(target_arch = "wasm32")))]
pub use otlp::Telemetry;

#[cfg(feature = "pull")]
pub mod pull;

pub use opentelemetry::KeyValue;

/// Name of the meter every `metrics` instrument is created on.
#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
const METER: &str = "tron-zero";

/// Why export could not start.
#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
#[derive(Debug)]
pub enum InstallError {
    /// An exporter could not be built (a malformed endpoint, a TLS setup).
    Exporter(String),
    /// Another `metrics` recorder is already installed in this process.
    RecorderTaken,
}

#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
impl core::fmt::Display for InstallError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Exporter(e) => write!(f, "OTLP exporter: {e}"),
            Self::RecorderTaken => f.write_str("a metrics recorder is already installed"),
        }
    }
}

#[cfg(any(feature = "pull", all(feature = "otlp", not(target_arch = "wasm32"))))]
impl std::error::Error for InstallError {}

use std::sync::OnceLock;

/// The standard OTLP endpoint variable. Unset or empty: no export at all.
pub const ENDPOINT_ENV: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";

/// The commit this build was made from (`build.rs`): `GIT_SHA` at build time,
/// else `git rev-parse`, else `unknown`.
pub const GIT_SHA: &str = env!("TRON_GIT_SHA");

/// `service.name` of each process that reports.
pub mod service {
    pub const SERVER: &str = "tron-zero-server";
    pub const CLIENT: &str = "tron-zero-client";
}

/// Resource attribute keys. A process sends these and nothing else (see
/// [`attributes`]); the collector's allowlist mirrors [`attr::ALLOWED`].
pub mod attr {
    pub const SERVICE_NAME: &str = "service.name";
    pub const SERVICE_VERSION: &str = "service.version";
    /// Random per launch, never saved: two launches cannot be linked.
    pub const SERVICE_INSTANCE_ID: &str = "service.instance.id";
    pub const OS_TYPE: &str = "os.type";
    /// `PROTOCOL_ID` as 8 hex digits, as the version-mismatch message shows it.
    pub const PROTOCOL_ID: &str = "tron.protocol_id";
    pub const GIT_SHA: &str = "tron.git_sha";
    /// `native` or `wasm`.
    pub const TARGET: &str = "tron.target";
    /// Server: requires join tickets and reports results.
    pub const RANKED: &str = "tron.ranked";
    /// Server: runs the official config embedded in the binary.
    pub const OFFICIAL: &str = "tron.official";

    /// Every key [`super::attributes`] lets through.
    pub const ALLOWED: &[&str] = &[
        SERVICE_NAME,
        SERVICE_VERSION,
        SERVICE_INSTANCE_ID,
        OS_TYPE,
        PROTOCOL_ID,
        GIT_SHA,
        TARGET,
        RANKED,
        OFFICIAL,
    ];
}

/// What a process says about itself, whatever it runs.
#[derive(Debug, Clone, Copy)]
pub struct Service {
    /// One of [`service`].
    pub name: &'static str,
    /// `CARGO_PKG_VERSION` of the binary.
    pub version: &'static str,
    /// The wire protocol id (`shared::protocol::PROTOCOL_ID`).
    pub protocol_id: u32,
}

/// The configured endpoint, or `None` (telemetry off) when the variable is
/// unset or blank. The exporter reads the variable itself; this only decides
/// whether to start one.
pub fn endpoint_from_env() -> Option<String> {
    std::env::var(ENDPOINT_ENV)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// This launch's `service.instance.id`: 128 random bits in hex, drawn once
/// and kept in memory only.
pub fn instance_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| format!("{:032x}", rand::random::<u128>()))
}

/// Hex digits of [`instance_id`] that make the short session id.
pub const SESSION_ID_CHARS: usize = 8;

/// The short session id a player reads out of the overlay for a bug report:
/// the start of [`instance_id`], so it finds this launch's records.
pub fn session_id() -> &'static str {
    &instance_id()[..SESSION_ID_CHARS]
}

/// `native` or `wasm`.
pub const fn target() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        "wasm"
    } else {
        "native"
    }
}

/// The OpenTelemetry `os.type` of this build (`unknown` in a browser: the
/// build target says nothing about the visitor's OS).
pub fn os_type() -> &'static str {
    match std::env::consts::OS {
        "macos" | "ios" => "darwin",
        "windows" => "windows",
        "linux" | "android" => "linux",
        "freebsd" => "freebsd",
        "netbsd" => "netbsd",
        "openbsd" => "openbsd",
        _ => "unknown",
    }
}

/// The resource attributes of `service`, plus `extra` (a runner's own, e.g.
/// [`attr::RANKED`]). Keys outside [`attr::ALLOWED`] are dropped, so a
/// careless caller cannot attach a host name or a player to every record.
pub fn attributes(service: &Service, extra: impl IntoIterator<Item = KeyValue>) -> Vec<KeyValue> {
    let base = [
        KeyValue::new(attr::SERVICE_NAME, service.name),
        KeyValue::new(attr::SERVICE_VERSION, service.version),
        KeyValue::new(attr::SERVICE_INSTANCE_ID, instance_id()),
        KeyValue::new(attr::OS_TYPE, os_type()),
        KeyValue::new(attr::PROTOCOL_ID, format!("{:08x}", service.protocol_id)),
        KeyValue::new(attr::GIT_SHA, GIT_SHA),
        KeyValue::new(attr::TARGET, target()),
    ];
    base.into_iter()
        .chain(extra)
        .filter(|kv| attr::ALLOWED.contains(&kv.key.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: Service = Service {
        name: service::SERVER,
        version: "1.2.3",
        protocol_id: 0xAB,
    };

    fn value(attrs: &[KeyValue], key: &str) -> Option<String> {
        attrs
            .iter()
            .find(|kv| kv.key.as_str() == key)
            .map(|kv| kv.value.to_string())
    }

    #[test]
    fn attributes_name_the_build_and_drop_unknown_keys() {
        let attrs = attributes(
            &SERVICE,
            [
                KeyValue::new(attr::RANKED, true),
                KeyValue::new("host.name", "jh-desktop"),
                KeyValue::new("player.name", "Flynn"),
            ],
        );
        assert_eq!(
            value(&attrs, attr::SERVICE_NAME).as_deref(),
            Some("tron-zero-server")
        );
        assert_eq!(
            value(&attrs, attr::PROTOCOL_ID).as_deref(),
            Some("000000ab")
        );
        assert_eq!(value(&attrs, attr::RANKED).as_deref(), Some("true"));
        assert_eq!(value(&attrs, attr::TARGET).as_deref(), Some("native"));
        assert!(value(&attrs, "host.name").is_none());
        assert!(value(&attrs, "player.name").is_none());
        assert!(
            attrs
                .iter()
                .all(|kv| attr::ALLOWED.contains(&kv.key.as_str()))
        );
    }

    #[test]
    fn instance_id_is_random_hex_and_stable_within_a_launch() {
        let id = instance_id();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(id, instance_id());
    }

    #[test]
    fn git_sha_is_baked_in() {
        assert!(!GIT_SHA.is_empty());
    }
}
