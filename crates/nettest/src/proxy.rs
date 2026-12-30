//! Deterministic real-time UDP delay proxy over loopback.
//!
//! Each proxy binds two loopback sockets (client-facing and server-facing) and
//! runs dedicated reader threads that stamp arriving datagrams immediately on
//! OS receipt, avoiding Lightyear's poll-time `LinkConditioner` inflation. A
//! delivery thread releases queued packets at their exact wall-clock deadline
//! using a coarse wait plus short spin-yield so Windows' 15.6 ms timer tick
//! does not quantize latency or jitter.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::Impairment;

/// Coarse-sleep safety margin so Windows' 15.625 ms timer granularity never
/// overshoots a packet's delivery deadline; the final stretch spin-yields.
const SPIN_MARGIN: Duration = Duration::from_millis(20);
const RECV_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_UDP_PAYLOAD: usize = 65_536;
const UPLINK_SEED_SALT: u64 = 0x517c_c1b7_2722_0a95;
const DOWNLINK_SEED_SALT: u64 = 0x9e37_79b9_7f4a_7c15;

/// One-way link impairment applied to datagrams travelling in one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OneWayLink {
    pub delay: Duration,
    /// Uniform ± variation around `delay` (clamped at zero).
    pub jitter: Duration,
    /// Independent per-packet drop probability in `0.0..=1.0`.
    pub loss: f32,
}

impl OneWayLink {
    pub const ZERO: Self = Self {
        delay: Duration::ZERO,
        jitter: Duration::ZERO,
        loss: 0.0,
    };

    pub const fn new(delay_ms: u64, jitter_ms: u64, loss: f32) -> Self {
        Self {
            delay: Duration::from_millis(delay_ms),
            jitter: Duration::from_millis(jitter_ms),
            loss,
        }
    }

    pub fn from_impairment(impairment: Impairment) -> Self {
        Self {
            delay: Duration::from_secs_f64(impairment.rtt_ms as f64 / 2000.0),
            jitter: Duration::from_millis(impairment.jitter_ms),
            loss: impairment.loss,
        }
    }
}

/// Symmetric or asymmetric link configuration for a [`UdpProxy`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProxyConfig {
    pub uplink: OneWayLink,
    pub downlink: OneWayLink,
}

impl ProxyConfig {
    pub fn symmetric(impairment: Impairment) -> Self {
        let one_way = OneWayLink::from_impairment(impairment);
        Self {
            uplink: one_way,
            downlink: one_way,
        }
    }

    pub const fn asymmetric(uplink: OneWayLink, downlink: OneWayLink) -> Self {
        Self { uplink, downlink }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    ToServer,
    ToClient,
}

struct ScheduledPacket {
    deliver_at: Instant,
    seq: u64,
    direction: Direction,
    payload: Vec<u8>,
}

impl PartialEq for ScheduledPacket {
    fn eq(&self, other: &Self) -> bool {
        self.deliver_at == other.deliver_at && self.seq == other.seq
    }
}

impl Eq for ScheduledPacket {}

impl PartialOrd for ScheduledPacket {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledPacket {
    fn cmp(&self, other: &Self) -> Ordering {
        self.deliver_at
            .cmp(&other.deliver_at)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

struct Shared {
    stop: AtomicBool,
    /// Signals a spinning delivery loop that an earlier packet may have arrived.
    dirty: AtomicBool,
    client_peer: Mutex<Option<SocketAddr>>,
    queue: Mutex<BinaryHeap<Reverse<ScheduledPacket>>>,
    wake: Condvar,
}

/// Deterministic splitmix64 PRNG so seeded jitter and loss need no extra crate.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
    }
}

fn sample_delay(rng: &mut Rng, link: OneWayLink) -> Option<Duration> {
    if link.loss > 0.0 && rng.next_f32() < link.loss {
        return None;
    }
    let base = link.delay.as_secs_f64();
    let jitter = link.jitter.as_secs_f64();
    let offset = if jitter > 0.0 {
        (rng.next_f64() * 2.0 - 1.0) * jitter
    } else {
        0.0
    };
    Some(Duration::from_secs_f64((base + offset).max(0.0)))
}

/// Loopback UDP proxy sitting between one client and a server.
pub struct UdpProxy {
    client_addr: SocketAddr,
    server_local_addr: SocketAddr,
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl UdpProxy {
    /// Start proxying UDP between an ephemeral client-facing port and `server_addr`.
    pub fn start(server_addr: SocketAddr, config: ProxyConfig, seed: u64) -> Self {
        let client_facing = UdpSocket::bind("127.0.0.1:0").expect("bind client-facing UDP socket");
        let server_facing = UdpSocket::bind("127.0.0.1:0").expect("bind server-facing UDP socket");
        client_facing
            .set_read_timeout(Some(RECV_TIMEOUT))
            .expect("set client-facing read timeout");
        server_facing
            .set_read_timeout(Some(RECV_TIMEOUT))
            .expect("set server-facing read timeout");

        let client_addr = client_facing.local_addr().expect("client-facing addr");
        let server_local_addr = server_facing.local_addr().expect("server-facing addr");

        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            client_peer: Mutex::new(None),
            queue: Mutex::new(BinaryHeap::new()),
            wake: Condvar::new(),
        });

