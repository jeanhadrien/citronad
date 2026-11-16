//! Native OTLP/HTTP (protobuf) export, published crates only:
//! `metrics-opentelemetry` turns the `metrics` facade into OpenTelemetry
//! instruments, `opentelemetry_sdk`'s periodic reader and batch log processor
//! push them through `opentelemetry-otlp`, and `opentelemetry-appender-tracing`
//! turns `tracing` events into log records.
//!
//! The exporters read the standard variables themselves
//! (`OTEL_EXPORTER_OTLP_ENDPOINT`, `_HEADERS`, `_TIMEOUT`, per-signal
//! variants, `OTEL_METRIC_EXPORT_INTERVAL`, `OTEL_RESOURCE_ATTRIBUTES`).

use core::time::Duration;

use metrics_opentelemetry::{OpenTelemetryMetrics, OpenTelemetryRecorder};
use opentelemetry::logs::{AnyValue, LogRecord as _};
use opentelemetry::metrics::MeterProvider as _;
use opentelemetry::{InstrumentationScope, KeyValue};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{LogExporter, MetricExporter, Protocol, WithExportConfig as _};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::{BatchLogProcessor, LogProcessor, SdkLogRecord, SdkLoggerProvider};
use opentelemetry_sdk::metrics::SdkMeterProvider;
use tracing_subscriber::Layer as _;
use tracing_subscriber::Registry;

use crate::{Service, attributes, endpoint_from_env, scrub};

/// What `LogPlugin::custom_layer` takes (`bevy::log::BoxedLayer`).
pub type LogLayer = Box<dyn tracing_subscriber::Layer<Registry> + Send + Sync + 'static>;

/// Name of the meter every `metrics` instrument is created on.
const METER: &str = "tron-zero";

/// How long a shutdown may wait for the last export.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Why export could not start.
#[derive(Debug)]
pub enum InstallError {
    /// An exporter could not be built (a malformed endpoint, a TLS setup).
    Exporter(String),
    /// Another `metrics` recorder is already installed in this process.
    RecorderTaken,
}

impl core::fmt::Display for InstallError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Exporter(e) => write!(f, "OTLP exporter: {e}"),
            Self::RecorderTaken => f.write_str("a metrics recorder is already installed"),
        }
    }
}

impl std::error::Error for InstallError {}

/// The running export: a meter provider behind the global `metrics` recorder
/// and a logger provider behind [`Telemetry::log_layer`]. Cheap to clone;
/// every clone shuts down the same providers.
///
/// Process-wide: only a binary's `main` calls [`Telemetry::install`], never a
/// library (the hosted server runs inside the client's process).
#[derive(Clone)]
pub struct Telemetry {
    meters: SdkMeterProvider,
    logs: SdkLoggerProvider,
    endpoint: String,
    log_targets: &'static [&'static str],
}

