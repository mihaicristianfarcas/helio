//! The host's pairing listener and the queue of clients waiting for a PIN.
//!
//! A client connects and asks to pair; the request waits here until the user
//! types the PIN the client is showing into Helio on the host, or gives it
//! to `helio host pair` (or declines, or five minutes pass). With the PIN, the user may choose what the client may do
//! here; each request says what it gets otherwise
//! (`Permissions::on_pairing`), so the choice can start from that.
//!
//! Pairing is local (docs/networking.md): the listener answers only
//! addresses of a local network ([`may_pair_from`]), whatever reaches its
//! port, so a host with a public address, or a port forwarded to it by
//! mistake, shows nobody on the internet its name or a PIN prompt.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use helio_pairing::pair::{self, HostDescription, Incoming, PairError, PairRequest, PIN_TIMEOUT};
use helio_proto::permission::Permissions;
use parking_lot::Mutex;
use serde::Serialize;

use crate::host::Host;

/// Maximum concurrent in-flight pairing handshakes (`accept` threads): stops a
/// LAN flood from spawning unbounded OS threads.
const MAX_INFLIGHT: usize = 16;
/// Maximum pending PIN prompts held open at once: stops a LAN flood from
/// exhausting file descriptors or flooding the host's prompt list.
const MAX_PENDING: usize = 16;

struct Pending {
    id: u32,
    created: Instant,
    client_name: String,
    agent: bool,
    peer: SocketAddr,
    request: Option<PairRequest>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingView {
    pub id: u32,
    pub client_name: String,
    /// An AI agent asks to pair (it will be held to the agent rules).
    pub agent: bool,
    pub peer: String,
    pub waiting_secs: u64,
    /// What it gets unless the user chooses otherwise.
    pub permissions: Permissions,
}

#[derive(Default)]
pub struct Pairing {
    pending: Mutex<Vec<Pending>>,
    next_id: Mutex<u32>,
    /// Wrong PINs recently, for rate limiting guesses.
    failures: Mutex<Vec<Instant>>,
}

pub enum PinResult {
    Paired(String),
    WrongPin,
    NotFound,
    TooManyAttempts,
    Failed(String),
}

impl Pairing {
    /// The requests waiting, each with what it would get from `clients`.
    pub fn list(&self, clients: &crate::clients::Clients) -> Vec<PendingView> {
        self.expire();
        self.pending
            .lock()
            .iter()
            .map(|p| PendingView {
                id: p.id,
                client_name: p.client_name.clone(),
                agent: p.agent,
                peer: p.peer.ip().to_string(),
                waiting_secs: p.created.elapsed().as_secs(),
                permissions: clients.default_permissions(p.agent),
            })
            .collect()
    }

    fn expire(&self) {
        let mut expired = Vec::new();
        {
            let mut pending = self.pending.lock();
            pending.retain_mut(|p| {
                if !p.request.as_ref().is_some_and(|r| r.is_alive()) {
                    tracing::info!(
                        client = p.client_name,
                        "pairing request withdrawn by the client"
                    );
                    return false;
                }
                if p.created.elapsed() > PIN_TIMEOUT {
                    if let Some(r) = p.request.take() {
                        expired.push(r);
                    }
                    false
                } else {
                    true
                }
            });
        }
        // Refuse outside the lock so a stalled peer never blocks other callers.
        for r in expired {
            r.refuse("Nobody entered the PIN on the host in time.");
        }
    }

    fn add(&self, req: PairRequest) {
        self.expire();
        let mut pending = self.pending.lock();
        if pending.len() >= MAX_PENDING {
            drop(pending);
            tracing::warn!(
                peer = %req.peer,
                "pairing queue full ({MAX_PENDING}), refusing request"
            );
            req.refuse("Too many pairing requests are already waiting on the host.");
            return;
        }
        let mut id = self.next_id.lock();
        *id = id.wrapping_add(1).max(1);
        tracing::info!(
            client = req.client_name,
            agent = req.agent,
            peer = %req.peer,
            "pairing request waiting for a PIN"
        );
        pending.push(Pending {
            id: *id,
            created: Instant::now(),
            client_name: req.client_name.clone(),
            agent: req.agent,
            peer: req.peer,
            request: Some(req),
        });
    }