        let up_sock = client_facing.try_clone().expect("clone client socket");
        let up_shared = Arc::clone(&shared);
        let uplink_thread = thread::Builder::new()
            .name(format!("udp-proxy-up-{}", client_addr.port()))
            .spawn(move || {
                reader_loop(
                    up_sock,
                    Direction::ToServer,
                    config.uplink,
                    Rng::new(seed ^ UPLINK_SEED_SALT),
                    up_shared,
                );
            })
            .expect("spawn uplink reader thread");

        let down_sock = server_facing.try_clone().expect("clone server socket");
        let down_shared = Arc::clone(&shared);
        let downlink_thread = thread::Builder::new()
            .name(format!("udp-proxy-down-{}", client_addr.port()))
            .spawn(move || {
                reader_loop(
                    down_sock,
                    Direction::ToClient,
                    config.downlink,
                    Rng::new(seed ^ DOWNLINK_SEED_SALT),
                    down_shared,
                );
            })
            .expect("spawn downlink reader thread");

        let deliver_shared = Arc::clone(&shared);
        let deliver_thread = thread::Builder::new()
            .name(format!("udp-proxy-tx-{}", client_addr.port()))
            .spawn(move || {
                delivery_loop(client_facing, server_facing, server_addr, deliver_shared);
            })
            .expect("spawn delivery thread");

        Self {
            client_addr,
            server_local_addr,
            shared,
            threads: vec![uplink_thread, downlink_thread, deliver_thread],
        }
    }

    pub fn client_port(&self) -> u16 {
        self.client_addr.port()
    }

