//! Localhost-only HTTP debug endpoint (`GET /debug/stats`, `GET /healthz`).
//!
//! Enabled only when `DEBUG_PORT` is set to a non-zero port, and always bound
//! to `127.0.0.1` so it is reachable only via SSH / loopback. Never exposes
//! peer IP addresses or player names.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use serde::Serialize;

use crate::stats::{Anomaly, ServerStats, update_stats};

/// Env var that enables the localhost debug HTTP server (`0` or unset = disabled).
pub const DEBUG_PORT_ENV: &str = "DEBUG_PORT";

const IO_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_REQUEST_BYTES: usize = 4096;

/// Read [`DEBUG_PORT_ENV`] from the process environment.
pub fn port_from_env() -> Result<Option<u16>, String> {
    port_from_map(&|key| std::env::var(key).ok())
}

/// Test seam: parse `DEBUG_PORT` from any key-value lookup.
pub fn port_from_map(get: &dyn Fn(&str) -> Option<String>) -> Result<Option<u16>, String> {
    let Some(raw) = get(DEBUG_PORT_ENV) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    let port = trimmed
        .parse::<u16>()
        .map_err(|_| format!("{DEBUG_PORT_ENV}={raw:?}: expected a port number (0 to disable)"))?;
    if port == 0 {
        return Ok(None);
    }
    Ok(Some(port))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkSnapshot {
    pub id: u64,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_pct: f32,
    pub bytes_in_per_sec: u32,
    pub bytes_out_per_sec: u32,
    pub packets_in_per_sec: u32,
    pub packets_out_per_sec: u32,
    pub fragments_out_per_sec: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DebugSnapshot {
    pub version: &'static str,
    pub protocol_id: u32,
    pub tick_hz: f64,
    pub uptime_secs: f64,
    pub bot_valve_cap: &'static str,
    pub ticks: u32,
    pub tick_p50_ms: f32,
    pub tick_p99_ms: f32,
    pub tick_max_ms: f32,
    pub overruns: u64,
    pub bot_plan_p99_ms: f32,
    pub post_p99_ms: f32,
    pub post_max_ms: f32,
    pub loop_gap_max_ms: f32,
    pub humans: u32,
    pub bots: u32,
    pub links: u32,
    pub unadmitted: u32,
    pub max_trail_corners: u32,
    pub per_link: Vec<LinkSnapshot>,
    pub recent_anomalies: Vec<Anomaly>,
}

impl DebugSnapshot {
    fn from_stats(stats: &ServerStats, tick_hz: f64, valve: Option<&game::bot::BotValve>) -> Self {
        let bot_valve_cap = match valve.map(game::bot::BotValve::cap) {
            Some(bots::schedule::Level::Skip) => "skip",
            Some(bots::schedule::Level::Reflex) => "reflex",
            Some(bots::schedule::Level::Tactical) => "tactical",
            Some(bots::schedule::Level::Full) | None => "full",
        };
        Self {
            version: env!("CARGO_PKG_VERSION"),
            protocol_id: shared::protocol::session_protocol_id(tick_hz),
            tick_hz,
            uptime_secs: stats.uptime_secs,
            bot_valve_cap,
            ticks: stats.ticks,
            tick_p50_ms: stats.tick_p50_ms,
            tick_p99_ms: stats.tick_p99_ms,
            tick_max_ms: stats.tick_max_ms,
            overruns: stats.overruns,
            bot_plan_p99_ms: stats.bot_plan_p99_ms,
            post_p99_ms: stats.post_p99_ms,
            post_max_ms: stats.post_max_ms,
            loop_gap_max_ms: stats.loop_gap_max_ms,
            humans: stats.humans,
            bots: stats.bots,
            links: stats.links,
            unadmitted: stats.unadmitted,
            max_trail_corners: stats.max_trail_corners,
            per_link: stats
                .per_link
                .iter()
                .map(|link| LinkSnapshot {
                    id: link.link.to_bits(),
                    rtt_ms: link.rtt_ms,
                    jitter_ms: link.jitter_ms,
                    loss_pct: link.loss * 100.0,
                    bytes_in_per_sec: link.bytes_in_per_sec,
                    bytes_out_per_sec: link.bytes_out_per_sec,
                    packets_in_per_sec: link.packets_in_per_sec,
                    packets_out_per_sec: link.packets_out_per_sec,
                    fragments_out_per_sec: link.fragments_out_per_sec,
                })
                .collect(),
            recent_anomalies: stats.recent_anomalies.iter().cloned().collect(),
        }
    }
}

/// Shared snapshot read by the detached `debug-http` thread.
#[derive(Resource, Clone)]
pub struct DebugProbe(pub Arc<Mutex<DebugSnapshot>>);

/// Bind `127.0.0.1:<port>` and serve `/debug/stats` and `/healthz` on a
/// detached thread.
pub fn spawn(port: u16, snapshot: Arc<Mutex<DebugSnapshot>>) -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let addr = listener.local_addr()?;
    std::thread::Builder::new()
        .name("debug-http".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                handle_connection(stream, &snapshot);
            }
        })?;
    Ok(addr)
}

