//! One UDP socket, one pq-boringtun `Tunn` per peer.
//!
//! The host serves every paired client from the same port, as a WireGuard
//! interface does; the client runs the same code with a single peer. Incoming
//! datagrams are routed to a peer the way pq-boringtun's own device layer does
//! it: data and responses by receiver index, a static-KEM initiation by
//! decrypting the initiator's identity with our ML-KEM key, and segmented
//! handshake pieces by the route their first segment established.
//!
//! Three things must not be broken here (each cost a debugging session once):
//! 1. `WriteManyToNetwork` is a SEGMENTED PQ handshake: every segment is its own
//!    datagram and segment 0 goes first.
//! 2. After `decapsulate` hands back something to send, it must be called again
//!    with an empty datagram until `Done`, or queued packets stall.
//! 3. Every datagram that authenticates updates the peer's address: that is
//!    roaming, and it is how a client that changes networks keeps its stream.
//!    A cookie reply authenticates nothing, in either direction, so it does not.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use boringtun::noise::handshake::{parse_pqs_handshake_anon, parse_pqs_segment0_anon};
use boringtun::noise::rate_limiter::RateLimiter;
use boringtun::noise::{Packet, Tunn, TunnResult};
use parking_lot::{Mutex, RwLock};
use socket2::{Domain, Protocol, Socket, Type};

use crate::identity::{Identity, PublicIdentity};

/// Path MTU the handshake is segmented for. 1280 is `PQS_MIN_PATH_MTU`: the
/// floor for static-KEM auth, and the IPv6 minimum, so it crosses any path.
pub const PATH_MTU: u16 = 1280;

/// WireGuard data overhead: type(4) + receiver(4) + counter(8) + tag(16).
pub const WG_OVERHEAD: usize = 32;

/// Largest inner packet that keeps the outer datagram inside `PATH_MTU` over
/// IPv6 (40) + UDP (8), the worst case the handshake math also assumes.
pub const MAX_INNER: usize = PATH_MTU as usize - 48 - WG_OVERHEAD;

const SCRATCH: usize = 65_535;
/// Datagrams per batched send. Measured on a Windows host (Realtek, 1 Gbit/s)
/// at 115 Mbit/s: 16 per call takes a quarter off the sender's CPU and
/// delivers frames as fast as one per call; a whole 64-datagram pacing group
/// in one call held the sender until it was all on the wire, and frames
/// reached the client a millisecond later.
const SEND_BATCH: usize = 16;
const SOCKET_BUFFER: usize = 8 << 20;
/// How long `recv` blocks before returning `Received::Timeout`.
pub const RECV_TIMEOUT: Duration = Duration::from_millis(100);
const KEEPALIVE_SECS: u16 = 25;
/// Handshake datagrams per second (`RateLimiter::reset_count` runs from
/// `tick`) that are answered before a sender must show a cookie: the value
/// pq-boringtun gives each peer's own limiter (`PEER_HANDSHAKE_RATE_LIMIT`).
/// A segmented static-KEM initiation is several datagrams, and a client sends
/// one a rekey, so a few clients never meet it.
const HANDSHAKE_RATE_LIMIT: u64 = 10;
/// pq-boringtun's `COOKIE_REPLY_SZ`.
const COOKIE_REPLY: usize = 64;
/// The first byte of a cookie reply: WireGuard's message type 3.
const COOKIE_REPLY_TYPE: u8 = 3;

thread_local! {
    static ENCAP: RefCell<Vec<u8>> = RefCell::new(vec![0u8; SCRATCH]);
    static WIRE: RefCell<Vec<u8>> = RefCell::new(vec![0u8; SCRATCH]);
}

#[derive(Debug)]
pub enum TransportError {
    Io(io::Error),
    NoAddress,
    WireGuard(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Io(e) => write!(f, "socket: {e}"),
            TransportError::NoAddress => write!(f, "peer address not known yet"),
            TransportError::WireGuard(e) => write!(f, "wireguard: {e}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<io::Error> for TransportError {
    fn from(e: io::Error) -> Self {
        TransportError::Io(e)
    }
}

/// A tunnel peer's index: the `Tunn` index, also the high 24 bits of every
/// receiver index it is addressed by.
pub type PeerId = u32;

pub struct Peer {
    id: PeerId,
    public: PublicIdentity,
    tunn: Mutex<Tunn>,
    addr: Mutex<Option<SocketAddr>>,
    /// Milliseconds since the endpoint's epoch of the last datagram that
    /// authenticated (any kind, keepalives included). 0 = never.
    last_rx_ms: AtomicU64,
    rx_datagrams: AtomicU64,
    tx_datagrams: AtomicU64,
    segmented_sends: AtomicUsize,
}

impl Peer {
    pub fn id(&self) -> PeerId {
        self.id
    }

    pub fn public(&self) -> &PublicIdentity {
        &self.public
    }

    pub fn addr(&self) -> Option<SocketAddr> {
        *self.addr.lock()
    }

    pub fn set_addr(&self, addr: SocketAddr) {
        *self.addr.lock() = Some(unmap(addr));
    }

    /// A session key exists. False briefly during every rekey, so it is not a
    /// liveness signal on its own; see `since_rx`.
    pub fn is_established(&self) -> bool {
        self.tunn.lock().stats().0.is_some()
    }

    /// Time since the current session key was installed.
    pub fn since_handshake(&self) -> Option<Duration> {
        self.tunn.lock().stats().0
    }

    /// pq-boringtun's own RTT estimate, from the last handshake.
    pub fn handshake_rtt_ms(&self) -> Option<u32> {
        self.tunn.lock().stats().4
    }

    pub fn rx_datagrams(&self) -> u64 {
        self.rx_datagrams.load(Ordering::Relaxed)
    }

    pub fn tx_datagrams(&self) -> u64 {
        self.tx_datagrams.load(Ordering::Relaxed)
    }

    /// How many handshake messages went out segmented. The segmented PQ
    /// handshake is what this project exists to exercise, and it failing is
    /// otherwise silent.
    pub fn segmented_sends(&self) -> usize {
        self.segmented_sends.load(Ordering::Relaxed)
    }
}

/// What one `recv` produced.
pub enum Received {
    /// An inner packet from `peer`, written to the caller's buffer.
    Data(Arc<Peer>, usize),
    /// A datagram that was not WireGuard (STUN, rendezvous), copied to the
    /// caller's buffer.
    Foreign(SocketAddr, usize),
    /// Handshake, keepalive, or a datagram that failed to authenticate.
    Control,
    /// Nothing arrived within `RECV_TIMEOUT`.
    Timeout,
}

enum Post {
    Nothing,
    Send(Vec<Vec<u8>>),
    Delivered(usize),
    Failed(String),
}

fn classify(result: TunnResult<'_>, deliver_into: Option<&mut [u8]>) -> Post {
    match result {
        TunnResult::Done => Post::Nothing,
        TunnResult::Err(e) => Post::Failed(format!("{e:?}")),
        TunnResult::WriteToNetwork(p) => Post::Send(vec![p.to_vec()]),
        TunnResult::WriteManyToNetwork(segments) => {
            Post::Send(segments.iter().map(|s| s.to_vec()).collect())
        }
        TunnResult::WriteToTunnelV4(p, _) | TunnResult::WriteToTunnelV6(p, _) => match deliver_into
        {
            Some(buf) => {
                let n = p.len().min(buf.len());
                buf[..n].copy_from_slice(&p[..n]);
                Post::Delivered(n)
            }
            None => Post::Nothing,
        },
    }
}

/// The tunnel state for one peer: pq-boringtun with static ML-KEM
/// authentication, handshakes segmented for `PATH_MTU`.
pub(crate) fn new_tunn(
    own: &Identity,
    peer: &PublicIdentity,
    index: u32,
    rate_limiter: Option<Arc<RateLimiter>>,
) -> Result<Tunn, TransportError> {
    let mut tunn = Tunn::new(
        own.x25519().clone(),
        x25519_dalek::PublicKey::from(peer.x25519),
        None,
        Some(KEEPALIVE_SECS),
        index,
        rate_limiter,
    );
    // Order matters: set_pq_static_auth refuses a path MTU below its floor.
    tunn.set_pq_path_mtu(PATH_MTU)
        .map_err(|e| TransportError::WireGuard(format!("set_pq_path_mtu: {e:?}")))?;
    tunn.set_pq_static_auth(own.mlkem().clone(), peer.mlkem_key())
        .map_err(|e| TransportError::WireGuard(format!("set_pq_static_auth: {e:?}")))?;
    Ok(tunn)
}

/// `::ffff:a.b.c.d` -> `a.b.c.d`, so addresses compare and display as users
/// expect on a dual-stack socket.
fn unmap(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => addr,
        },
        v4 => v4,
    }
}

