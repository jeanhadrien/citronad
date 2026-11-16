//! The client export, one path for native and wasm: the same `metrics` ->
//! OpenTelemetry recorder and SDK as the server's `otlp`, but nothing runs on
//! its own. The SDK's [`ManualReader`] is collected when the caller (a Bevy
//! system) calls [`ClientExport::flush`], the result is encoded as OTLP/JSON
//! with `opentelemetry-proto` and POSTed with `ehttp` (a thread natively,
//! `fetch` in the browser). No exporter thread, no async runtime.
//!
//! Bounded and silent by design: one export in flight at most, exponential
//! backoff after a failure, failures logged at `debug!` only. Metrics are
//! cumulative, so a failed export loses nothing (the next one carries the
//! totals); log records wait in a small queue that drops the oldest.
//!
//! Consent: [`ClientExport::set_enabled`] gates everything at once. While off,
//! no instrument records, no log record is queued and nothing is sent.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use core::time::Duration;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, Weak};

use metrics::{Counter, Gauge, Histogram, Key, KeyName, Metadata, Recorder, SharedString, Unit};
use metrics_opentelemetry::{OpenTelemetryMetrics, OpenTelemetryRecorder};
use opentelemetry::InstrumentationScope;
use opentelemetry::KeyValue;
use opentelemetry::metrics::MeterProvider as _;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::common::v1::{AnyValue, InstrumentationScope as ProtoScope};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs, SeverityNumber};
use opentelemetry_proto::tonic::resource::v1::Resource as ProtoResource;
use opentelemetry_proto::transform::common::tonic::ResourceAttributesWithSchema;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::{LogProcessor, SdkLogRecord, SdkLoggerProvider};
use opentelemetry_sdk::metrics::data::ResourceMetrics;
use opentelemetry_sdk::metrics::reader::MetricReader;
use opentelemetry_sdk::metrics::{
    InstrumentKind, ManualReader, Pipeline, SdkMeterProvider, Temporality,
};

use crate::logs::{self, LogLayer};
use crate::{InstallError, METER, Service, attributes, scrub};

/// Path of the OTLP/HTTP metrics receiver under the endpoint.
pub const METRICS_PATH: &str = "/v1/metrics";
/// Path of the OTLP/HTTP logs receiver under the endpoint.
pub const LOGS_PATH: &str = "/v1/logs";
/// First export after start (seconds): early enough that a short session
/// still reports.
pub const FIRST_EXPORT_SECS: f64 = 10.0;
/// Seconds between two exports while they succeed.
pub const EXPORT_INTERVAL_SECS: f64 = 30.0;
/// Longest pause between exports after repeated failures (seconds).
pub const MAX_BACKOFF_SECS: f64 = 900.0;
/// Log records kept between two exports; a full queue drops its oldest.
pub const LOG_CAPACITY: usize = 32;
/// Longest log body sent (bytes); the rest is cut.
pub const MAX_BODY_BYTES: usize = 1024;
/// How long a regular export may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the last export (quit, panic) may hold the process.
const FINAL_TIMEOUT: Duration = Duration::from_secs(1);
/// Scope (`otel.scope.name`) of the panic record.
pub const PANIC_SCOPE: &str = "panic";
/// What the browser lets a keep-alive request carry (64 KiB, all of them
/// together); a body above this is not sent on page hide.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
const KEEPALIVE_LIMIT: usize = 60 * 1024;

/// What the export is told at install.
pub struct PullConfig<'a> {
    pub service: Service,
    /// OTLP/HTTP base URL; [`METRICS_PATH`] and [`LOGS_PATH`] are appended.
    pub endpoint: String,
    /// The runner's own resource attributes (filtered by [`crate::attr::ALLOWED`]).
    pub extra: Vec<KeyValue>,
    /// Bucket bounds of named histograms.
    pub histograms: &'a [(&'static str, &'a [f64])],
    /// Only metrics whose name starts with this are recorded. Everything
    /// else in the process (a hosted server's `server.*`, Lightyear's
    /// `transport/*`, whose labels name peers) gets a no-op handle.
    pub metric_prefix: &'static str,
    /// Crate-name prefixes whose WARN/ERROR events become log records.
    pub log_targets: &'static [&'static str],
}