    pub fn decline(&self, id: u32) -> bool {
        let req = {
            let mut pending = self.pending.lock();
            let Some(i) = pending.iter().position(|p| p.id == id) else {
                return false;
            };
            pending.remove(i).request
        };
        if let Some(r) = req {
            r.refuse("The host declined the pairing request.");
        }
        true
    }

    /// Complete request `id` with `pin`; the client gets `permissions`
    /// (None: the default). Blocking (a few round trips).
    pub fn submit(
        &self,
        host: &Host,
        id: u32,
        pin: &str,
        permissions: Option<Permissions>,
    ) -> PinResult {
        self.expire();
        {
            let mut f = self.failures.lock();
            f.retain(|t| t.elapsed() < Duration::from_secs(60));
            if f.len() >= 5 {
                return PinResult::TooManyAttempts;
            }
        }
        let request = {
            let mut pending = self.pending.lock();
            let Some(i) = pending.iter().position(|p| p.id == id) else {
                return PinResult::NotFound;
            };
            pending.remove(i).request
        };
        let Some(request) = request else {
            return PinResult::NotFound;
        };
        let verified = match request.verify(pin) {
            Ok(v) => v,
            Err(PairError::WrongPin) => {
                self.failures.lock().push(Instant::now());
                tracing::warn!("pairing failed: wrong PIN");
                return PinResult::WrongPin;
            }
            Err(e) => return PinResult::Failed(e.to_string()),
        };
        // This client's own: no other client can open what the host
        // publishes for it, and removing it removes the secret.
        let rendezvous_secret = helio_nat::rendezvous::random_32();
        // Persist and register the peer before sending `Msg::Welcome`, so the
        // client never saves a pairing the host failed to write.
        let granted = match host.add_client(
            &verified.client_name,
            &verified.public,
            Some(rendezvous_secret),
            verified.extras.agent,
            permissions,
        ) {
            Ok(g) => g,
            Err(e) => {
                verified.refuse("The host could not save the pairing.");
                return PinResult::Failed(e.to_string());
            }
        };
        let client_name = verified.client_name.clone();
        let agent = verified.extras.agent;
        let name = host.config.read().name.clone();
        let tunnel_port = host.endpoint.local_port();
        let extras = helio_pairing::pair::Extras {
            rendezvous_secret: Some(rendezvous_secret),
            agent: false,
        };
        if let Err(e) = verified.welcome(
            &name,
            tunnel_port,
            host.endpoint.identity().public(),
            &extras,
        ) {
            tracing::warn!(
                client = client_name,
                error = %e,
                "pairing saved on host, but sending Welcome failed"
            );
            return PinResult::Failed(e.to_string());
        }
        tracing::info!(
            client = client_name,
            agent,
            permissions = ?granted.names(),
            "paired"
        );
        PinResult::Paired(client_name)
    }
}

/// Whether a device at `ip` may ask to pair, or for the host's description:
/// only from a local network. Private, link-local and loopback addresses,
/// and 100.64.0.0/10, where Tailscale puts its devices (a VPN that puts
/// both on one network counts as local; that range is also carrier-grade
/// NAT's). IPv6: loopback, link-local and unique-local (Tailscale's
/// fd7a:115c:a1e0::/48 among them).
pub fn may_pair_from(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let tailscale = v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64;
            v4.is_private() || v4.is_link_local() || v4.is_loopback() || tailscale
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => may_pair_from(IpAddr::V4(v4)),
            None => v6.is_loopback() || v6.is_unicast_link_local() || v6.is_unique_local(),
        },
    }
}

/// Counts one in-flight pairing acceptor thread, releasing its slot on drop.
struct InflightSlot(Arc<AtomicUsize>);