pub struct Endpoint {
    socket: UdpSocket,
    /// Batched sends on `socket` (see [`Endpoint::send_batch`]).
    batch: quinn_udp::UdpSocketState,
    /// A batched send failed where single ones then worked: batch no more.
    batch_off: AtomicBool,
    /// At most this many datagrams per call: `SEND_BATCH`, or
    /// HELIO_SEND_BATCH=N (0 or 1: one per call).
    batch_cap: usize,
    /// Batched receives (macOS; HELIO_RECV_BATCH=N datagrams a call, 0: off).
    #[cfg(target_os = "macos")]
    inbox: Option<Mutex<Inbox>>,
    dual_stack: bool,
    identity: Arc<Identity>,
    peers: RwLock<HashMap<PeerId, Arc<Peer>>>,
    by_key: RwLock<HashMap<[u8; 32], PeerId>>,
    seg_routes: Mutex<HashMap<(SocketAddr, u32), (PeerId, Instant)>>,
    /// The check every first handshake datagram passes before its sender is
    /// looked up: mac1, and under load a cookie (see [`Endpoint::admit`]).
    /// Shared with every peer's `Tunn` so cookies issued by `admit` and
    /// validated inside `decapsulate` use the same secret key.
    handshake_gate: Arc<RateLimiter>,
    epoch: Instant,
    test_loss: Option<TestLoss>,
}

/// Received datagrams dropped on purpose, for tests without a network
/// impairment tool: `HELIO_TEST_WIRE_LOSS=N[:B]` drops N% of all tunnel
/// datagrams in bursts of B; `HELIO_TEST_HANDSHAKE_LOSS=N` drops N% of
/// handshake datagrams only (rekeys under loss); `HELIO_TEST_BLACKOUT=S:D`
/// sends and receives nothing from S seconds after the endpoint opened, for
/// D seconds (a dropped connection).
struct TestLoss {
    wire: (u32, u32),
    handshake: u32,
    rng: AtomicU32,
    burst: AtomicU32,
    blackout: Option<(Duration, Duration)>,
}

impl TestLoss {
    fn from_env() -> Option<TestLoss> {
        let wire = std::env::var("HELIO_TEST_WIRE_LOSS").ok().and_then(|v| {
            let (p, b) = v.split_once(':').unwrap_or((&v, "1"));
            Some((p.parse().ok()?, b.parse::<u32>().ok()?.max(1)))
        });
        let handshake = std::env::var("HELIO_TEST_HANDSHAKE_LOSS")
            .ok()
            .and_then(|v| v.parse().ok());
        let blackout = std::env::var("HELIO_TEST_BLACKOUT").ok().and_then(|v| {
            let (s, d) = v.split_once(':')?;
            Some((
                Duration::from_secs_f64(s.parse().ok()?),
                Duration::from_secs_f64(d.parse().ok()?),
            ))
        });
        if wire.is_none() && handshake.is_none() && blackout.is_none() {
            return None;
        }
        tracing::warn!(
            ?wire,
            ?handshake,
            ?blackout,
            "dropping datagrams on purpose (test)"
        );
        Some(TestLoss {
            wire: wire.unwrap_or((0, 1)),
            handshake: handshake.unwrap_or(0),
            rng: AtomicU32::new(0x9E37_79B9),
            burst: AtomicU32::new(0),
            blackout,
        })
    }

    fn dark(&self, since_open: Duration) -> bool {
        self.blackout
            .is_some_and(|(start, len)| since_open >= start && since_open < start + len)
    }

    /// Per 10 000.
    fn roll(&self) -> u32 {
        let mut x = self.rng.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng.store(x, Ordering::Relaxed);
        x % 10_000
    }

    fn drops(&self, datagram: &[u8]) -> bool {
        if datagram[0] != 4 && self.roll() < self.handshake * 100 {
            return true;
        }
        let (pct, burst) = self.wire;
        if pct == 0 {
            return false;
        }
        let left = self.burst.load(Ordering::Relaxed);
        if left > 0 {
            self.burst.store(left - 1, Ordering::Relaxed);
            return true;
        }
        if self.roll() < pct * 100 / burst {
            self.burst.store(burst - 1, Ordering::Relaxed);
            return true;
        }
        false
    }
}