/// State the recorder, the log queue and the export share.
#[derive(Debug, Default)]
struct Shared {
    enabled: AtomicBool,
    /// Words the scrub also removes (the player name...), set by the caller.
    secrets: Mutex<Vec<String>>,
    logs: Mutex<VecDeque<Queued>>,
}

impl Shared {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }
}

/// A log record waiting for the next export, with its scope name.
#[derive(Debug)]
struct Queued {
    scope: String,
    record: LogRecord,
}

/// A poisoned lock still holds usable data (a queue, a word list).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The lock if free now: a panic hook must never wait on a lock the
/// panicking thread may hold.
fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// The running client export. Cheap to clone; every clone is the same export.
///
/// Process-wide: only a binary's `main` installs it (it sets the global
/// `metrics` recorder), never a library or a test app.
#[derive(Clone)]
pub struct ClientExport(Arc<Inner>);

struct Inner {
    shared: Arc<Shared>,
    reader: Arc<ManualReader>,
    // Kept alive: the reader's pipeline and the log queue hang off them.
    _meters: SdkMeterProvider,
    logger: SdkLoggerProvider,
    log_targets: &'static [&'static str],
    resource: ProtoResource,
    endpoint: String,
    metrics_url: String,
    logs_url: String,
    /// When the next export is due (seconds of the caller's clock); `None`
    /// before the first [`ClientExport::flush`].
    next_export: Mutex<Option<f64>>,
    in_flight: Arc<AtomicUsize>,
    /// Failed exports in a row (reset by a success).
    failures: Arc<AtomicU32>,
}

/// The installed export, for the panic hook and the page-hide listener,
/// which run outside any schedule.
static EXPORT: OnceLock<ClientExport> = OnceLock::new();

impl ClientExport {
    /// Install the global `metrics` recorder (filtered by
    /// [`PullConfig::metric_prefix`]) on a manual reader, and the log queue.
    /// Starts nothing: exports happen in [`Self::flush`]. Enabled at start.
    pub fn install(config: PullConfig<'_>) -> Result<Self, InstallError> {
        let shared = Arc::new(Shared {
            enabled: AtomicBool::new(true),
            ..Shared::default()
        });
        // No detectors: `OTEL_RESOURCE_ATTRIBUTES` cannot add a field here.
        let resource = Resource::builder_empty()
            .with_attributes(attributes(&config.service, config.extra))
            .build();
        let reader = Arc::new(ManualReader::builder().build());
        let meters = SdkMeterProvider::builder()
            .with_reader(SharedReader(Arc::clone(&reader)))
            .with_resource(resource.clone())
            .build();
        let logger = SdkLoggerProvider::builder()
            .with_log_processor(Queue(Arc::clone(&shared)))
            .with_resource(resource.clone())
            .build();
        let mut recorder =
            OpenTelemetryRecorder::new(OpenTelemetryMetrics::new(meters.meter(METER)));
        for (name, bounds) in config.histograms {
            recorder.set_histogram_bounds_mut(core::iter::once(*name), bounds);
        }
        let recorder = Allowed {
            inner: recorder,
            prefix: config.metric_prefix,
            shared: Arc::clone(&shared),
        };
        if metrics::set_global_recorder(recorder).is_err() {
            return Err(InstallError::RecorderTaken);
        }
        let base = config.endpoint.trim().trim_end_matches('/').to_owned();
        let export = Self(Arc::new(Inner {
            shared,
            reader,
            _meters: meters,
            logger,
            log_targets: config.log_targets,
            resource: ProtoResource {
                attributes: ResourceAttributesWithSchema::from(&resource).attributes.0,
                ..ProtoResource::default()
            },
            metrics_url: format!("{base}{METRICS_PATH}"),
            logs_url: format!("{base}{LOGS_PATH}"),
            endpoint: base,
            next_export: Mutex::new(None),
            in_flight: Arc::new(AtomicUsize::new(0)),
            failures: Arc::new(AtomicU32::new(0)),
        }));
        let _ = EXPORT.set(export.clone());
        Ok(export)
    }