    pub fn client_addr(&self) -> SocketAddr {
        self.client_addr
    }
}

impl Drop for UdpProxy {
    fn drop(&mut self) {
        self.shared.stop.store(true, AtomicOrdering::Release);
        self.shared.wake.notify_all();
        if let Ok(waker) = UdpSocket::bind("127.0.0.1:0") {
            let _ = waker.send_to(&[0u8], self.client_addr);
            let _ = waker.send_to(&[0u8], self.server_local_addr);
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

fn reader_loop(
    socket: UdpSocket,
    direction: Direction,
    link: OneWayLink,
    mut rng: Rng,
    shared: Arc<Shared>,
) {
    let mut buf = vec![0u8; MAX_UDP_PAYLOAD];
    let mut seq = 0u64;
    let mut last_peer: Option<SocketAddr> = None;

    while !shared.stop.load(AtomicOrdering::Acquire) {
        let (len, src) = match socket.recv_from(&mut buf) {
            Ok(packet) => packet,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::WouldBlock
                        | ErrorKind::TimedOut
                        | ErrorKind::Interrupted
                        | ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(_) => break,
        };
        if shared.stop.load(AtomicOrdering::Acquire) {
            break;
        }
        let received_at = Instant::now();
        if direction == Direction::ToServer && last_peer != Some(src) {
            *shared.client_peer.lock().unwrap() = Some(src);
            last_peer = Some(src);
        }
        let Some(delay) = sample_delay(&mut rng, link) else {
            continue;
        };
        let packet = ScheduledPacket {
            deliver_at: received_at + delay,
            seq,
            direction,
            payload: buf[..len].to_vec(),
        };
        seq = seq.wrapping_add(1);
        let mut queue = shared.queue.lock().unwrap();
        queue.push(Reverse(packet));
        shared.dirty.store(true, AtomicOrdering::Release);
        drop(queue);
        shared.wake.notify_one();
    }
}

fn delivery_loop(
    client_facing: UdpSocket,
    server_facing: UdpSocket,
    server_addr: SocketAddr,
    shared: Arc<Shared>,
) {
    let mut ready = Vec::new();
    let mut queue = shared.queue.lock().unwrap();

    loop {
        if shared.stop.load(AtomicOrdering::Acquire) {
            break;
        }
        let now = Instant::now();
        while queue.peek().is_some_and(|top| top.0.deliver_at <= now) {
            ready.push(queue.pop().expect("non-empty heap").0);
        }
        if !ready.is_empty() {
            drop(queue);
            let client_peer = *shared.client_peer.lock().unwrap();
            for packet in ready.drain(..) {
                match packet.direction {
                    Direction::ToServer => {
                        let _ = server_facing.send_to(&packet.payload, server_addr);
                    }
                    Direction::ToClient => {
                        if let Some(peer) = client_peer {
                            let _ = client_facing.send_to(&packet.payload, peer);
                        }
                    }
                }
            }
            queue = shared.queue.lock().unwrap();
            continue;
        }
        let Some(next) = queue.peek().map(|top| top.0.deliver_at) else {
            queue = shared.wake.wait(queue).unwrap();
            continue;
        };
        let remaining = next.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            continue;
        }
        shared.dirty.store(false, AtomicOrdering::Release);
        if remaining > SPIN_MARGIN {
            let (guard, _) = shared
                .wake
                .wait_timeout(queue, remaining - SPIN_MARGIN)
                .unwrap();
            queue = guard;
        } else {
            drop(queue);
            while Instant::now() < next
                && !shared.dirty.load(AtomicOrdering::Acquire)
                && !shared.stop.load(AtomicOrdering::Acquire)
            {
                thread::yield_now();
            }
            queue = shared.queue.lock().unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_delay_is_deterministic_for_a_seed() {
        let link = OneWayLink::new(30, 10, 0.2);
        let run = |seed| {
            let mut rng = Rng::new(seed);
            (0..64)
                .map(|_| sample_delay(&mut rng, link))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(42), run(42));
        assert_ne!(run(42), run(43));
    }

    #[test]
    fn asymmetric_delay_and_loss_forward_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let proxy = UdpProxy::start(
            server.local_addr().unwrap(),
            ProxyConfig::asymmetric(OneWayLink::new(15, 0, 0.0), OneWayLink::new(35, 0, 0.0)),
            7,
        );
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        let t0 = Instant::now();
        client.send_to(b"ping", proxy.client_addr()).unwrap();
        let mut buf = [0u8; 32];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        let up = t0.elapsed();
        assert_eq!(&buf[..n], b"ping");
        assert!(up >= Duration::from_millis(12), "uplink too fast: {up:?}");

        let t1 = Instant::now();
        server.send_to(b"pong", from).unwrap();
        let (n, _) = client.recv_from(&mut buf).unwrap();
        let down = t1.elapsed();
        assert_eq!(&buf[..n], b"pong");
        assert!(
            down >= Duration::from_millis(30),
            "downlink too fast: {down:?}"
        );
    }

    #[test]
    fn full_loss_drops_packets() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(80)))
            .unwrap();
        let proxy = UdpProxy::start(
            server.local_addr().unwrap(),
            ProxyConfig::asymmetric(OneWayLink::new(0, 0, 1.0), OneWayLink::ZERO),
            99,
        );
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.send_to(b"drop", proxy.client_addr()).unwrap();
        let mut buf = [0u8; 16];
        let err = server.recv_from(&mut buf).unwrap_err();
        assert!(matches!(
            err.kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut
        ));
    }
}