impl Telemetry {
    /// Start exporting when `OTEL_EXPORTER_OTLP_ENDPOINT` is set; `Ok(None)`
    /// (nothing installed, no thread started) when it is not.
    ///
    /// Installs the global `metrics` recorder, with `histograms` giving the
    /// bucket bounds of named histograms (OpenTelemetry's defaults suit
    /// neither milliseconds nor a 8.33 ms budget). Only events of
    /// `log_targets` (crate-name prefixes) at WARN or above become log
    /// records, so neither the exporter's own dependencies nor a library that
    /// logs peer addresses ever reach the export.
    pub fn install(
        service: &Service,
        extra: impl IntoIterator<Item = KeyValue>,
        histograms: &[(&'static str, &[f64])],
        log_targets: &'static [&'static str],
    ) -> Result<Option<Self>, InstallError> {
        let Some(endpoint) = endpoint_from_env() else {
            return Ok(None);
        };
        // `Resource::builder` keeps the SDK's detectors, among them
        // `OTEL_RESOURCE_ATTRIBUTES` (how a deployment states its region).
        let resource = Resource::builder()
            .with_service_name(service.name)
            .with_attributes(attributes(service, extra))
            .build();

        let exporter_error =
            |e: opentelemetry_otlp::ExporterBuildError| InstallError::Exporter(e.to_string());
        let metric_exporter = MetricExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .build()
            .map_err(exporter_error)?;
        let log_exporter = LogExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .build()
            .map_err(exporter_error)?;

        let meters = SdkMeterProvider::builder()
            .with_periodic_exporter(metric_exporter)
            .with_resource(resource.clone())
            .build();
        let logs = SdkLoggerProvider::builder()
            .with_log_processor(Scrubbed(BatchLogProcessor::builder(log_exporter).build()))
            .with_resource(resource)
            .build();

        let mut recorder =
            OpenTelemetryRecorder::new(OpenTelemetryMetrics::new(meters.meter(METER)));
        for (name, bounds) in histograms {
            recorder.set_histogram_bounds_mut(core::iter::once(*name), bounds);
        }
        if metrics::set_global_recorder(recorder).is_err() {
            let _ = meters.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
            let _ = logs.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
            return Err(InstallError::RecorderTaken);
        }
        Ok(Some(Self {
            meters,
            logs,
            endpoint,
            log_targets,
        }))
    }

    /// The endpoint in use (for one startup log line; the headers, which may
    /// hold a token, are never logged).
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// A `tracing` layer turning WARN and ERROR events of the configured
    /// targets into scrubbed log records. Hand it to
    /// `LogPlugin::custom_layer`.
    pub fn log_layer(&self) -> LogLayer {
        let targets = self.log_targets;
        let filter = tracing_subscriber::filter::filter_fn(move |meta| {
            *meta.level() <= tracing::Level::WARN
                && targets.iter().any(|t| meta.target().starts_with(t))
        });
        Box::new(OpenTelemetryTracingBridge::new(&self.logs).with_filter(filter))
    }

    /// Push what is buffered and stop the exporter threads. Call on every
    /// way out of the process (a signal handler that calls `exit` included).
    pub fn shutdown(&self) {
        let _ = self.meters.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        let _ = self.logs.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
    }
}

/// The last privacy gate before the batch: a message body that holds an
/// address, a home path or a user name is scrubbed; a record whose
/// attributes hold one is dropped (the SDK cannot rewrite attributes).
#[derive(Debug)]
struct Scrubbed<P>(P);

impl<P: LogProcessor> LogProcessor for Scrubbed<P> {
    fn emit(&self, record: &mut SdkLogRecord, scope: &InstrumentationScope) {
        let leaks = record.attributes_iter().any(|(_, value)| match value {
            AnyValue::String(s) => scrub::needs_scrub(s.as_str()),
            _ => false,
        });
        if leaks {
            return;
        }
        if let Some(AnyValue::String(body)) = record.body() {
            let clean = scrub::scrub(body.as_str());
            if clean != body.as_str() {
                record.set_body(AnyValue::from(clean));
            }
        }
        self.0.emit(record, scope);
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.0.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(timeout)
    }

    fn event_enabled(
        &self,
        level: opentelemetry::logs::Severity,
        target: &str,
        name: Option<&str>,
    ) -> bool {
        self.0.event_enabled(level, target, name)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.0.set_resource(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::logs::{Logger as _, LoggerProvider as _};
    use opentelemetry_sdk::logs::InMemoryLogExporter;

    fn provider(exporter: &InMemoryLogExporter) -> SdkLoggerProvider {
        SdkLoggerProvider::builder()
            .with_log_processor(Scrubbed(opentelemetry_sdk::logs::SimpleLogProcessor::new(
                exporter.clone(),
            )))
            .build()
    }

    #[test]
    fn records_are_scrubbed_or_dropped_before_export() {
        let exporter = InMemoryLogExporter::default();
        let provider = provider(&exporter);
        let logger = provider.logger("test");

        let mut clean = logger.create_log_record();
        clean.set_body("Turn message flood; closing the link".into());
        logger.emit(clean);

        let mut body = logger.create_log_record();
        body.set_body("peer 10.1.2.3:5000 timed out".into());
        logger.emit(body);

        let mut attr = logger.create_log_record();
        attr.set_body("Manager unreachable".into());
        attr.add_attribute("error", "connect to 10.1.2.3:443 refused");
        logger.emit(attr);

        let bodies: Vec<String> = exporter
            .get_emitted_logs()
            .unwrap()
            .iter()
            .map(|log| match log.record.body() {
                Some(AnyValue::String(s)) => s.as_str().to_owned(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            bodies,
            [
                "Turn message flood; closing the link",
                "peer <ip> timed out"
            ]
        );
    }
}
