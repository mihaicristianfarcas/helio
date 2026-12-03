//! Just enough STUN (RFC 8489) to learn the public address a NAT gives our
//! UDP socket: Binding requests out, XOR-MAPPED-ADDRESS back. It runs on the
//! tunnel's own socket, so the address learned is the tunnel's.
//!
//! STUN and WireGuard share the socket without confusion: a STUN message
//! starts with two zero bits and carries the magic cookie at bytes 4..8,
//! while every WireGuard message starts with a type byte 1..=9 followed by
//! three zeros.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const MAGIC: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
const MAPPED_ADDRESS: u16 = 0x0001;

/// Public STUN servers tried, in order. Two different ones tell us whether
/// the NAT maps the socket to the same public port for every destination.
pub const SERVERS: &[&str] = &[
    "stun.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "stun1.l.google.com:19302",
];

pub type TransactionId = [u8; 12];

pub fn transaction_id() -> TransactionId {
    let mut id = [0u8; 12];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut id);
    id
}

/// A Binding request with no attributes (20 bytes).
pub fn binding_request(id: &TransactionId) -> [u8; 20] {
    let mut m = [0u8; 20];
    m[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    m[4..8].copy_from_slice(&MAGIC.to_be_bytes());
    m[8..20].copy_from_slice(id);
    m
}

/// Whether a datagram is a STUN message at all.
pub fn is_stun(d: &[u8]) -> bool {
    d.len() >= 20 && d[0] & 0xC0 == 0 && d[4..8] == MAGIC.to_be_bytes()
}

/// The transaction and mapped address of a Binding success response.
pub fn parse_response(d: &[u8]) -> Option<(TransactionId, SocketAddr)> {
    if !is_stun(d) || u16::from_be_bytes([d[0], d[1]]) != BINDING_SUCCESS {
        return None;
    }
    let len = u16::from_be_bytes([d[2], d[3]]) as usize;
    // RFC 8489 §5: STUN message length is a multiple of 4 and excludes the
    // 20-byte header; reject truncated or overlong datagrams.
    if !len.is_multiple_of(4) || d.len() != 20 + len {
        return None;
    }
    let body = d.get(20..20 + len)?;
    let id: TransactionId = d[8..20].try_into().ok()?;
    let mut plain = None;
    let mut off = 0;
    while off + 4 <= body.len() {
        let ty = u16::from_be_bytes([body[off], body[off + 1]]);
        let alen = u16::from_be_bytes([body[off + 2], body[off + 3]]) as usize;
        let value = body.get(off + 4..off + 4 + alen)?;
        match ty {
            XOR_MAPPED_ADDRESS => return decode_address(value, Some(&id)).map(|a| (id, a)),
            MAPPED_ADDRESS => plain = decode_address(value, None),
            _ => {}
        }
        off += 4 + alen.div_ceil(4) * 4;
    }
    plain.map(|a| (id, a))
}

fn decode_address(v: &[u8], xor_id: Option<&TransactionId>) -> Option<SocketAddr> {
    let family = *v.get(1)?;
    let mut port = u16::from_be_bytes([*v.get(2)?, *v.get(3)?]);
    let cookie = MAGIC.to_be_bytes();
    if xor_id.is_some() {
        port ^= (MAGIC >> 16) as u16;
    }
    let ip = match family {
        1 => {
            if v.len() != 8 {
                return None;
            }
            let mut b: [u8; 4] = v[4..8].try_into().ok()?;
            if xor_id.is_some() {
                for (x, c) in b.iter_mut().zip(cookie) {
                    *x ^= c;
                }
            }
            IpAddr::V4(Ipv4Addr::from(b))
        }
        2 => {
            if v.len() != 20 {
                return None;
            }
            let mut b: [u8; 16] = v[4..20].try_into().ok()?;
            if let Some(id) = xor_id {
                let mut key = [0u8; 16];
                key[..4].copy_from_slice(&cookie);
                key[4..].copy_from_slice(id);
                for (x, k) in b.iter_mut().zip(key) {
                    *x ^= k;
                }
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[derive(Default)]
struct Seen {
    /// server -> (what it saw, when)
    by_server: HashMap<SocketAddr, (SocketAddr, Instant)>,
    /// Answers received since the last [`Stun::probe`] call.
    probe_answers: usize,
    /// Number of servers queried in the last [`Stun::probe`] call.
    probe_sent: usize,
}

/// STUN over a socket someone else reads (the tunnel's): requests go out
/// through `send`, and the reader hands datagrams to [`Stun::on_datagram`].
#[derive(Default)]
pub struct Stun {
    servers: Mutex<Vec<SocketAddr>>,
    pending: Mutex<HashMap<TransactionId, (SocketAddr, Instant)>>,
    seen: Mutex<Seen>,
    answered: Condvar,
}

/// Answers older than this are forgotten (NAT mappings change).
const FRESH: Duration = Duration::from_secs(120);

impl Stun {
    pub fn new() -> Stun {
        Stun::default()
    }

    /// Resolve the servers (DNS; blocking). IPv4 only: the tunnel's public
    /// IPv6 address, if any, is its own and needs no discovery.
    pub fn resolve_servers(&self) {
        let found: Vec<SocketAddr> = SERVERS
            .iter()
            .filter_map(|s| s.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4))
            .collect();
        if !found.is_empty() {
            *self.servers.lock().unwrap_or_else(|e| e.into_inner()) = found;
        }
    }

    /// Whether any STUN server address has been resolved.
    pub fn has_servers(&self) -> bool {
        !self
            .servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Ask the first two servers where they see us, or all resolved servers if
    /// fewer than two of the first two have answered recently (fallback when a
    /// server is down or blocked).
    pub fn probe(&self, send: impl Fn(&[u8], SocketAddr)) {
        let all: Vec<SocketAddr> = self
            .servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let servers = if all.len() <= 2 {
            all
        } else {
            let fresh_primary = {
                let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                all[..2]
                    .iter()
                    .filter(|s| {
                        seen.by_server
                            .get(s)
                            .is_some_and(|(_, at)| at.elapsed() < FRESH)
                    })
                    .count()
            };
            if fresh_primary >= 2 {
                all[..2].to_vec()
            } else {
                all
            }
        };
        // Record pending transactions before releasing the lock so `send`
        // (a UDP syscall) never blocks the receive thread in `on_datagram`.
        let mut to_send = Vec::with_capacity(servers.len());
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(10));
            for server in servers {
                let id = transaction_id();
                pending.insert(id, (server, Instant::now()));
                to_send.push((server, binding_request(&id)));
            }
        }
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.probe_answers = 0;
            seen.probe_sent = to_send.len();
        }
        for (server, req) in to_send {
            send(&req, server);
        }
    }

    /// Offer a datagram from the socket; true if it was a STUN answer.
    pub fn on_datagram(&self, from: SocketAddr, d: &[u8]) -> bool {
        let Some((id, mapped)) = parse_response(d) else {
            return false;
        };
        let server = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let matches = pending.get(&id).is_some_and(|(s, _)| {
                from.port() == s.port() && from.ip().to_canonical() == s.ip().to_canonical()
            });
            if !matches {
                return true;
            }
            pending.remove(&id).map(|(s, _)| s)
        };
        // Public STUN servers only ever observe a public IP and non-zero port;
        // ignore spoofed private/loopback/multicast/port-0 answers so they
        // never reach a DHT record or cause the peer to probe internal hosts.
        if let Some(server) = server {
            if mapped.port() != 0 && crate::portmap::is_public(mapped.ip()) {
                let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                seen.by_server.retain(|_, (_, at)| at.elapsed() < FRESH);
                seen.by_server.insert(server, (mapped, Instant::now()));
                seen.probe_answers = seen.probe_answers.saturating_add(1);
                self.answered.notify_all();
            }
        }
        true
    }

    /// Wait until at least `min` answers (capped at the number of servers
    /// queried by the last [`Stun::probe`]) have arrived since that probe, or
    /// `timeout` elapses.
    pub fn wait_for_answers(&self, min: usize, timeout: Duration) -> usize {
        self.wait_for_answers_or(min, timeout, || false)
    }

    /// Like [`Stun::wait_for_answers`], also waking early if `cancel` returns
    /// true (call [`Stun::wake`] after flipping the cancel condition).
    pub fn wait_for_answers_or(
        &self,
        min: usize,
        timeout: Duration,
        mut cancel: impl FnMut() -> bool,
    ) -> usize {
        let deadline = Instant::now() + timeout;
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let target = min.min(seen.probe_sent);
            if seen.probe_answers >= target || cancel() {
                return seen.probe_answers;
            }
            let Some(left) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return seen.probe_answers;
            };
            let (guard, _) = self
                .answered
                .wait_timeout(seen, left)
                .unwrap_or_else(|e| e.into_inner());
            seen = guard;
        }
    }

    /// Wake any thread parked in [`Stun::wait_for_answers_or`].
    pub fn wake(&self) {
        let _guard = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        self.answered.notify_all();
    }

    /// Our public addresses as recently seen, most common first.
    pub fn public(&self) -> Vec<SocketAddr> {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let mut counts: Vec<(SocketAddr, usize)> = Vec::new();
        for (addr, at) in seen.by_server.values() {
            if at.elapsed() >= FRESH {
                continue;
            }
            match counts.iter_mut().find(|(a, _)| a == addr) {
                Some((_, n)) => *n += 1,
                None => counts.push((*addr, 1)),
            }
        }
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        counts.into_iter().map(|(a, _)| a).collect()
    }

    /// How many servers have answered recently.
    pub fn answers(&self) -> usize {
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_server
            .values()
            .filter(|(_, at)| at.elapsed() < FRESH)
            .count()
    }

    /// Two servers saw different public ports: a new mapping per destination
    /// (symmetric NAT), which punching cannot get through.
    pub fn looks_symmetric(&self) -> bool {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let fresh: Vec<SocketAddr> = seen
            .by_server
            .values()
            .filter(|(_, at)| at.elapsed() < FRESH)
            .map(|(a, _)| *a)
            .collect();
        fresh.windows(2).any(|w| w[0] != w[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 5769 §2.2: a sample IPv4 Binding response.
    #[test]
    fn decodes_the_rfc_5769_ipv4_response() {
        let msg: [u8; 80] = [
            0x01, 0x01, 0x00, 0x3c, 0x21, 0x12, 0xa4, 0x42, 0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34,
            0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae, 0x80, 0x22, 0x00, 0x0b, 0x74, 0x65, 0x73, 0x74,
            0x20, 0x76, 0x65, 0x63, 0x74, 0x6f, 0x72, 0x20, 0x00, 0x20, 0x00, 0x08, 0x00, 0x01,
            0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43, 0x00, 0x08, 0x00, 0x14, 0x2b, 0x91, 0xf5, 0x99,
            0xfd, 0x9e, 0x90, 0xc3, 0x8c, 0x74, 0x89, 0xf9, 0x2a, 0xf9, 0xba, 0x53, 0xf0, 0x6b,
            0xe7, 0xd7, 0x80, 0x28, 0x00, 0x04, 0xc0, 0x7d, 0x4c, 0x96,
        ];
        let (id, addr) = parse_response(&msg).unwrap();
        assert_eq!(
            id,
            [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae]
        );
        assert_eq!(addr, "192.0.2.1:32853".parse().unwrap());
    }

    fn make_xor_response(id: &TransactionId, ip: [u8; 4], port: u16) -> Vec<u8> {
        let mut resp = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        resp.extend_from_slice(id);
        resp.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
        resp.extend_from_slice(&(port ^ 0x2112).to_be_bytes());
        for (b, c) in ip.iter().zip(MAGIC.to_be_bytes()) {
            resp.push(b ^ c);
        }
        resp
    }

    #[test]
    fn answers_are_matched_to_requests() {
        let stun = Stun::new();
        *stun.servers.lock().unwrap() = vec!["198.51.100.1:3478".parse().unwrap()];
        let sent = std::cell::RefCell::new(Vec::new());
        stun.probe(|d, to| sent.borrow_mut().push((d.to_vec(), to)));
        let (req, server) = sent.borrow()[0].clone();
        let id: TransactionId = req[8..20].try_into().unwrap();
        let resp = make_xor_response(&id, [1, 1, 1, 1], 47800);
        assert!(stun.on_datagram(server, &resp));
        assert_eq!(
            stun.public(),
            vec!["1.1.1.1:47800".parse::<SocketAddr>().unwrap()]
        );
        assert!(!stun.looks_symmetric());
    }

    #[test]
    fn non_public_zero_port_and_wrong_source_port_answers_are_ignored() {
        let stun = Stun::new();
        let server: SocketAddr = "198.51.100.1:3478".parse().unwrap();
        *stun.servers.lock().unwrap() = vec![server];

        for (bad_ip, bad_port) in [
            ([127, 0, 0, 1], 47800),
            ([192, 168, 1, 10], 53),
            ([224, 0, 0, 1], 5353),
            ([1, 1, 1, 1], 0),
        ] {
            let sent = std::cell::RefCell::new(Vec::new());
            stun.probe(|d, to| sent.borrow_mut().push((d.to_vec(), to)));
            let id: TransactionId = sent.borrow()[0].0[8..20].try_into().unwrap();
            let resp = make_xor_response(&id, bad_ip, bad_port);
            assert!(stun.on_datagram(server, &resp));
            assert!(stun.public().is_empty(), "accepted {bad_ip:?}:{bad_port}");
        }

        // Wrong source port must be ignored without consuming the pending ID.
        let sent = std::cell::RefCell::new(Vec::new());
        stun.probe(|d, to| sent.borrow_mut().push((d.to_vec(), to)));
        let id: TransactionId = sent.borrow()[0].0[8..20].try_into().unwrap();
        let resp = make_xor_response(&id, [8, 8, 8, 8], 47800);
        let wrong_port: SocketAddr = "198.51.100.1:9999".parse().unwrap();
        assert!(stun.on_datagram(wrong_port, &resp));
        assert!(stun.public().is_empty());
        assert!(stun.on_datagram(server, &resp));
        assert_eq!(
            stun.public(),
            vec!["8.8.8.8:47800".parse::<SocketAddr>().unwrap()]
        );
    }

    #[test]
    fn probe_falls_back_to_third_server_when_primary_is_silent() {
        let stun = Stun::new();
        let s1: SocketAddr = "198.51.100.1:3478".parse().unwrap();
        let s2: SocketAddr = "198.51.100.2:3478".parse().unwrap();
        let s3: SocketAddr = "198.51.100.3:3478".parse().unwrap();
        *stun.servers.lock().unwrap() = vec![s1, s2, s3];

        // No primary answers yet: probes all three.
        let sent = std::cell::RefCell::new(Vec::new());
        stun.probe(|d, to| sent.borrow_mut().push((d.to_vec(), to)));
        assert_eq!(sent.borrow().len(), 3);

        // Once both primary servers answer, steady-state probes only the first two.
        for (req, srv) in sent.borrow().iter().take(2) {
            let id: TransactionId = req[8..20].try_into().unwrap();
            assert!(stun.on_datagram(*srv, &make_xor_response(&id, [1, 1, 1, 1], 47800)));
        }
        sent.borrow_mut().clear();
        stun.probe(|d, to| sent.borrow_mut().push((d.to_vec(), to)));
        assert_eq!(sent.borrow().len(), 2);
    }

    #[test]
    fn malformed_stun_lengths_are_rejected() {
        let id = [7u8; 12];
        let mut good = make_xor_response(&id, [1, 1, 1, 1], 47800);
        assert!(parse_response(&good).is_some());
        // Trailing garbage byte.
        good.push(0);
        assert!(parse_response(&good).is_none());
        // Non-4-byte-aligned STUN length header.
        let mut unaligned = make_xor_response(&id, [1, 1, 1, 1], 47800);
        unaligned[3] = 0x0d;
        unaligned.push(0);
        assert!(parse_response(&unaligned).is_none());
        // Oversized IPv4 XOR-MAPPED-ADDRESS value (len 12 instead of 8).
        let mut bad_attr = vec![0x01, 0x01, 0x00, 0x10, 0x21, 0x12, 0xa4, 0x42];
        bad_attr.extend_from_slice(&id);
        bad_attr.extend_from_slice(&[0x00, 0x20, 0x00, 0x0c]);
        bad_attr.extend_from_slice(&[0x00, 0x01, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(parse_response(&bad_attr).is_none());
    }

    #[test]
    fn stun_and_wireguard_never_look_alike() {
        let req = binding_request(&transaction_id());
        assert!(is_stun(&req));
        for ty in 1u8..=9 {
            let mut wg = [0u8; 32];
            wg[0] = ty;
            assert!(!is_stun(&wg));
        }
    }

    #[test]
    fn wait_for_answers_wakes_on_replies_cancel_and_empty_servers() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // With no resolved servers, waiting returns immediately.
        let stun = Arc::new(Stun::new());
        let t0 = Instant::now();
        stun.probe(|_, _| {});
        assert_eq!(stun.wait_for_answers(2, Duration::from_secs(5)), 0);
        assert!(t0.elapsed() < Duration::from_millis(200));

        // With two servers, waiting wakes as soon as both answer.
        let s1: SocketAddr = "198.51.100.1:3478".parse().unwrap();
        let s2: SocketAddr = "198.51.100.2:3478".parse().unwrap();
        *stun.servers.lock().unwrap() = vec![s1, s2];
        let sent = std::sync::Mutex::new(Vec::new());
        stun.probe(|d, to| sent.lock().unwrap().push((d.to_vec(), to)));
        let probes = sent.into_inner().unwrap();
        assert_eq!(probes.len(), 2);

        let t1 = Instant::now();
        let stun_bg = stun.clone();
        let responder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            for (req, srv) in probes {
                let id: TransactionId = req[8..20].try_into().unwrap();
                assert!(stun_bg.on_datagram(srv, &make_xor_response(&id, [1, 1, 1, 1], 47800)));
            }
        });
        assert_eq!(stun.wait_for_answers(2, Duration::from_secs(5)), 2);
        responder.join().unwrap();
        assert!(
            t1.elapsed() < Duration::from_millis(500),
            "STUN wait took {:?}",
            t1.elapsed()
        );

        // A second probe resets probe_answers so it waits for fresh answers or cancel.
        stun.probe(|_, _| {});
        let cancelled = Arc::new(AtomicBool::new(false));
        let t2 = Instant::now();
        let stun_bg = stun.clone();
        let cancel_bg = cancelled.clone();
        let waker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cancel_bg.store(true, Ordering::Release);
            stun_bg.wake();
        });
        let got = stun.wait_for_answers_or(2, Duration::from_secs(5), || {
            cancelled.load(Ordering::Acquire)
        });
        waker.join().unwrap();
        assert_eq!(got, 0);
        assert!(
            t2.elapsed() < Duration::from_millis(500),
            "STUN cancel wait took {:?}",
            t2.elapsed()
        );
    }
}