    /// The endpoint in use (base URL).
    pub fn endpoint(&self) -> &str {
        &self.0.endpoint
    }

    /// Turn the export on or off, at once. Off: nothing records, the queued
    /// log records are dropped, nothing is sent (an export already on the
    /// wire cannot be called back).
    pub fn set_enabled(&self, on: bool) {
        self.0.shared.enabled.store(on, Ordering::Release);
        if !on {
            lock(&self.0.shared.logs).clear();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.0.shared.enabled()
    }

    /// Words the scrub removes from log text on top of its own patterns
    /// (the player's name, a server the player typed). Blank and very short
    /// ones are ignored by the scrub.
    pub fn set_secrets(&self, secrets: Vec<String>) {
        *lock(&self.0.shared.secrets) = secrets;
    }

    /// The `tracing` layer feeding the log queue (WARN and above, the
    /// configured targets). Hand it to `LogPlugin::custom_layer`.
    pub fn log_layer(&self) -> LogLayer {
        logs::layer(&self.0.logger, self.0.log_targets)
    }

    /// Export if one is due at `now` (seconds of any monotonic clock the
    /// caller keeps; call it every frame, it returns at once otherwise).
    pub fn flush(&self, now: f64) {
        let inner = &self.0;
        if !inner.shared.enabled() || inner.in_flight.load(Ordering::Acquire) > 0 {
            return;
        }
        {
            let mut next = lock(&inner.next_export);
            match *next {
                None => {
                    *next = Some(now + FIRST_EXPORT_SECS);
                    return;
                }
                Some(at) if now < at => return,
                Some(_) => *next = Some(now + backoff(inner.failures.load(Ordering::Acquire))),
            }
        }
        if let Some(body) = self.metrics_json() {
            self.post(&inner.metrics_url, body);
        }
        if let Some(body) = self.logs_json(Vec::new()) {
            self.post(&inner.logs_url, body);
        }
    }

    /// The last export, on quit (native, blocking a short while) or when the
    /// page is hidden (browser, keep-alive `fetch`). Nothing when disabled,
    /// nor while the collector is failing (see [`Self::may_send_now`]).
    pub fn flush_final(&self) {
        if !self.may_send_now() {
            return;
        }
        let metrics = self.metrics_json();
        let logs = self.logs_json(Vec::new());
        for (url, body) in [(&self.0.metrics_url, metrics), (&self.0.logs_url, logs)] {
            if let Some(body) = body {
                send_now(url, body);
            }
        }
    }

    /// Chain a panic hook that sends one scrubbed log record (the panic
    /// message and location) with the queued ones, then calls the previous
    /// hook. Install it after anything else that sets a hook (Bevy's
    /// `PanicHandlerPlugin` on wasm), or that hook replaces this one.
    pub fn install_panic_hook() {
        static REPORTING: AtomicBool = AtomicBool::new(false);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // A panic while reporting one must not report again.
            if !REPORTING.swap(true, Ordering::AcqRel)
                && let Some(export) = EXPORT.get()
            {
                export.report_panic(info);
            }
            previous(info);
        }));
    }

    /// The browser hides or leaves the page (tab switch, close, reload):
    /// flush then, since a hidden tab stops running frames and a closed one
    /// never runs another.
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn flush_on_page_hide(&self) {
        let export = self.clone();
        web::on_page_hide(move || export.flush_final());
    }

    /// Whether a send that holds the process (quit, panic) is worth it:
    /// enabled, and the last export did not fail. A collector known to be
    /// down (not deployed, offline) must not delay quitting.
    fn may_send_now(&self) -> bool {
        self.is_enabled() && self.0.failures.load(Ordering::Acquire) == 0
    }

    fn report_panic(&self, info: &std::panic::PanicHookInfo<'_>) {
        if !self.may_send_now() {
            return;
        }
        let message = info.payload_as_str().unwrap_or("non-string panic payload");
        let text = match info.location() {
            Some(at) => format!(
                "panicked at {}:{}:{}: {message}",
                at.file(),
                at.line(),
                at.column()
            ),
            None => format!("panicked: {message}"),
        };
        let text = match try_lock(&self.0.shared.secrets) {
            Some(secrets) => {
                let words: Vec<&str> = secrets.iter().map(String::as_str).collect();
                scrub::scrub_with(&text, &words)
            }
            None => scrub::scrub(&text),
        };
        let record = Queued {
            scope: PANIC_SCOPE.to_owned(),
            record: panic_record(&text),
        };
        if let Some(body) = self.logs_json(vec![record]) {
            send_now(&self.0.logs_url, body);
        }
    }

    /// Collect the reader and encode it; `None` when there is nothing to
    /// send (or the reader is gone).
    fn metrics_json(&self) -> Option<Vec<u8>> {
        let mut collected = ResourceMetrics::default();
        self.0.reader.collect(&mut collected).ok()?;
        let any = collected
            .scope_metrics()
            .any(|scope| scope.metrics().next().is_some());
        if !any {
            return None;
        }
        serde_json::to_vec(&ExportMetricsServiceRequest::from(&collected)).ok()
    }

    /// Drain the log queue (without waiting on it) plus `extra`, encoded;
    /// `None` when there is no record.
    fn logs_json(&self, extra: Vec<Queued>) -> Option<Vec<u8>> {
        let mut records: Vec<Queued> = try_lock(&self.0.shared.logs)
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default();
        records.extend(extra);
        if records.is_empty() {
            return None;
        }
        let mut scopes: Vec<ScopeLogs> = Vec::new();
        for Queued { scope, record } in records {
            match scopes
                .iter_mut()
                .find(|s| s.scope.as_ref().is_some_and(|s| s.name == scope))
            {
                Some(found) => found.log_records.push(record),
                None => scopes.push(ScopeLogs {
                    scope: Some(ProtoScope {
                        name: scope,
                        ..ProtoScope::default()
                    }),
                    log_records: vec![record],
                    ..ScopeLogs::default()
                }),
            }
        }
        let request = ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs {
                resource: Some(self.0.resource.clone()),
                scope_logs: scopes,
                ..ResourceLogs::default()
            }],
        };
        serde_json::to_vec(&request).ok()
    }

    /// POST in the background; the answer only moves the backoff.
    fn post(&self, url: &str, body: Vec<u8>) {
        let in_flight = Arc::clone(&self.0.in_flight);
        let failures = Arc::clone(&self.0.failures);
        in_flight.fetch_add(1, Ordering::AcqRel);
        ehttp::fetch(request(url, body, REQUEST_TIMEOUT), move |result| {
            match result {
                Ok(response) if response.ok => failures.store(0, Ordering::Release),
                Ok(response) => {
                    failures.fetch_add(1, Ordering::AcqRel);
                    tracing::debug!(status = response.status, "Telemetry export refused");
                }
                Err(err) => {
                    failures.fetch_add(1, Ordering::AcqRel);
                    tracing::debug!(%err, "Telemetry export failed");
                }
            }
            in_flight.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

/// Pause before the next export after `failures` failed ones in a row:
/// [`EXPORT_INTERVAL_SECS`], doubled per failure, at most [`MAX_BACKOFF_SECS`].
pub fn backoff(failures: u32) -> f64 {
    (EXPORT_INTERVAL_SECS * 2f64.powi(failures.min(16) as i32)).min(MAX_BACKOFF_SECS)
}

fn request(url: &str, body: Vec<u8>, timeout: Duration) -> ehttp::Request {
    let mut request = ehttp::Request::post(url, body);
    request.headers = ehttp::Headers::new(&[("Content-Type", "application/json")]);
    request.timeout = Some(timeout);
    request
}

/// Send `body` before the process (or page) goes: blocking natively, a
/// keep-alive `fetch` in the browser. The result is ignored.
fn send_now(url: &str, body: Vec<u8>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = ehttp::fetch_blocking(&request(url, body, FINAL_TIMEOUT));
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let _ = FINAL_TIMEOUT;
        if body.len() <= KEEPALIVE_LIMIT {
            web::post_keepalive(url, &body);
        }
    }
}

/// The one record a panic sends: severity FATAL, the scrubbed message.
fn panic_record(text: &str) -> LogRecord {
    let now = opentelemetry::time::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    LogRecord {
        time_unix_nano: now,
        observed_time_unix_nano: now,
        severity_number: SeverityNumber::Fatal as i32,
        severity_text: "FATAL".to_owned(),
        body: Some(AnyValue {
            value: Some(Value::StringValue(truncate(text).to_owned())),
        }),
        ..LogRecord::default()
    }
}

/// `text` cut to [`MAX_BODY_BYTES`] on a character boundary.
fn truncate(text: &str) -> &str {
    if text.len() <= MAX_BODY_BYTES {
        return text;
    }
    let mut end = MAX_BODY_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The SDK owns its reader; the export needs to call it too.
#[derive(Debug, Clone)]
struct SharedReader(Arc<ManualReader>);

impl MetricReader for SharedReader {
    fn register_pipeline(&self, pipeline: Weak<Pipeline>) {
        self.0.register_pipeline(pipeline);
    }

    fn collect(&self, rm: &mut ResourceMetrics) -> OTelSdkResult {
        self.0.collect(rm)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.0.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(timeout)
    }

    fn temporality(&self, kind: InstrumentKind) -> Temporality {
        self.0.temporality(kind)
    }
}

/// The log processor: the privacy gate, then the bounded queue.
#[derive(Debug)]
struct Queue(Arc<Shared>);

impl LogProcessor for Queue {
    fn emit(&self, record: &mut SdkLogRecord, scope: &InstrumentationScope) {
        if !self.0.enabled() {
            return;
        }
        let kept = {
            let secrets = lock(&self.0.secrets);
            let words: Vec<&str> = secrets.iter().map(String::as_str).collect();
            logs::clean(record, &words)
        };
        if !kept {
            return;
        }
        let mut proto = LogRecord::from(&*record);
        // The bridge names events after their source file and line; the
        // scope already says where a record comes from.
        proto.event_name.clear();
        if let Some(AnyValue {
            value: Some(Value::StringValue(body)),
        }) = &mut proto.body
        {
            let cut = truncate(body).len();
            body.truncate(cut);
        }
        let scope = record
            .target()
            .map_or_else(|| scope.name().to_owned(), |t| t.to_string());
        let mut queue = lock(&self.0.logs);
        if queue.len() >= LOG_CAPACITY {
            queue.pop_front();
        }
        queue.push_back(Queued {
            scope,
            record: proto,
        });
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }

    fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
        Ok(())
    }
}

/// The recorder filter: only names with the prefix, only while enabled.
/// `metrics` macros register on every call, so turning the export off
/// stops recording at once.
struct Allowed<R> {
    inner: R,
    prefix: &'static str,
    shared: Arc<Shared>,
}

impl<R> Allowed<R> {
    fn named(&self, name: &str) -> bool {
        name.starts_with(self.prefix)
    }

    fn records(&self, key: &Key) -> bool {
        self.named(key.name()) && self.shared.enabled()
    }
}

impl<R: Recorder> Recorder for Allowed<R> {
    fn describe_counter(&self, key: KeyName, unit: Option<Unit>, description: SharedString) {
        if self.named(key.as_str()) {
            self.inner.describe_counter(key, unit, description);
        }
    }

    fn describe_gauge(&self, key: KeyName, unit: Option<Unit>, description: SharedString) {
        if self.named(key.as_str()) {
            self.inner.describe_gauge(key, unit, description);
        }
    }

    fn describe_histogram(&self, key: KeyName, unit: Option<Unit>, description: SharedString) {
        if self.named(key.as_str()) {
            self.inner.describe_histogram(key, unit, description);
        }
    }

    fn register_counter(&self, key: &Key, metadata: &Metadata<'_>) -> Counter {
        if self.records(key) {
            self.inner.register_counter(key, metadata)
        } else {
            Counter::noop()
        }
    }

    fn register_gauge(&self, key: &Key, metadata: &Metadata<'_>) -> Gauge {
        if self.records(key) {
            self.inner.register_gauge(key, metadata)
        } else {
            Gauge::noop()
        }
    }

    fn register_histogram(&self, key: &Key, metadata: &Metadata<'_>) -> Histogram {
        if self.records(key) {
            self.inner.register_histogram(key, metadata)
        } else {
            Histogram::noop()
        }
    }
}

/// The browser side: keep-alive `fetch` and the page-hide listeners.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod web {
    use std::rc::Rc;

    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::closure::Closure;

    /// POST that outlives the page (`keepalive`). Called straight from the
    /// event or the panic, not from a future: a future may never be polled
    /// again. A failure is swallowed (no console noise of ours).
    pub(super) fn post_keepalive(url: &str, body: &[u8]) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        // `web-sys` has no setter for it; the init dict is a plain object.
        let _ = js_sys::Reflect::set(
            &init,
            &wasm_bindgen::JsValue::from_str("keepalive"),
            &wasm_bindgen::JsValue::TRUE,
        );
        init.set_mode(web_sys::RequestMode::Cors);
        if let Ok(headers) = web_sys::Headers::new() {
            let _ = headers.set("Content-Type", "application/json");
            init.set_headers(&headers);
        }
        let bytes = js_sys::Uint8Array::from(body);
        init.set_body(&bytes);
        let promise = window.fetch_with_str_and_init(url, &init);
        thread_local! {
            static IGNORE: Closure<dyn FnMut(wasm_bindgen::JsValue)> =
                Closure::new(|_| {});
        }
        IGNORE.with(|ignore| {
            let _ = promise.catch(ignore);
        });
    }

    /// Run `flush` when the page becomes hidden and when it is left.
    pub(super) fn on_page_hide(flush: impl Fn() + 'static) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let flush = Rc::new(flush);
        let on_hidden = {
            let flush = Rc::clone(&flush);
            let document = document.clone();
            Closure::<dyn FnMut()>::new(move || {
                if document.visibility_state() == web_sys::VisibilityState::Hidden {
                    flush();
                }
            })
        };
        let _ = document.add_event_listener_with_callback(
            "visibilitychange",
            on_hidden.as_ref().unchecked_ref(),
        );
        // Listeners live as long as the page.
        on_hidden.forget();
        let on_leave = Closure::<dyn FnMut()>::new(move || flush());
        let _ =
            window.add_event_listener_with_callback("pagehide", on_leave.as_ref().unchecked_ref());
        on_leave.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        assert_eq!(backoff(0), EXPORT_INTERVAL_SECS);
        assert_eq!(backoff(1), 2.0 * EXPORT_INTERVAL_SECS);
        assert_eq!(backoff(3), 8.0 * EXPORT_INTERVAL_SECS);
        assert_eq!(backoff(10), MAX_BACKOFF_SECS);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF_SECS);
    }

    #[test]
    fn long_bodies_are_cut_on_a_character_boundary() {
        let text = "é".repeat(MAX_BODY_BYTES);
        let cut = truncate(&text);
        assert!(cut.len() <= MAX_BODY_BYTES);
        assert!(cut.chars().all(|c| c == 'é'));
        assert_eq!(truncate("short"), "short");
    }

    #[test]
    fn the_panic_record_is_fatal_and_carries_the_text() {
        let record = panic_record("panicked at src/main.rs:1:2: boom");
        assert_eq!(record.severity_number, SeverityNumber::Fatal as i32);
        assert!(record.time_unix_nano > 0);
        assert!(matches!(
            record.body,
            Some(AnyValue { value: Some(Value::StringValue(ref s)) }) if s.ends_with("boom")
        ));
    }

    /// One install per process (the global recorder): everything that needs
    /// it is checked here. nextest runs each test in its own process.
    #[test]
    fn the_export_records_only_its_metrics_and_clean_logs_while_enabled() {
        use opentelemetry::logs::{LogRecord as _, Logger as _, LoggerProvider as _};

        let export = ClientExport::install(PullConfig {
            service: Service {
                name: crate::service::CLIENT,
                version: "1.2.3",
                protocol_id: 7,
            },
            endpoint: "http://127.0.0.1:9/".to_owned(),
            extra: vec![KeyValue::new("host.name", "jh-desktop")],
            histograms: &[("client.frame.time", &[1.0, 10.0])],
            metric_prefix: "client.",
            log_targets: &["tron_zero_client"],
        })
        .unwrap();
        assert_eq!(export.0.metrics_url, "http://127.0.0.1:9/v1/metrics");
        assert_eq!(export.0.logs_url, "http://127.0.0.1:9/v1/logs");

        metrics::counter!("client.connect.total", "result" => "admitted").increment(1);
        metrics::histogram!("client.frame.time").record(5.0);
        metrics::counter!("server.turns.total").increment(1);
        metrics::counter!("transport/packets_sent").increment(1);
        let json = String::from_utf8(export.metrics_json().unwrap()).unwrap();
        assert!(json.contains("client.connect.total"), "{json}");
        assert!(json.contains("client.frame.time"), "{json}");
        assert!(!json.contains("server.turns"), "{json}");
        assert!(!json.contains("transport/"), "{json}");
        assert!(json.contains("tron-zero-client"), "{json}");
        assert!(!json.contains("jh-desktop"), "{json}");

        export.set_secrets(vec!["Flynn".to_owned()]);
        let logger = export.0.logger.logger("tron_zero_client");
        let mut kept = logger.create_log_record();
        kept.set_body("Flynn lost 10.0.0.1:5000".into());
        logger.emit(kept);
        let mut leaking = logger.create_log_record();
        leaking.set_body("Connection failed".into());
        leaking.add_attribute("reason", "peer 10.0.0.1 gone");
        logger.emit(leaking);
        let logs = String::from_utf8(export.logs_json(Vec::new()).unwrap()).unwrap();
        assert!(logs.contains("<redacted> lost <ip>"), "{logs}");
        assert!(!logs.contains("Connection failed"), "{logs}");
        assert!(
            export.logs_json(Vec::new()).is_none(),
            "the queue was drained"
        );

        // Off: nothing records, nothing queues, nothing flushes.
        export.set_enabled(false);
        metrics::counter!("client.disconnect.total").increment(1);
        let mut late = logger.create_log_record();
        late.set_body("late".into());
        logger.emit(late);
        let json = String::from_utf8(export.metrics_json().unwrap()).unwrap();
        assert!(!json.contains("client.disconnect.total"), "{json}");
        assert!(export.logs_json(Vec::new()).is_none());
        export.flush(0.0);
        export.flush(1000.0);
        assert_eq!(export.0.in_flight.load(Ordering::Acquire), 0);
        assert!(lock(&export.0.next_export).is_none());
    }
}