impl InflightSlot {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
        let mut n = counter.load(Ordering::Acquire);
        while n < MAX_INFLIGHT {
            match counter.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(counter.clone())),
                Err(cur) => n = cur,
            }
        }
        None
    }
}

impl Drop for InflightSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// An IPv6-only listener on `[::]:port` so IPv4 and IPv6 sockets bind
/// independently on macOS, Linux and Windows.
fn bind_v6(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_only_v6(true)?;
    #[cfg(not(windows))]
    sock.set_reuse_address(true)?;
    sock.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    sock.listen(128)?;
    Ok(sock.into())
}

fn bind_listeners(port: u16) -> Vec<(&'static str, TcpListener)> {
    let mut listeners = Vec::with_capacity(2);
    match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
        Ok(l) => listeners.push(("v4", l)),
        Err(e) => tracing::warn!(port, error = %e, "cannot listen for IPv4 pairing"),
    }
    match bind_v6(port) {
        Ok(l) => listeners.push(("v6", l)),
        Err(e) => tracing::debug!(port, error = %e, "cannot listen for IPv6 pairing"),
    }
    listeners
}

fn accept_loop(listener: TcpListener, host: Arc<Host>, inflight: Arc<AtomicUsize>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // Closed unanswered: not even the host's name leaves for an
        // address off the local network.
        let peer = match stream.peer_addr() {
            Ok(peer) if may_pair_from(peer.ip()) => peer,
            Ok(peer) => {
                tracing::info!(
                    peer = %peer.ip(),
                    "a pairing connection from outside the local network refused"
                );
                continue;
            }
            Err(_) => continue,
        };
        let Some(slot) = InflightSlot::try_acquire(&inflight) else {
            tracing::warn!(
                peer = %peer.ip(),
                "pairing listener busy ({MAX_INFLIGHT} in flight), dropping connection"
            );
            continue;
        };
        let host = host.clone();
        let spawned = std::thread::Builder::new()
            .name("helio-pair-accept".into())
            .spawn(move || {
                let _slot = slot;
                let me = {
                    let c = host.config.read();
                    HostDescription {
                        name: c.name.clone(),
                        id: host.endpoint.identity().public().short_id(),
                        version: env!("CARGO_PKG_VERSION").to_string(),
                        port: host.endpoint.local_port(),
                    }
                };
                match pair::accept(stream, &me) {
                    Ok(Incoming::Pair(req)) => host.pairing.add(req),
                    Ok(Incoming::Info) => {}
                    Err(e) => tracing::debug!(error = %e, "pairing connection"),
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "cannot spawn pairing acceptor thread");
        }
    }
}

