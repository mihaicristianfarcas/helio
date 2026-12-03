//! Reaching a paired host across the internet (docs/networking.md).
//!
//! While Helio is open, [`presence`] keeps each host's public address cached
//! and tells each host this client is around, so the host keeps its NAT open
//! towards the client's (stable) tunnel port: a click then connects at once.
//! When connecting, [`connect`] also looks the host up afresh and publishes an
//! intent, so the host punches towards us even if the warm path went cold.
//!
//! Each host's records, and this client's for that host, are found and
//! opened with the secret pairing gave this client for that host alone
//! (`helio_nat::keys`): nothing in two hosts' records links them to one
//! client, though the address this client publishes from does.

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use helio_nat::keys::Sequence;
use helio_nat::rendezvous::{public_endpoints, Kind, Record, Rendezvous, Secret};
use helio_nat::stun::Stun;
use helio_transport::{Endpoint, Peer};
use parking_lot::{Condvar, Mutex as ParkingMutex};

use crate::store::Hosts;

/// Wakes [`connect`] immediately when the stream stops or its tunnel finishes
/// handshaking, instead of polling `stop` and `peer.is_established()`.
#[derive(Default)]
pub struct ConnectSignal {
    done: ParkingMutex<bool>,
    cond: Condvar,
}

impl ConnectSignal {
    pub fn notify(&self) {
        *self.done.lock() = true;
        self.cond.notify_all();
    }

    pub fn is_done(&self) -> bool {
        *self.done.lock()
    }

    /// Park until [`ConnectSignal::notify`] is called or `deadline` passes.
    /// Returns true if signalled.
    pub fn wait_until(&self, deadline: Instant) -> bool {
        let mut done = self.done.lock();
        while !*done {
            if self.cond.wait_until(&mut done, deadline).timed_out() {
                return *done;
            }
        }
        true
    }
}

/// What a client needs to find one host.
#[derive(Clone)]
pub struct Wan {
    pub secret: Secret,
    /// Where to remember what the host's record says (hosts.toml), and the
    /// host's tunnel key there.
    pub dir: PathBuf,
    pub host_x25519: String,
}

/// Leaves the secret out: what is printed may end up in a log.
impl std::fmt::Debug for Wan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wan")
            .field("host_x25519", &self.host_x25519)
            .finish_non_exhaustive()
    }
}

impl Wan {
    /// For `host`, if it gave this client a rendezvous secret.
    pub fn for_host(dir: &Path, host: &crate::store::KnownHost) -> Option<Wan> {
        Some(Wan {
            secret: host.rendezvous_secret()?,
            dir: dir.to_path_buf(),
            host_x25519: host.x25519.clone(),
        })
    }

    /// Look the host up and remember where it is. Blocking (DHT round trips).
    fn refresh_host(&self, rv: &Rendezvous) -> Option<Vec<SocketAddr>> {
        let r = rv.resolve(&self.secret, Kind::Host)?;
        let endpoints = public_endpoints(&r.endpoints);
        if endpoints.is_empty() {
            return None;
        }
        if let Ok(true) = Hosts::load(&self.dir).set_wan_addresses(&self.host_x25519, &endpoints) {
            tracing::info!(endpoints = ?endpoints, "the host's internet address changed");
        }
        Some(endpoints)
    }
}

/// The sequence numbers of this client's records, kept in its data folder and
/// shared across threads in this process so `connect` and `presence` do not
/// race on `rendezvous.tmp`.
fn sequence(dir: &Path) -> Arc<Sequence> {
    static SEQS: OnceLock<Mutex<HashMap<PathBuf, Arc<Sequence>>>> = OnceLock::new();
    let map = SEQS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(dir.to_path_buf())
        .or_insert_with(|| {
            Arc::new(Sequence::open(
                dir.join("rendezvous.toml"),
                helio_transport::identity::write_private,
            ))
        })
        .clone()
}

/// One DHT client per process: joining takes seconds, so it is started early
/// ([`warm_up`]) and shared.
fn dht() -> &'static Mutex<Option<Arc<Rendezvous>>> {
    static DHT: OnceLock<Mutex<Option<Arc<Rendezvous>>>> = OnceLock::new();
    DHT.get_or_init(|| Mutex::new(None))
}

fn shared() -> Option<Arc<Rendezvous>> {
    let mut slot = dht().lock().unwrap();
    if slot.is_none() {
        match Rendezvous::join() {
            Ok(r) => *slot = Some(Arc::new(r)),
            Err(e) => tracing::warn!(error = %e, "cannot join the DHT"),
        }
    }
    slot.clone()
}

