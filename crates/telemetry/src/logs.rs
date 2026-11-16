//! Log records, for both exports (`otlp` and `pull`): which `tracing` events
//! become records, and the privacy gate every record passes before it is
//! queued for export.

use opentelemetry::logs::{AnyValue, LogRecord as _};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_sdk::logs::{SdkLogRecord, SdkLoggerProvider};
use tracing_subscriber::Layer as _;
use tracing_subscriber::Registry;

use crate::scrub;

/// What `LogPlugin::custom_layer` takes (`bevy::log::BoxedLayer`).
pub type LogLayer = Box<dyn tracing_subscriber::Layer<Registry> + Send + Sync + 'static>;

/// A `tracing` layer turning WARN and ERROR events whose target starts with
/// one of `targets` into records of `provider`. Libraries are left out on
/// purpose: an exporter's own HTTP stack would feed itself, and network
/// crates log peer addresses.
pub(crate) fn layer(provider: &SdkLoggerProvider, targets: &'static [&'static str]) -> LogLayer {
    let filter = tracing_subscriber::filter::filter_fn(move |meta| {
        *meta.level() <= tracing::Level::WARN
            && targets.iter().any(|t| meta.target().starts_with(t))
    });
    Box::new(OpenTelemetryTracingBridge::new(provider).with_filter(filter))
}

/// The privacy gate: a message body holding an address, a home path, a user
/// name or one of `secrets` is scrubbed; a record whose attributes hold one is
/// refused (`false`: drop it), since the SDK cannot rewrite attributes.
pub(crate) fn clean(record: &mut SdkLogRecord, secrets: &[&str]) -> bool {
    let leaks = record.attributes_iter().any(|(_, value)| match value {
        AnyValue::String(s) => scrub::scrub_with(s.as_str(), secrets) != s.as_str(),
        _ => false,
    });
    if leaks {
        return false;
    }
    if let Some(AnyValue::String(body)) = record.body() {
        let clean = scrub::scrub_with(body.as_str(), secrets);
        if clean != body.as_str() {
            record.set_body(AnyValue::from(clean));
        }
    }
    true
}