impl Endpoint {
    /// Bind `port` on every address (IPv6 and IPv4). Port 0 picks one.
    pub fn bind(identity: Arc<Identity>, port: u16) -> io::Result<Endpoint> {
        let (socket, dual_stack) = match bind_dual_stack(port) {
            Ok(s) => (s, true),
            Err(_) => {
                let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
                s.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port).into())?;
                (s, false)
            }
        };
        let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
        let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
        let batch = batch_state(&socket)?;
        socket.set_read_timeout(Some(RECV_TIMEOUT))?;
        Ok(Endpoint {
            socket: socket.into(),
            batch,
            batch_off: AtomicBool::new(false),
            batch_cap: std::env::var("HELIO_SEND_BATCH")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(SEND_BATCH)
                .max(1),
            #[cfg(target_os = "macos")]
            inbox: recv_batch().map(|n| Mutex::new(Inbox::new(n))),
            dual_stack,
            identity: identity.clone(),
            peers: RwLock::new(HashMap::new()),
            by_key: RwLock::new(HashMap::new()),
            seg_routes: Mutex::new(HashMap::new()),
            handshake_gate: Arc::new(RateLimiter::new(
                &identity.x25519_public(),
                HANDSHAKE_RATE_LIMIT,
            )),
            epoch: Instant::now(),
            test_loss: TestLoss::from_env(),
        })
    }

    /// Mark what this socket sends for the network's priority queues, as
    /// Moonlight does: `interactive` for a client (its input and control;
    /// Wi-Fi's voice queue), else video (a host's stream; the video queue).
    /// macOS only for now (Windows needs qWAVE or a system QoS policy).
    /// HELIO_SERVICE_CLASS=0 leaves traffic unmarked (diagnostics).
    pub fn set_service_class(&self, interactive: bool) {
        if std::env::var("HELIO_SERVICE_CLASS").is_ok_and(|v| v == "0") {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // <sys/socket.h>: SO_NET_SERVICE_TYPE, NET_SERVICE_TYPE_VI / _VO.
            const SO_NET_SERVICE_TYPE: libc::c_int = 0x1116;
            let class: libc::c_int = if interactive { 4 } else { 3 };
            // SAFETY: a valid socket and a c_int option value.
            let rc = unsafe {
                libc::setsockopt(
                    self.socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    SO_NET_SERVICE_TYPE,
                    &class as *const libc::c_int as *const libc::c_void,
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
            if rc != 0 {
                tracing::debug!(error = %io::Error::last_os_error(), "network service class not set");
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = interactive;
    }

    /// How long `recv` blocks when nothing arrives (default `RECV_TIMEOUT`).
    pub fn set_recv_timeout(&self, timeout: Duration) -> io::Result<()> {
        self.socket.set_read_timeout(Some(timeout))
    }

    /// Put the underlying UDP socket into or out of non-blocking mode (for
    /// callers multiplexing `recv` with `mio::Poll`).
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.socket.set_nonblocking(nonblocking)
    }

    /// Clone the underlying UDP socket handle so a caller can register it with
    /// `mio::Poll` alongside a `mio::Waker`.
    pub fn try_clone_socket(&self) -> io::Result<UdpSocket> {
        self.socket.try_clone()
    }

    pub fn local_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    pub fn identity(&self) -> &Arc<Identity> {
        &self.identity
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64 + 1
    }

    /// Time since `peer` last sent anything that authenticated.
    pub fn since_rx(&self, peer: &Peer) -> Option<Duration> {
        match peer.last_rx_ms.load(Ordering::Relaxed) {
            0 => None,
            ms => Some(Duration::from_millis(self.now_ms().saturating_sub(ms))),
        }
    }

    /// Add a peer, or return the existing one with the same key.
    pub fn add_peer(
        &self,
        public: PublicIdentity,
        addr: Option<SocketAddr>,
    ) -> Result<Arc<Peer>, TransportError> {
        if let Some(existing) = self.peer_by_key(&public.x25519) {
            if let Some(a) = addr {
                existing.set_addr(a);
            }
            return Ok(existing);
        }
        let id = {
            let peers = self.peers.read();
            loop {
                let candidate =
                    (rand_core::RngCore::next_u32(&mut rand_core::OsRng) & 0x00FF_FFFF).max(1);
                if !peers.contains_key(&candidate) {
                    break candidate;
                }
            }
        };
        let tunn = new_tunn(
            &self.identity,
            &public,
            id,
            Some(Arc::clone(&self.handshake_gate)),
        )?;
        let peer = Arc::new(Peer {
            id,
            public: public.clone(),
            tunn: Mutex::new(tunn),
            addr: Mutex::new(addr.map(unmap)),
            last_rx_ms: AtomicU64::new(0),
            rx_datagrams: AtomicU64::new(0),
            tx_datagrams: AtomicU64::new(0),
            segmented_sends: AtomicUsize::new(0),
        });
        self.peers.write().insert(id, peer.clone());
        self.by_key.write().insert(public.x25519, id);
        Ok(peer)
    }

    pub fn remove_peer(&self, key: &[u8; 32]) -> Option<Arc<Peer>> {
        let id = self.by_key.write().remove(key)?;
        self.peers.write().remove(&id)
    }

    pub fn peer_by_key(&self, key: &[u8; 32]) -> Option<Arc<Peer>> {
        let id = *self.by_key.read().get(key)?;
        self.peers.read().get(&id).cloned()
    }

    pub fn peer(&self, id: PeerId) -> Option<Arc<Peer>> {
        self.peers.read().get(&id).cloned()
    }

    pub fn peers(&self) -> Vec<Arc<Peer>> {
        self.peers.read().values().cloned().collect()
    }

    fn wire_addr(&self, addr: SocketAddr) -> SocketAddr {
        match (self.dual_stack, addr) {
            (true, SocketAddr::V4(v4)) => {
                SocketAddr::V6(SocketAddrV6::new(v4.ip().to_ipv6_mapped(), v4.port(), 0, 0))
            }
            _ => addr,
        }
    }

    /// Send a raw datagram, bypassing the tunnel (NAT traversal probes).
    pub fn send_raw(&self, bytes: &[u8], to: SocketAddr) -> io::Result<()> {
        if self.dark() {
            return Ok(());
        }
        self.socket.send_to(bytes, self.wire_addr(to)).map(|_| ())
    }

    /// In a test blackout: nothing goes out or comes in.
    fn dark(&self) -> bool {
        self.test_loss
            .as_ref()
            .is_some_and(|t| t.dark(self.epoch.elapsed()))
    }

    fn transmit(
        &self,
        peer: &Peer,
        packets: &[Vec<u8>],
        to: SocketAddr,
    ) -> Result<(), TransportError> {
        if packets.len() > 1 {
            peer.segmented_sends.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(
                segments = packets.len(),
                "sending segmented PQ handshake message"
            );
        }
        let to = self.wire_addr(to);
        if self.dark() {
            return Ok(());
        }
        for p in packets {
            self.socket.send_to(p, to)?;
            peer.tx_datagrams.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Encrypt and send one inner packet.
    pub fn send(&self, peer: &Peer, inner: &[u8]) -> Result<(), TransportError> {
        let to = peer.addr().ok_or(TransportError::NoAddress)?;
        let post = ENCAP.with(|s| {
            classify(
                peer.tunn.lock().encapsulate(inner, &mut s.borrow_mut()),
                None,
            )
        });
        match post {
            Post::Send(p) => self.transmit(peer, &p, to),
            Post::Failed(e) => Err(TransportError::WireGuard(e)),
            _ => Ok(()),
        }
    }

    /// Encrypt one inner packet and send it to `to` rather than the peer's
    /// current address: a probe of another path. If the peer answers there,
    /// roaming moves the session onto it.
    pub fn send_via(
        &self,
        peer: &Peer,
        inner: &[u8],
        to: SocketAddr,
    ) -> Result<(), TransportError> {
        let post = ENCAP.with(|s| {
            classify(
                peer.tunn.lock().encapsulate(inner, &mut s.borrow_mut()),
                None,
            )
        });
        match post {
            Post::Send(p) => self.transmit(peer, &p, to),
            Post::Failed(e) => Err(TransportError::WireGuard(e)),
            _ => Ok(()),
        }
    }

    /// How many datagrams one system call may carry (1: no batching here).
    pub fn batch_segments(&self) -> usize {
        if self.batch_off.load(Ordering::Relaxed) {
            1
        } else {
            self.batch.max_gso_segments().clamp(1, self.batch_cap)
        }
    }

    /// Encrypt a batch under one lock, then send it with the lock released, so
    /// a keyframe's hundreds of sends never hold up the receive thread's
    /// decryption of input for the same peer. The datagrams are encrypted end
    /// to end into `out` (reused scratch) and go out in runs of equal size,
    /// each run in one system call where the OS can: UDP segmentation offload
    /// on Linux and Windows, `sendmsg_x` on macOS.
    pub fn send_batch<'a>(
        &self,
        peer: &Peer,
        inner: impl Iterator<Item = &'a [u8]>,
        out: &mut WireBatch,
    ) -> Result<(), TransportError> {
        let to = peer.addr().ok_or(TransportError::NoAddress)?;
        out.lens.clear();
        let mut at = 0;
        {
            let mut tunn = peer.tunn.lock();
            if tunn.time_since_last_handshake().is_none() {
                // No session: boringtun queues each packet and starts a
                // handshake, which is not a data datagram's size.
                drop(tunn);
                for packet in inner {
                    self.send(peer, packet)?;
                }
                return Ok(());
            }
            for packet in inner {
                let end = at + packet.len() + WG_OVERHEAD;
                if out.bytes.len() < end {
                    out.bytes.resize(end.max(2 * out.bytes.len()), 0);
                }
                match tunn.encapsulate(packet, &mut out.bytes[at..end]) {
                    TunnResult::WriteToNetwork(bytes) => {
                        out.lens.push(bytes.len());
                        at += bytes.len();
                    }
                    TunnResult::Err(e) => return Err(TransportError::WireGuard(format!("{e:?}"))),
                    _ => {}
                }
            }
        }
        if self.dark() {
            return Ok(());
        }
        let to = self.wire_addr(to);
        let max = self.batch_segments();
        let mut result = Ok(());
        let (mut i, mut start) = (0, 0);
        while i < out.lens.len() {
            // A run: datagrams of one size, the last of them possibly shorter.
            let size = out.lens[i];
            let mut j = i + 1;
            let mut end = start + size;
            while j < out.lens.len() && j - i < max && out.lens[j] <= size {
                end += out.lens[j];
                j += 1;
                if out.lens[j - 1] < size {
                    break;
                }
            }
            match self.send_run(&out.bytes[start..end], size, to) {
                // Keep going: one refused datagram is FEC's problem, a whole
                // abandoned frame is not.
                Err(e) => result = Err(TransportError::Io(e)),
                Ok(()) => {
                    peer.tx_datagrams
                        .fetch_add((j - i) as u64, Ordering::Relaxed);
                }
            }
            i = j;
            start = end;
        }
        result
    }

    /// Send `bytes`, datagrams of `size` bytes end to end (the last may be
    /// shorter), to `to`.
    fn send_run(&self, bytes: &[u8], size: usize, to: SocketAddr) -> io::Result<()> {
        if bytes.len() <= size {
            return self.socket.send_to(bytes, to).map(|_| ());
        }
        let transmit = quinn_udp::Transmit {
            destination: to,
            ecn: None,
            contents: bytes,
            segment_size: Some(size),
            src_ip: None,
        };
        let Err(e) = self.batch.try_send((&self.socket).into(), &transmit) else {
            return Ok(());
        };
        // One at a time instead. If that works, batching is what failed (a
        // NIC without segmentation offload, say): stop batching.
        for datagram in bytes.chunks(size) {
            self.socket.send_to(datagram, to)?;
        }
        if !self.batch_off.swap(true, Ordering::Relaxed) {
            tracing::warn!(error = %e, "batched send failed; sending one datagram per call \
                from now on");
        }
        Ok(())
    }

    /// Start a handshake now (client side, once the host's address is known).
    /// Without this the first handshake waits for the 25 s keepalive.
    pub fn initiate(&self, peer: &Peer) -> Result<(), TransportError> {
        let to = peer.addr().ok_or(TransportError::NoAddress)?;
        let packets = self.initiation(peer)?;
        self.transmit(peer, &packets, to)
    }

    /// A fresh handshake initiation for `peer`, as the datagrams to send.
    /// Sending the same initiation along several paths races them: the host
    /// answers the first copy it receives (a duplicate fails its replay
    /// check), and the answer's source becomes the peer's address.
    pub fn initiation(&self, peer: &Peer) -> Result<Vec<Vec<u8>>, TransportError> {
        self.initiation_with(peer, false)
    }

    /// A new initiation even while one is in flight. WireGuard retries a
    /// handshake only after REKEY_TIMEOUT (5 s), and only to the peer's one
    /// address: a client racing several paths, whose first initiation was
    /// lost (or met a busy host), re-races sooner with this.
    pub fn fresh_initiation(&self, peer: &Peer) -> Result<Vec<Vec<u8>>, TransportError> {
        self.initiation_with(peer, true)
    }

    fn initiation_with(&self, peer: &Peer, force: bool) -> Result<Vec<Vec<u8>>, TransportError> {
        let post = ENCAP.with(|s| {
            classify(
                peer.tunn
                    .lock()
                    .format_handshake_initiation(&mut s.borrow_mut(), force),
                None,
            )
        });
        match post {
            Post::Send(p) => Ok(p),
            Post::Failed(e) => Err(TransportError::WireGuard(e)),
            _ => Ok(Vec::new()),
        }
    }

    /// Send datagrams from [`Endpoint::initiation`] to `to`.
    pub fn send_initiation(
        &self,
        peer: &Peer,
        packets: &[Vec<u8>],
        to: SocketAddr,
    ) -> Result<(), TransportError> {
        self.transmit(peer, packets, to)
    }

    /// Pump every peer's timers: rekey, keepalive, handshake retry. Call at
    /// least every 250 ms.
    pub fn tick(&self) {
        self.handshake_gate.reset_count();
        for peer in self.peers() {
            let Some(to) = peer.addr() else { continue };
            let post =
                ENCAP.with(|s| classify(peer.tunn.lock().update_timers(&mut s.borrow_mut()), None));
            match post {
                Post::Send(p) => {
                    let _ = self.transmit(&peer, &p, to);
                }
                Post::Failed(e) => tracing::debug!(peer = peer.id, error = %e, "timer"),
                _ => {}
            }
        }
    }

    /// Whether a datagram that starts a handshake may cost the ML-KEM-768
    /// decapsulation that finding its sender takes (22 to 32 us in a release
    /// build, 1.6 us for the check here; see the commit that added it): it
    /// must carry the mac1 only someone who knows this host's public key can
    /// make, and past `HANDSHAKE_RATE_LIMIT` a second also a cookie, which
    /// proves the sender's address (WireGuard's design, whitepaper §5.3).
    /// The peer's own tunnel checks again in `decapsulate`, as pq-boringtun's
    /// device does after its own gate (`device/mod.rs`). A sender asked for a
    /// cookie is sent one here; the datagram is dropped.
    fn admit(&self, datagram: &[u8], src: SocketAddr) -> bool {
        let mut reply = [0u8; COOKIE_REPLY];
        match self
            .handshake_gate
            .verify_packet(Some(src.ip()), datagram, &mut reply)
        {
            Ok(_) => true,
            Err(TunnResult::WriteToNetwork(cookie)) => {
                if !self.dark() {
                    let _ = self.socket.send_to(cookie, self.wire_addr(src));
                }
                false
            }
            Err(_) => false,
        }
    }

    /// Resolve the peer for an incoming WireGuard datagram. When `datagram` is
    /// segment 0 of an init-direction segmented handshake, also returns its
    /// `hs_id` so [`Endpoint::receive`] records the segment route only after
    /// `decapsulate` authenticates the timestamp and segment tag.
    fn route(&self, datagram: &[u8], src: SocketAddr) -> Option<(Arc<Peer>, Option<u32>)> {
        let by_index = |idx: u32| self.peer(idx >> 8).map(|peer| (peer, None));
        let own_public = self.identity.x25519_public();
        match Tunn::parse_incoming_packet(datagram).ok()? {
            Packet::PacketData(p) => by_index(p.receiver_idx),
            Packet::HandshakeResponse(p) => by_index(p.receiver_idx),
            Packet::PacketCookieReply(p) => by_index(p.receiver_idx),
            Packet::PqHandshakeResponse(p) => by_index(p.receiver_idx),
            Packet::PqsHandshakeResponse(p) => by_index(p.receiver_idx),
            Packet::PqsHandshakeInit(ref p) => {
                if !self.admit(datagram, src) {
                    return None;
                }
                let hh = parse_pqs_handshake_anon(self.identity.mlkem(), &own_public, p).ok()?;
                self.peer_by_key(&hh.peer_static_public)
                    .map(|peer| (peer, None))
            }
            Packet::PqSegment(p) => {
                if p.seg_idx == 0 {
                    if !self.admit(datagram, src) {
                        return None;
                    }
                    if let Ok(hh) =
                        parse_pqs_segment0_anon(self.identity.mlkem(), &own_public, p.chunk)
                    {
                        return self
                            .peer_by_key(&hh.peer_static_public)
                            .map(|peer| (peer, Some(p.hs_id)));
                    }
                    return by_index(p.hs_id);
                }
                let id = self
                    .seg_routes
                    .lock()
                    .get(&(src, p.hs_id))
                    .map(|(id, _)| *id);
                match id {
                    Some(id) => self.peer(id).map(|peer| (peer, None)),
                    None => by_index(p.hs_id),
                }
            }
            // Every peer here uses static-KEM auth; a classical or phase-1
            // initiation is from something that is not one of ours.
            Packet::HandshakeInit(_) | Packet::PqHandshakeInit(_) => None,
        }
    }

    /// Receive one datagram, blocking up to `RECV_TIMEOUT`. Call from one
    /// thread only.
    pub fn recv(&self, out: &mut [u8]) -> io::Result<Received> {
        #[cfg(target_os = "macos")]
        if let Some(inbox) = &self.inbox {
            let mut inbox = inbox.lock();
            if inbox.next == inbox.count {
                if let Some(nothing) = inbox.fill(&self.batch, &self.socket)? {
                    return Ok(nothing);
                }
            }
            let (datagram, src) = inbox.take();
            return self.receive(datagram, src, out);
        }
        WIRE.with(|w| {
            let mut wire = w.borrow_mut();
            let (n, src) = match self.socket.recv_from(&mut wire[..]) {
                Ok(v) => v,
                Err(e) => return nothing_received(e),
            };
            self.receive(&wire[..n], src, out)
        })
    }

    /// One received datagram: authenticate and decrypt it, answer it (a
    /// handshake), or pass it on as it is (not WireGuard).
    fn receive(&self, datagram: &[u8], src: SocketAddr, out: &mut [u8]) -> io::Result<Received> {
        let src = unmap(src);
        let n = datagram.len();
        let is_wireguard = n >= 4 && (1..=9).contains(&datagram[0]) && datagram[1..4] == [0, 0, 0];
        if !is_wireguard {
            let len = n.min(out.len());
            out[..len].copy_from_slice(&datagram[..len]);
            return Ok(Received::Foreign(src, len));
        }
        if self.dark() || self.test_loss.as_ref().is_some_and(|t| t.drops(datagram)) {
            return Ok(Received::Control);
        }

        let Some((peer, init_seg0_hs_id)) = self.route(datagram, src) else {
            return Ok(Received::Control);
        };
        let post = if out.len() >= SCRATCH {
            // Straight into the caller's buffer: boringtun decrypts a data
            // packet to its front (and anything it answers with fits too).
            match peer.tunn.lock().decapsulate(Some(src.ip()), datagram, out) {
                TunnResult::WriteToTunnelV4(p, _) | TunnResult::WriteToTunnelV6(p, _) => {
                    Post::Delivered(p.len())
                }
                other => classify(other, None),
            }
        } else {
            ENCAP.with(|s| {
                classify(
                    peer.tunn
                        .lock()
                        .decapsulate(Some(src.ip()), datagram, &mut s.borrow_mut()),
                    Some(out),
                )
            })
        };
        if let Post::Failed(e) = &post {
            tracing::trace!(peer = peer.id, %src, error = %e, "datagram did not authenticate");
            return Ok(Received::Control);
        }
        // A cookie reply proves no key: a peer's rate limiter answers anyone
        // who can make a mac1, and a mac1 takes only the public key.
        let cookie = datagram[0] == COOKIE_REPLY_TYPE
            || matches!(&post, Post::Send(p)
                if p.first().and_then(|d| d.first()) == Some(&COOKIE_REPLY_TYPE));
        if cookie {
            if let Post::Send(p) = &post {
                let _ = self.transmit(&peer, p, src);
            }
            return Ok(Received::Control);
        }
        // Authenticated: roaming, liveness and segment routing. A segment that
        // is only buffered counts: pq-boringtun authenticates before it buffers
        // (the first by its prefix and timestamp, the rest by a tag keyed from
        // it), so a peer can move before its handshake ends, and a replay or
        // forgery can neither move it nor populate `seg_routes`.
        if let Some(hs_id) = init_seg0_hs_id {
            let mut routes = self.seg_routes.lock();
            routes.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(10));
            routes.insert((src, hs_id), (peer.id, Instant::now()));
        }
        peer.set_addr(src);
        peer.last_rx_ms.store(self.now_ms(), Ordering::Relaxed);
        peer.rx_datagrams.fetch_add(1, Ordering::Relaxed);
        match post {
            Post::Delivered(len) => Ok(Received::Data(peer, len)),
            Post::Send(p) => {
                let _ = self.transmit(&peer, &p, src);
                self.drain(&peer, src);
                Ok(Received::Control)
            }
            _ => Ok(Received::Control),
        }
    }

    fn drain(&self, peer: &Peer, to: SocketAddr) {
        loop {
            let post = ENCAP.with(|s| {
                let mut scratch = s.borrow_mut();
                match peer.tunn.lock().decapsulate(None, &[], &mut scratch) {
                    TunnResult::Done => None,
                    other => Some(classify(other, None)),
                }
            });
            match post {
                None | Some(Post::Failed(_)) => break,
                Some(Post::Send(p)) => {
                    let _ = self.transmit(peer, &p, to);
                }
                Some(_) => {}
            }
        }
    }
}

/// Scratch for [`Endpoint::send_batch`]: a batch's datagrams, encrypted end
/// to end. Keep one per sending thread; it grows to the largest batch.
#[derive(Default)]
pub struct WireBatch {
    bytes: Vec<u8>,
    lens: Vec<usize>,
}

impl WireBatch {
    pub fn new() -> WireBatch {
        WireBatch::default()
    }
}

/// A receive that returned no datagram: what to tell the caller.
fn nothing_received(e: io::Error) -> io::Result<Received> {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Ok(Received::Timeout),
        // Windows reports an ICMP port-unreachable for an earlier send as an
        // error on the NEXT recv. It says nothing about this one.
        io::ErrorKind::ConnectionReset => Ok(Received::Control),
        _ => Err(e),
    }
}

/// Datagrams read at once and handed out one per `recv` (macOS: recvmsg_x
/// takes every datagram queued, up to its batch, in one system call; it
/// blocks, as recv_from does, only while there are none).
#[cfg(target_os = "macos")]
struct Inbox {
    buf: Vec<u8>,
    meta: Vec<quinn_udp::RecvMeta>,
    next: usize,
    count: usize,
}

/// Room for any datagram a peer sends (the tunnel's are at most `PATH_MTU`).
#[cfg(target_os = "macos")]
const INBOX_SLOT: usize = 4096;

/// Datagrams one receive call may take (None: one per recv_from).
#[cfg(target_os = "macos")]
fn recv_batch() -> Option<usize> {
    let n = match std::env::var("HELIO_RECV_BATCH") {
        Ok(v) => v.parse().unwrap_or(RECV_BATCH),
        Err(_) => RECV_BATCH,
    };
    (n > 1).then_some(n.min(quinn_udp::BATCH_SIZE))
}

#[cfg(target_os = "macos")]
const RECV_BATCH: usize = quinn_udp::BATCH_SIZE;

#[cfg(target_os = "macos")]
impl Inbox {
    fn new(n: usize) -> Inbox {
        Inbox {
            buf: vec![0; n * INBOX_SLOT],
            meta: vec![quinn_udp::RecvMeta::default(); n],
            next: 0,
            count: 0,
        }
    }

    /// Read what is queued (waiting for the first up to the socket's
    /// timeout). Some(result) when there was nothing.
    fn fill(
        &mut self,
        state: &quinn_udp::UdpSocketState,
        socket: &UdpSocket,
    ) -> io::Result<Option<Received>> {
        self.next = 0;
        self.count = 0;
        let n = self.meta.len();
        let mut chunks = self.buf.chunks_mut(INBOX_SLOT);
        let mut bufs: [std::io::IoSliceMut<'_>; quinn_udp::BATCH_SIZE] =
            std::array::from_fn(|_| std::io::IoSliceMut::new(chunks.next().unwrap_or_default()));
        match state.recv(socket.into(), &mut bufs[..n], &mut self.meta) {
            Ok(n) => {
                self.count = n;
                Ok(None)
            }
            Err(e) => nothing_received(e).map(Some),
        }
    }

    fn take(&mut self) -> (&[u8], SocketAddr) {
        let i = self.next;
        self.next += 1;
        let m = &self.meta[i];
        let len = m.len.min(INBOX_SLOT);
        (&self.buf[i * INBOX_SLOT..i * INBOX_SLOT + len], m.addr)
    }
}

/// Batched sends on `socket`, which stays blocking: `recv` waits on it with a
/// timeout, one datagram at a time.
fn batch_state(socket: &Socket) -> io::Result<quinn_udp::UdpSocketState> {
    let state = quinn_udp::UdpSocketState::new(socket.into())?;
    #[cfg(target_os = "macos")]
    // SAFETY: sendmsg_x has been in macOS since 10.11 (this builds for 14 and
    // later), and quinn-udp falls back to sendmsg if the symbol is missing.
    unsafe {
        state.set_apple_fast_path();
    }
    // Received datagrams are read one per recv; quinn-udp's coalescing of
    // them (GRO) would hand several over as one.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let off: libc::c_int = 0;
        // SAFETY: a valid socket and a c_int option value.
        unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_UDP,
                libc::UDP_GRO,
                &off as *const libc::c_int as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    socket.set_nonblocking(false)?;
    Ok(state)
}

fn bind_dual_stack(port: u16) -> io::Result<Socket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(false)?;
    s.bind(&SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port).into())?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first datagram of a client's initiation to `host`: segment 0 of
    /// the segmented type-8 handshake, the one whose routing needs the
    /// host's ML-KEM decapsulation.
    fn first_initiation_datagram(host: &Endpoint, client: &Identity) -> Vec<u8> {
        let mut tunn = new_tunn(client, host.identity().public(), 1, None).unwrap();
        let mut scratch = vec![0u8; SCRATCH];
        match tunn.format_handshake_initiation(&mut scratch, false) {
            TunnResult::WriteToNetwork(p) => p.to_vec(),
            TunnResult::WriteManyToNetwork(s) => s.iter().next().unwrap().to_vec(),
            _ => panic!("no initiation"),
        }
    }

    fn host_with(client: &Identity) -> Endpoint {
        let host = Endpoint::bind(Arc::new(Identity::generate()), 0).unwrap();
        host.add_peer(client.public().clone(), None).unwrap();
        host
    }

    const SRC: &str = "192.0.2.9:40000";

    #[test]
    fn an_initiation_is_routed_to_its_peer() {
        let client = Identity::generate();
        let host = host_with(&client);
        let datagram = first_initiation_datagram(&host, &client);
        assert!(host.route(&datagram, SRC.parse().unwrap()).is_some());
    }

    #[test]
    fn an_initiation_without_a_valid_mac1_is_dropped_before_the_kem() {
        let client = Identity::generate();
        let host = host_with(&client);
        let mut datagram = first_initiation_datagram(&host, &client);
        let mac1 = datagram.len() - 32;
        datagram[mac1] ^= 1;
        assert!(host.route(&datagram, SRC.parse().unwrap()).is_none());
    }

    #[test]
    fn initiations_past_the_rate_limit_need_a_cookie_before_the_kem() {
        let client = Identity::generate();
        let host = host_with(&client);
        let datagram = first_initiation_datagram(&host, &client);
        let src: SocketAddr = SRC.parse().unwrap();
        let routed = (0..HANDSHAKE_RATE_LIMIT * 3)
            .filter(|_| host.route(&datagram, src).is_some())
            .count();
        assert_eq!(
            routed as u64, HANDSHAKE_RATE_LIMIT,
            "then it wants a cookie"
        );
    }

    /// What someone who is not the peer can send with the host's public key
    /// alone: a stranger's own initiation under the peer's index, its second
    /// segment, which `route` takes to the peer without the KEM.
    fn stranger_segment(host: &Endpoint, peer: PeerId) -> Vec<u8> {
        let stranger = Identity::generate();
        let mut tunn = new_tunn(&stranger, host.identity().public(), peer, None).unwrap();
        let mut scratch = vec![0u8; SCRATCH];
        match tunn.format_handshake_initiation(&mut scratch, false) {
            TunnResult::WriteManyToNetwork(s) => s.iter().nth(1).unwrap().to_vec(),
            _ => panic!("no segmented initiation"),
        }
    }

    #[test]
    fn a_cookie_reply_neither_moves_a_peer_nor_says_it_is_alive() {
        let client = Identity::generate();
        let host = host_with(&client);
        let peer = host.peers().remove(0);
        let real: SocketAddr = "127.0.0.1:9".parse().unwrap();
        peer.set_addr(real);
        let datagram = stranger_segment(&host, peer.id());
        let stranger: SocketAddr = "127.0.0.1:7".parse().unwrap();
        let mut out = vec![0u8; SCRATCH];
        // Well past the peer's rate limit, where its tunnel answers with a
        // cookie instead of an error.
        for _ in 0..40 {
            host.receive(&datagram, stranger, &mut out).unwrap();
        }
        assert!(peer.tx_datagrams() > 0, "it was answered with a cookie");
        assert_eq!(peer.addr(), Some(real));
        assert_eq!(peer.rx_datagrams(), 0);
        assert_eq!(host.since_rx(&peer), None);
    }

    #[test]
    fn a_cookie_reply_that_arrives_neither_moves_a_peer_nor_says_it_is_alive() {
        let client = Arc::new(Identity::generate());
        let host = host_with(&client);
        let host_peer = host.peers().remove(0);
        let endpoint = Endpoint::bind(client.clone(), 0).unwrap();
        endpoint
            .add_peer(host.identity().public().clone(), None)
            .unwrap();
        let peer = endpoint.peers().remove(0);
        let real: SocketAddr = "127.0.0.1:9".parse().unwrap();
        peer.set_addr(real);

        // The client's own initiation, and the host's tunnel past its rate
        // limit: the replies are genuine, for what the client last sent.
        let mut scratch = vec![0u8; SCRATCH];
        let segments: Vec<Vec<u8>> = match peer
            .tunn
            .lock()
            .format_handshake_initiation(&mut scratch, true)
        {
            TunnResult::WriteManyToNetwork(s) => s.iter().map(<[u8]>::to_vec).collect(),
            _ => panic!("no segmented initiation"),
        };
        let mut replies = Vec::new();
        for _ in 0..40 {
            for segment in &segments {
                let mut tunn = host_peer.tunn.lock();
                if let TunnResult::WriteToNetwork(reply) =
                    tunn.decapsulate(Some(real.ip()), segment, &mut scratch)
                {
                    if reply[0] == COOKIE_REPLY_TYPE {
                        replies.push(reply.to_vec());
                    }
                }
            }
        }
        assert!(!replies.is_empty(), "the host's tunnel sent a cookie");

        let elsewhere: SocketAddr = "127.0.0.1:7".parse().unwrap();
        let mut out = vec![0u8; SCRATCH];
        for reply in &replies {
            endpoint.receive(reply, elsewhere, &mut out).unwrap();
        }
        assert_eq!(peer.addr(), Some(real));
        assert_eq!(peer.rx_datagrams(), 0);
        assert_eq!(endpoint.since_rx(&peer), None);
    }

    #[test]
    fn a_first_segment_moves_a_peer_once_and_a_replay_of_it_does_not() {
        let client = Identity::generate();
        let host = host_with(&client);
        let peer = host.peers().remove(0);
        let mut tunn = new_tunn(&client, host.identity().public(), 1, None).unwrap();
        let mut scratch = vec![0u8; SCRATCH];
        let mut out = vec![0u8; SCRATCH];
        let first = match tunn.format_handshake_initiation(&mut scratch, false) {
            TunnResult::WriteManyToNetwork(s) => s.iter().next().unwrap().to_vec(),
            _ => panic!("no segmented initiation"),
        };
        let moved: SocketAddr = "127.0.0.1:9".parse().unwrap();
        host.receive(&first, moved, &mut out).unwrap();
        assert_eq!(peer.addr(), Some(moved));
        host.receive(&first, "127.0.0.1:7".parse().unwrap(), &mut out)
            .unwrap();
        assert_eq!(peer.addr(), Some(moved));
        assert_eq!(peer.rx_datagrams(), 1);
    }

    #[test]
    fn a_peers_own_handshake_still_moves_it() {
        let client = Identity::generate();
        let host = host_with(&client);
        let peer = host.peers().remove(0);
        peer.set_addr("127.0.0.1:9".parse().unwrap());
        let moved: SocketAddr = "127.0.0.1:7".parse().unwrap();
        let mut tunn = new_tunn(&client, host.identity().public(), 1, None).unwrap();
        let mut scratch = vec![0u8; SCRATCH];
        let mut out = vec![0u8; SCRATCH];
        match tunn.format_handshake_initiation(&mut scratch, false) {
            TunnResult::WriteManyToNetwork(segments) => {
                for segment in segments.iter() {
                    host.receive(segment, moved, &mut out).unwrap();
                }
            }
            _ => panic!("no segmented initiation"),
        }
        assert_eq!(peer.addr(), Some(moved));
    }

    #[test]
    fn a_replayed_first_segment_leaves_nothing_in_seg_routes() {
        let client = Identity::generate();
        let host = host_with(&client);
        let legit = first_initiation_datagram(&host, &client);
        let mut out = vec![0u8; SCRATCH];
        let src_a: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let src_b: SocketAddr = "127.0.0.1:10".parse().unwrap();
        // First copy authenticates and records its route; replaying it from
        // another address still passes admit + parse_pqs_segment0_anon, but
        // fails the timestamp replay check in decapsulate and must not record
        // a route for src_b.
        host.receive(&legit, src_a, &mut out).unwrap();
        assert_eq!(host.seg_routes.lock().len(), 1);
        host.receive(&legit, src_b, &mut out).unwrap();
        assert_eq!(
            host.seg_routes.lock().len(),
            1,
            "unauthenticated/replayed seg 0 must not insert into seg_routes"
        );
    }

    #[test]
    fn a_segmented_initiation_recovers_from_a_cookie_under_load() {
        let host_id = Arc::new(Identity::generate());
        let client_id = Arc::new(Identity::generate());
        let host = Endpoint::bind(host_id.clone(), 0).unwrap();
        let client = Endpoint::bind(client_id.clone(), 0).unwrap();
        host.set_recv_timeout(Duration::from_millis(50)).unwrap();
        client.set_recv_timeout(Duration::from_millis(50)).unwrap();

        let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.local_port());
        let client_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), client.local_port());
        let _host_client = host
            .add_peer(client_id.public().clone(), Some(client_addr))
            .unwrap();
        let client_host = client
            .add_peer(host_id.public().clone(), Some(host_addr))
            .unwrap();

        // Saturate host's shared handshake_gate so the next initiation requires a cookie.
        let dummy = first_initiation_datagram(&host, &client_id);
        let flood_src: SocketAddr = SRC.parse().unwrap();
        for _ in 0..HANDSHAKE_RATE_LIMIT {
            let _ = host.admit(&dummy, flood_src);
        }

        // First segmented initiation hits the under-load gate; host challenges
        // seg 0 with a CookieReply, which client must decrypt using seg 0's mac1.
        client.initiate(&client_host).unwrap();
        let mut buf = vec![0u8; SCRATCH];
        for _ in 0..6 {
            if matches!(host.recv(&mut buf).unwrap(), Received::Timeout) {
                break;
            }
        }
        assert!(
            matches!(client.recv(&mut buf).unwrap(), Received::Control),
            "client should receive the host's cookie reply"
        );

        // Retransmit with the newly installed cookie: both host.admit and
        // peer.tunn.decapsulate share one RateLimiter key, so mac2 passes both
        // and the segmented handshake completes without cookie ping-pong.
        let retry = client.fresh_initiation(&client_host).unwrap();
        assert!(retry.len() > 1, "expected segmented initiation");
        client
            .send_initiation(&client_host, &retry, host_addr)
            .unwrap();
        for _ in 0..16 {
            let h = host.recv(&mut buf).unwrap();
            let c = client.recv(&mut buf).unwrap();
            if client_host.is_established() {
                break;
            }
            if matches!(h, Received::Timeout) && matches!(c, Received::Timeout) {
                break;
            }
        }
        assert!(
            client_host.is_established(),
            "segmented handshake must complete after cookie recovery under load"
        );
    }
}