/// Start joining the DHT now, so a later connection does not wait for it.
pub fn warm_up() {
    std::thread::spawn(|| {
        shared();
    });
}

fn wait_ready(rv: &Rendezvous, signal: &ConnectSignal, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while !rv.is_ready() {
        if signal.is_done() {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        // `mainline` has no synchronous bootstrap callback; poll at 50 ms while
        // still waking immediately on `signal.notify()`.
        if signal.wait_until((now + Duration::from_millis(50)).min(deadline)) {
            return false;
        }
    }
    true
}

/// Run alongside a stream's handshake until the tunnel is up (or `signal`).
/// `add_remote` feeds the host's public addresses into the handshake race.
pub fn connect(
    wan: Wan,
    endpoint: Arc<Endpoint>,
    peer: Arc<Peer>,
    stun: Arc<Stun>,
    signal: Arc<ConnectSignal>,
    add_remote: impl Fn(SocketAddr) + Send + 'static,
) {
    const INTENT_EVERY: Duration = Duration::from_secs(20);
    const STUN_RETRY: Duration = Duration::from_secs(5);
    let started = Instant::now();
    let end = started + Duration::from_secs(60);
    let done = || signal.is_done() || peer.is_established();

    stun.resolve_servers();
    stun.probe(|d, to| {
        let _ = endpoint.send_raw(d, to);
    });
    let Some(rv) = shared() else { return };
    if !wait_ready(&rv, &signal, Duration::from_secs(15)) || done() {
        return;
    }

    // Where the host says it is now (the cached address is already racing).
    let lookup = {
        let (rv, wan, signal) = (rv.clone(), wan.clone(), signal.clone());
        std::thread::spawn(move || {
            if signal.is_done() {
                return;
            }
            match wan.refresh_host(&rv) {
                Some(endpoints) => {
                    tracing::info!(endpoints = ?endpoints, "host found on the DHT");
                    for ep in endpoints {
                        add_remote(ep);
                    }
                }
                None => tracing::info!(
                    "the host has no rendezvous record (is internet access on in Helio Host?)"
                ),
            }
        })
    };

    // Our intent: re-published while the handshake has not landed.
    let port = endpoint.local_port();
    let seq = sequence(&wan.dir);
    let mut last_publish: Option<Instant> = None;
    let mut last_stun_retry: Option<Instant> = None;
    while !done() && Instant::now() < end {
        if last_publish.is_none_or(|t| t.elapsed() >= INTENT_EVERY) {
            let mut endpoints = stun.public();
            if endpoints.is_empty() && last_stun_retry.is_none_or(|t| t.elapsed() >= STUN_RETRY) {
                last_stun_retry = Some(Instant::now());
                if !stun.has_servers() {
                    stun.resolve_servers();
                }
                stun.probe(|d, to| {
                    let _ = endpoint.send_raw(d, to);
                });
                stun.wait_for_answers_or(2, Duration::from_millis(500), &done);
                endpoints = stun.public();
            }
            endpoints.extend(helio_nat::keys::global_ipv6(port));
            let endpoints = public_endpoints(&endpoints);
            if !endpoints.is_empty() {
                tracing::info!(endpoints = ?endpoints, "asking the host to punch through");
                if let Err(e) = rv.publish(&wan.secret, &Record::new(Kind::Intent, endpoints), &seq)
                {
                    tracing::debug!(error = %e, "intent publish failed");
                }
                last_publish = Some(Instant::now());
            }
        }
        if done() {
            break;
        }
        let next_publish = last_publish.map(|t| t + INTENT_EVERY);
        let next_stun = if last_publish.is_none_or(|t| t.elapsed() >= INTENT_EVERY) {
            last_stun_retry.map(|t| t + STUN_RETRY)
        } else {
            None
        };
        let next = [Some(end), next_publish, next_stun]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(end);
        if signal.wait_until(next) {
            break;
        }
    }
    let _ = lookup.join();
}

/// Our public addresses for this identity's tunnel port, by STUN from a
/// socket bound to it. None while a stream holds the port, or one starts
/// meanwhile (the stream does its own STUN).
fn public_for_port(dir: &Path) -> Option<Vec<SocketAddr>> {
    // DNS first: a stream starting meanwhile waits for the lock, not for this.
    let stun = Stun::new();
    stun.resolve_servers();
    let _lock = crate::store::TunnelLock::for_borrowing(dir)?;
    let port = crate::store::tunnel_port(dir);
    let socket = UdpSocket::bind(("0.0.0.0", port)).ok()?;
    socket.set_nonblocking(true).ok()?;
    let mut mio_sock = mio::net::UdpSocket::from_std(socket);
    const SOCK_TOKEN: mio::Token = mio::Token(0);
    const WAKE_TOKEN: mio::Token = mio::Token(1);
    let mut poll = mio::Poll::new().ok()?;
    poll.registry()
        .register(&mut mio_sock, SOCK_TOKEN, mio::Interest::READABLE)
        .ok()?;
    let waker = Arc::new(mio::Waker::new(poll.registry(), WAKE_TOKEN).ok()?);
    let _wake = crate::store::BorrowWake::register(waker);
    stun.probe(|d, to| {
        let _ = mio_sock.send_to(d, to);
    });
    let mut buf = [0u8; 512];
    let mut events = mio::Events::with_capacity(8);
    let deadline = Instant::now() + Duration::from_millis(1200);
    loop {
        if crate::store::stream_waiting() {
            return None;
        }
        loop {
            match mio_sock.recv_from(&mut buf) {
                Ok((n, from)) => {
                    stun.on_datagram(from, &buf[..n]);
                    if stun.answers() >= 2 {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        if stun.answers() >= 2 {
            break;
        }
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        match poll.poll(&mut events, Some(left)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let mut out = stun.public();
    out.extend(helio_nat::keys::global_ipv6(port));
    Some(public_endpoints(&out))
}

/// While Helio is open: keep hosts' internet addresses fresh and tell each
/// host we are around, so it keeps a path warm (see the module docs).
pub fn presence(dir: PathBuf) {
    const EVERY: Duration = Duration::from_secs(60);
    const REPUBLISH: Duration = Duration::from_secs(4 * 60);
    std::thread::Builder::new()
        .name("helio-presence".into())
        .spawn(move || {
            let seq = sequence(&dir);
            let never = ConnectSignal::default();
            // By host: what this client last said, when, and under which
            // secret (paired again, it has a new one, and new slots).
            let mut published: HashMap<String, (Vec<SocketAddr>, Instant, [u8; 32])> =
                Default::default();
            loop {
                // Keep retrying if Helio started offline: once the network
                // returns, the DHT bootstraps and warm paths resume.
                let Some(rv) = shared() else {
                    std::thread::sleep(EVERY);
                    continue;
                };
                if !rv.is_ready() && !wait_ready(&rv, &never, Duration::from_secs(30)) {
                    std::thread::sleep(EVERY);
                    continue;
                }
                let hosts: Vec<Wan> = Hosts::load(&dir)
                    .list()
                    .iter()
                    .filter_map(|h| Wan::for_host(&dir, h))
                    .collect();
                if !hosts.is_empty() {
                    let ours = public_for_port(&dir);
                    for wan in &hosts {
                        wan.refresh_host(&rv);
                        let Some(endpoints) = ours.clone().filter(|e| !e.is_empty()) else {
                            continue;
                        };
                        let stale = published.get(&wan.host_x25519).is_none_or(|(e, at, s)| {
                            *e != endpoints || at.elapsed() >= REPUBLISH || *s != wan.secret
                        });
                        if stale {
                            let record = Record::new(Kind::Presence, endpoints.clone());
                            if rv.publish(&wan.secret, &record, &seq).is_ok() {
                                published.insert(
                                    wan.host_x25519.clone(),
                                    (endpoints, Instant::now(), wan.secret),
                                );
                            }
                        }
                    }
                }
                std::thread::sleep(EVERY);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_signal_wakes_immediately_on_notify() {
        let signal = Arc::new(ConnectSignal::default());
        assert!(!signal.is_done());

        let t0 = Instant::now();
        let s = signal.clone();
        let notifier = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            s.notify();
        });
        assert!(signal.wait_until(Instant::now() + Duration::from_secs(5)));
        notifier.join().unwrap();
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "signal wake took {:?}",
            t0.elapsed()
        );
        assert!(signal.is_done());
        // Already notified returns immediately even with a future deadline.
        let t1 = Instant::now();
        assert!(signal.wait_until(Instant::now() + Duration::from_secs(5)));
        assert!(t1.elapsed() < Duration::from_millis(100));
    }
}