fn handle_connection(mut stream: TcpStream, snapshot: &Arc<Mutex<DebugSnapshot>>) {
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut buf = [0_u8; MAX_REQUEST_BYTES];
    let mut filled = 0;

    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return;
        };
        if remaining.is_zero() {
            return;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => {
                filled += n;
                let head = &buf[..filled];
                if head.windows(4).any(|w| w == b"\r\n\r\n")
                    || head.windows(2).any(|w| w == b"\n\n")
                {
                    break;
                }
                if filled == MAX_REQUEST_BYTES {
                    write_response(
                        &mut stream,
                        "400 Bad Request",
                        "",
                        "text/plain",
                        b"bad request\n",
                        false,
                    );
                    return;
                }
            }
            Err(_) => return,
        }
    }

    if filled == 0 {
        return;
    }
    let raw = String::from_utf8_lossy(&buf[..filled]);
    let first_line = raw.lines().next().unwrap_or("").trim_end_matches('\r');
    let mut parts = first_line.split_whitespace();
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        write_response(
            &mut stream,
            "400 Bad Request",
            "",
            "text/plain",
            b"bad request\n",
            false,
        );
        return;
    };
    if !version.starts_with("HTTP/") {
        write_response(
            &mut stream,
            "400 Bad Request",
            "",
            "text/plain",
            b"bad request\n",
            false,
        );
        return;
    }
    let path = target.split('?').next().unwrap_or(target);

    if method != "GET" {
        write_response(
            &mut stream,
            "405 Method Not Allowed",
            "Allow: GET\r\n",
            "text/plain",
            b"method not allowed\n",
            method == "HEAD",
        );
        return;
    }
    match path {
        "/debug/stats" => {
            let body = {
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                serde_json::to_vec(&*guard).unwrap_or_else(|_| b"{}".to_vec())
            };
            write_response(&mut stream, "200 OK", "", "application/json", &body, false);
        }
        "/healthz" => {
            write_response(&mut stream, "200 OK", "", "text/plain", b"ok\n", false);
        }
        _ => {
            write_response(
                &mut stream,
                "404 Not Found",
                "",
                "text/plain",
                b"not found\n",
                false,
            );
        }
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    extra_headers: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) {
    let content_len = if head_only { 0 } else { body.len() };
    let header = format!(
        "HTTP/1.1 {status}\r\n{extra_headers}Content-Type: {content_type}\r\nContent-Length: {content_len}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(header.as_bytes());
    if !head_only {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

/// Update the shared [`DebugSnapshot`] whenever [`ServerStats`] changes.
pub fn update_snapshot(
    stats: Res<ServerStats>,
    rate: Option<Res<shared::TickRate>>,
    valve: Option<Res<game::bot::BotValve>>,
    probe: Res<DebugProbe>,
) {
    let tick_hz = rate.map_or(shared::TICK_HZ, |r| r.hz());
    let next = DebugSnapshot::from_stats(&stats, tick_hz, valve.as_deref());
    *probe.0.lock().unwrap_or_else(|e| e.into_inner()) = next;
}

/// Start the localhost debug HTTP server on `port` and keep its snapshot in sync.
pub fn add(app: &mut App, port: u16) {
    let tick_hz = app
        .world()
        .get_resource::<shared::TickRate>()
        .map_or(shared::TICK_HZ, |r| r.hz());
    let initial = DebugSnapshot::from_stats(&ServerStats::default(), tick_hz, None);
    let snapshot = Arc::new(Mutex::new(initial));
    match spawn(port, Arc::clone(&snapshot)) {
        Ok(addr) => {
            tracing::info!(%addr, "Debug HTTP listening");
            app.insert_resource(DebugProbe(snapshot));
            app.add_systems(
                Update,
                update_snapshot
                    .after(update_stats)
                    .run_if(resource_changed::<ServerStats>),
            );
        }
        Err(error) => {
            tracing::error!(port, %error, "Debug HTTP disabled");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Read;

    #[test]
    fn port_from_map_parses_optional_port() {
        let map = |pairs: &[(&str, &str)]| {
            let m: HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            port_from_map(&|k| m.get(k).cloned())
        };
        assert_eq!(map(&[]), Ok(None));
        assert_eq!(map(&[(DEBUG_PORT_ENV, "")]), Ok(None));
        assert_eq!(map(&[(DEBUG_PORT_ENV, "0")]), Ok(None));
        assert_eq!(map(&[(DEBUG_PORT_ENV, "9100")]), Ok(Some(9100)));
        assert!(map(&[(DEBUG_PORT_ENV, "abc")]).is_err());
    }

    fn http_get(addr: SocketAddr, path: &str) -> (String, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        stream.flush().unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    }

    #[test]
    fn debug_http_serves_stats_healthz_and_404() {
        let snapshot = Arc::new(Mutex::new(DebugSnapshot::from_stats(
            &ServerStats {
                humans: 2,
                bots: 5,
                post_p99_ms: 0.35,
                post_max_ms: 1.8,
                loop_gap_max_ms: 1.4,
                max_trail_corners: 18,
                ..Default::default()
            },
            60.0,
            None,
        )));
        let addr = spawn(0, snapshot).unwrap();
        assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);

        let (head, body) = http_get(addr, "/debug/stats");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["humans"], 2);
        assert_eq!(json["bots"], 5);
        assert_eq!(json["tick_hz"], 60.0);
        assert_eq!(
            json["protocol_id"],
            shared::protocol::session_protocol_id(60.0)
        );
        assert_eq!(json["post_max_ms"], 1.8);
        assert_eq!(json["max_trail_corners"], 18);
        assert!(json.get("per_link").is_some());
        assert!(json.get("recent_anomalies").is_some());
        assert!(!body.contains("\"ip\""), "no IP fields: {body}");

        let (head, body) = http_get(addr, "/healthz");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert_eq!(body, "ok\n");

        let (head, _) = http_get(addr, "/unknown");
        assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");

        // Immediate EOF closes without writing a 405 response.
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            assert!(raw.is_empty(), "expected silent close, got {raw:?}");
        }

        // HEAD returns 405 with Allow: GET and an empty body.
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            write!(stream, "HEAD /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            stream.flush().unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            let (head, body) = raw.split_once("\r\n\r\n").unwrap();
            assert!(
                head.starts_with("HTTP/1.1 405 Method Not Allowed"),
                "{head}"
            );
            assert!(head.contains("Allow: GET"), "{head}");
            assert!(body.is_empty(), "HEAD must have empty body: {body:?}");
        }

        // POST returns 405 with Allow: GET.
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            write!(
                stream,
                "POST /debug/stats HTTP/1.1\r\nHost: localhost\r\n\r\n"
            )
            .unwrap();
            stream.flush().unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            let (head, _) = raw.split_once("\r\n\r\n").unwrap();
            assert!(
                head.starts_with("HTTP/1.1 405 Method Not Allowed"),
                "{head}"
            );
            assert!(head.contains("Allow: GET"), "{head}");
        }

        // Malformed request line returns 400.
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            write!(stream, "GET /healthz\r\n\r\n").unwrap();
            stream.flush().unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            let (head, _) = raw.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 400 Bad Request"), "{head}");
        }
    }
}