/// Accept pairing connections forever, over IPv4 and IPv6 both.
pub fn serve(host: Arc<Host>, port: u16) {
    let mut listeners = bind_listeners(port);
    if listeners.is_empty() {
        tracing::error!(port, "cannot listen for pairing");
        return;
    }
    let families: Vec<&str> = listeners.iter().map(|(f, _)| *f).collect();
    tracing::info!(port, ?families, "pairing listener up");
    let inflight = Arc::new(AtomicUsize::new(0));
    let (_, first) = listeners.remove(0);
    for (family, listener) in listeners {
        let (host, inflight) = (host.clone(), inflight.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("helio-pair-{family}"))
            .spawn(move || accept_loop(listener, host, inflight));
        if let Err(e) = spawned {
            tracing::warn!(family, error = %e, "cannot spawn pairing listener thread");
        }
    }
    accept_loop(first, host, inflight);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_network_or_tailscale_may_ask_to_pair() {
        let ok = [
            "192.168.1.20",
            "10.0.0.7",
            "172.16.4.1",
            "169.254.10.2",
            "127.0.0.1",
            "100.64.0.7",
            "100.127.255.254",
            "::1",
            "fe80::1",
            "fd7a:115c:a1e0::1",
            "::ffff:192.168.1.20",
        ];
        let refused = [
            "203.0.113.7",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "2001:db8::1",
            "::ffff:203.0.113.7",
        ];
        for ip in ok {
            assert!(may_pair_from(ip.parse().unwrap()), "{ip} refused");
        }
        for ip in refused {
            assert!(!may_pair_from(ip.parse().unwrap()), "{ip} allowed");
        }
    }

    #[test]
    fn inflight_slots_are_bounded_and_released_on_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut slots: Vec<_> = (0..MAX_INFLIGHT)
            .map(|_| InflightSlot::try_acquire(&counter).expect("slot available"))
            .collect();
        assert!(InflightSlot::try_acquire(&counter).is_none());
        slots.pop();
        assert!(InflightSlot::try_acquire(&counter).is_some());
        drop(slots);
        assert_eq!(counter.load(Ordering::Acquire), 0);
    }

    /// Run a real client `Hello` against a local listener and return the
    /// accepted `PairRequest`, a `Cancel` handle, and the client thread.
    fn open_request(
        listener: &TcpListener,
    ) -> (
        PairRequest,
        pair::Cancel,
        std::thread::JoinHandle<Result<pair::PairedHost, PairError>>,
    ) {
        let addr = listener.local_addr().unwrap();
        let cancel = pair::Cancel::default();
        let c = cancel.clone();
        let client = std::thread::spawn(move || {
            let id = helio_transport::Identity::generate();
            pair::pair_client_with(
                addr,
                "laptop",
                id.public(),
                &pair::Extras::default(),
                "4821",
                &c,
                || {},
            )
        });
        let (server, _) = listener.accept().unwrap();
        let me = HostDescription {
            name: "box".into(),
            id: "id".into(),
            version: "0".into(),
            port: 47800,
        };
        let Ok(Incoming::Pair(req)) = pair::accept(server, &me) else {
            panic!("expected Pair");
        };
        (req, cancel, client)
    }

    #[test]
    fn pending_queue_is_capped_and_refuses_overflow() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pairing = Pairing::default();
        let mut live = Vec::new();
        for _ in 0..MAX_PENDING {
            let (req, cancel, handle) = open_request(&listener);
            pairing.add(req);
            live.push((cancel, handle));
        }
        assert_eq!(pairing.pending.lock().len(), MAX_PENDING);

        let (extra_req, _extra_cancel, extra_handle) = open_request(&listener);
        pairing.add(extra_req);
        assert_eq!(pairing.pending.lock().len(), MAX_PENDING);
        assert!(matches!(
            extra_handle.join().unwrap(),
            Err(PairError::Refused(_))
        ));

        for (cancel, handle) in live {
            cancel.cancel();
            let _ = handle.join();
        }
    }

    #[test]
    fn expired_requests_are_evicted_and_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pairing = Pairing::default();
        let (req, _cancel, handle) = open_request(&listener);
        pairing.add(req);
        // Backdate past PIN_TIMEOUT so expire() evicts it immediately.
        pairing.pending.lock()[0].created = Instant::now() - PIN_TIMEOUT - Duration::from_secs(1);
        pairing.expire();
        assert!(pairing.pending.lock().is_empty());
        assert!(matches!(handle.join().unwrap(), Err(PairError::Refused(_))));
    }

    #[test]
    fn ipv6_listener_accepts_loopback_pairing_connections() {
        let Ok(v6) = bind_v6(0) else {
            // Skip if the host environment has IPv6 disabled.
            return;
        };
        let port = v6.local_addr().unwrap().port();
        let addr = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
        let server = std::thread::spawn(move || {
            let (stream, peer) = v6.accept().unwrap();
            assert!(may_pair_from(peer.ip()));
            let me = HostDescription {
                name: "box".into(),
                id: "id".into(),
                version: "0".into(),
                port: 47800,
            };
            pair::accept(stream, &me).unwrap();
        });
        let (name, id, _, tunnel_port) = pair::host_info(addr).unwrap();
        assert_eq!(
            (name.as_str(), id.as_str(), tunnel_port),
            ("box", "id", 47800)
        );
        server.join().unwrap();
    }
}
