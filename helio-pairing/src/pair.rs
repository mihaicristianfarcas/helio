//! Pairing: Moonlight's user experience, a password-authenticated key exchange
//! underneath.
//!
//! 1. Helio shows a 4-digit PIN and connects to Helio Host's pairing port, with its
//!    SPAKE2 message and a fresh ML-KEM-768 encapsulation key.
//! 2. Helio on the host shows "<client> wants to pair"; the user types the PIN
//!    there (or gives it to `helio host pair`).
//! 3. Helio Host answers with its SPAKE2 message and an ML-KEM ciphertext to Helio's
//!    key. Both derive the pairing's keys from the SPAKE2 secret and the
//!    ML-KEM secret together, each proves it derived them (a confirmation MAC
//!    over the whole transcript), then sends its X25519 and ML-KEM-768 public
//!    keys (and its extras) sealed under them. The host's prompt showed the
//!    device's name and role from its first message, which is not sealed:
//!    the host pairs only if the sealed ones are the same.
//!
//! A wrong PIN fails the confirmation; an eavesdropper learns nothing it can
//! brute-force offline (that is what SPAKE2 buys over Moonlight's PIN-derived
//! AES key). And the keys are hybrid, as the tunnel's are: a recording of a
//! pairing opens only for someone who breaks both SPAKE2 (elliptic curves: a
//! future quantum computer would) and ML-KEM (built to resist one), so what
//! pairing carries is kept from "harvest now, decrypt later". The PIN check
//! itself stays SPAKE2's: defeating it takes an attacker in the middle while
//! the pairing happens. The keys exchanged are what pq-boringtun then
//! authenticates every session with, so pairing happens once and nothing is
//! ever copied by hand.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use helio_transport::PublicIdentity;
use hmac::{Hmac, Mac};
use ml_kem::{Decapsulate, Encapsulate, EncapsulationKey768, Kem, KeyExport, MlKem768};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use zeroize::{Zeroize, Zeroizing};

/// ML-KEM-768's encapsulation key and ciphertext, in bytes.
const KEM_KEY_LEN: usize = 1184;
const KEM_CT_LEN: usize = 1088;
const MAX_FRAME: usize = 64 * 1024;
/// How long the host waits for the user to type the PIN.
pub const PIN_TIMEOUT: Duration = Duration::from_secs(300);
/// Per-exchange I/O bound outside the user's PIN wait: a peer that stops
/// reading or answering after `Challenge` cannot park a thread for minutes.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Best-effort bound for `Msg::Refused` so declining or expiring a stalled
/// peer returns promptly.
const REFUSE_TIMEOUT: Duration = Duration::from_secs(1);
const STREAM_TOKEN: mio::Token = mio::Token(0);
const WAKE_TOKEN: mio::Token = mio::Token(1);

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

#[derive(Debug)]
pub enum PairError {
    Io(std::io::Error),
    Protocol(String),
    /// The PIN typed on the host did not match the one this client showed.
    WrongPin,
    Refused(String),
    /// This side gave up (see [`Cancel`]).
    Cancelled,
}

impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairError::Io(e) => write!(f, "{e}"),
            PairError::Protocol(m) => write!(f, "pairing protocol error: {m}"),
            PairError::WrongPin => write!(f, "the PIN did not match"),
            PairError::Refused(r) => write!(f, "{r}"),
            PairError::Cancelled => write!(f, "pairing was cancelled"),
        }
    }
}

impl std::error::Error for PairError {}

impl From<std::io::Error> for PairError {
    fn from(e: std::io::Error) -> Self {
        PairError::Io(e)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Msg {
    /// Client → host: describe yourself (no pairing).
    Info,
    HostInfo {
        name: String,
        id: String,
        version: String,
        port: u16,
    },
    /// Client → host: start pairing. `agent`: the identity is an AI agent's
    /// (shown with the PIN prompt; the host pairs only if the sealed
    /// `Extras::agent` and name say the same).
    Hello {
        name: String,
        spake: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        agent: bool,
        /// The client's fresh ML-KEM-768 encapsulation key (base64).
        kem: String,
    },
    /// Host → client: the PIN prompt is up; waiting for the user.
    Waiting,
    /// `kem`: the ML-KEM ciphertext to the client's key (base64).
    Challenge {
        spake: String,
        confirm: String,
        kem: String,
    },
    Proof {
        confirm: String,
        sealed: String,
    },
    Welcome {
        sealed: String,
    },
    Refused {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sealed {
    name: String,
    x25519: String,
    mlkem: String,
    /// Host to client only: the host's WireGuard tunnel UDP port, authenticated
    /// under the pairing key so a peer in the middle cannot redirect it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    /// Host to client only: the client's rendezvous secret (base64): see
    /// [`Extras`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rendezvous_secret: Option<String>,
    /// Client to host only: this identity belongs to an AI agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    agent: bool,
}

/// What pairing exchanges besides the tunnel keys: how to find each other
/// across the internet (see docs/networking.md).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Extras {
    /// Host to client only: the secret this host and this client alone
    /// share, made by the host for this pairing. Every rendezvous record
    /// between the two is found, signed and sealed with keys derived from
    /// it (`helio_nat::keys`); no other client has it.
    pub rendezvous_secret: Option<[u8; 32]>,
    /// Client to host only: the identity pairing is an AI agent's, which the
    /// host holds to its agent rules (see docs/ai-agents.md). Sealed with
    /// the PIN's key, so only the device the user typed the PIN for says so.
    pub agent: bool,
}

/// Says whether there is a secret, never what it is: what is printed may
/// end up in a log.
impl std::fmt::Debug for Extras {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Extras")
            .field("rendezvous_secret", &self.rendezvous_secret.map(|_| ".."))
            .field("agent", &self.agent)
            .finish()
    }
}

impl Extras {
    fn into_sealed(self, name: &str, id: &PublicIdentity, port: Option<u16>) -> Sealed {
        let (x25519, mlkem) = id.to_b64();
        Sealed {
            name: name.to_string(),
            x25519,
            mlkem,
            port,
            rendezvous_secret: self.rendezvous_secret.map(|k| b64().encode(k)),
            agent: self.agent,
        }
    }

    fn from_sealed(s: &Sealed) -> Result<Extras, PairError> {
        let rendezvous_secret = match &s.rendezvous_secret {
            None => None,
            Some(t) => {
                let raw = Zeroizing::new(
                    b64()
                        .decode(t)
                        .map_err(|_| PairError::Protocol("bad rendezvous secret".into()))?,
                );
                let key: [u8; 32] = raw
                    .as_slice()
                    .try_into()
                    .map_err(|_| PairError::Protocol("bad rendezvous secret".into()))?;
                Some(key)
            }
        };
        Ok(Extras {
            rendezvous_secret,
            agent: s.agent,
        })
    }
}

pub fn write_msg(s: &mut impl Write, m: &Msg) -> Result<(), PairError> {
    let body = serde_json::to_vec(m).map_err(|e| PairError::Protocol(e.to_string()))?;
    if body.len() > MAX_FRAME {
        return Err(PairError::Protocol(format!(
            "frame of {} bytes",
            body.len()
        )));
    }
    s.write_all(&(body.len() as u32).to_be_bytes())?;
    s.write_all(&body)?;
    s.flush()?;
    Ok(())
}

/// Wait for the next frame from the host until `deadline`, using `mio::Poll`
/// and `mio::Waker` so cancellation wakes immediately on macOS, Linux and
/// Windows without polling. On Windows, `TcpStream::shutdown` alone does not
/// interrupt a concurrent synchronous `recv` until `FIN_WAIT_2` (~120 s).
fn wait_for_msg(
    stream: &mut TcpStream,
    poll: &mut mio::Poll,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<Msg, PairError> {
    let mut events = mio::Events::with_capacity(4);
    loop {
        if cancel.is_cancelled() {
            return Err(PairError::Cancelled);
        }
        stream.set_nonblocking(true)?;
        let ready = match stream.peek(&mut [0u8; 1]) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(e) => {
                let _ = stream.set_nonblocking(false);
                return Err(PairError::Io(e));
            }
        };
        if ready {
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(IO_TIMEOUT))?;
            return read_msg(stream);
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                let _ = stream.set_nonblocking(false);
                PairError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timed out waiting for the host",
                ))
            })?;
        let mut mio_stream = mio::net::TcpStream::from_std(stream.try_clone()?);
        poll.registry()
            .register(&mut mio_stream, STREAM_TOKEN, mio::Interest::READABLE)?;
        let polled = poll.poll(&mut events, Some(left));
        let _ = poll.registry().deregister(&mut mio_stream);
        drop(mio_stream);
        stream.set_nonblocking(false)?;
        match polled {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(PairError::Io(e)),
        }
    }
}

pub fn read_msg(s: &mut impl Read) -> Result<Msg, PairError> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(PairError::Protocol(format!("frame of {len} bytes")));
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| PairError::Protocol(e.to_string()))
}

struct Keys {
    confirm: [u8; 32],
    seal: [u8; 32],
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.confirm.zeroize();
        self.seal.zeroize();
    }
}

/// The pairing's keys, from both secrets (SPAKE2 and ML-KEM-768) bound to the
/// exchange transcript hash so neither `confirm` nor `seal` can be separated
/// from the public messages and KEM ciphertext.
fn derive(spake: &[u8], kem: &[u8], transcript: &[u8; 32]) -> Keys {
    let ikm = Zeroizing::new([spake, kem].concat());
    let hk = hkdf::Hkdf::<Sha256>::new(Some(b"helio pairing: SPAKE2 + ML-KEM-768"), &ikm);
    let mut confirm = [0u8; 32];
    let mut seal = [0u8; 32];
    hk.expand_multi_info(&[b"confirm", transcript], &mut confirm)
        .expect("32 bytes is a valid length");
    hk.expand_multi_info(&[b"seal", transcript], &mut seal)
        .expect("32 bytes is a valid length");
    Keys { confirm, seal }
}

/// What both sides said, in order: both the key derivation and the
/// confirmation cover all of it.
struct Transcript<'a> {
    msg_a: &'a [u8],
    msg_b: &'a [u8],
    kem_key: &'a [u8],
    kem_ct: &'a [u8],
}

impl Transcript<'_> {
    fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        for part in [self.msg_a, self.msg_b, self.kem_key, self.kem_ct] {
            // Length-prefixed: no two transcripts read the same.
            h.update((part.len() as u32).to_be_bytes());
            h.update(part);
        }
        h.finalize().into()
    }

    fn mac(&self, keys: &Keys, who: &[u8]) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&keys.confirm).expect("any key length");
        for part in [who, self.msg_a, self.msg_b, self.kem_key, self.kem_ct] {
            // Length-prefixed: no two transcripts read the same.
            mac.update(&(part.len() as u32).to_be_bytes());
            mac.update(part);
        }
        mac
    }
}

fn confirm_tag(keys: &Keys, who: &[u8], t: &Transcript) -> Vec<u8> {
    t.mac(keys, who).finalize().into_bytes().to_vec()
}

fn verify_tag(keys: &Keys, who: &[u8], t: &Transcript, tag: &[u8]) -> bool {
    t.mac(keys, who).verify_slice(tag).is_ok()
}

fn kem_key(bytes: &[u8]) -> Result<EncapsulationKey768, PairError> {
    let bytes: [u8; KEM_KEY_LEN] = bytes
        .try_into()
        .map_err(|_| PairError::Protocol("bad ML-KEM key".into()))?;
    EncapsulationKey768::new((&bytes).into())
        .map_err(|_| PairError::Protocol("bad ML-KEM key".into()))
}

// Each direction seals exactly once under a key unique to this pairing, so a
// fixed per-direction nonce never repeats. The transcript hash is bound as AAD.
fn seal(keys: &Keys, direction: u8, aad: &[u8; 32], s: &Sealed) -> String {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&keys.seal));
    let mut nonce = [0u8; 12];
    nonce[0] = direction;
    let plain = Zeroizing::new(serde_json::to_vec(s).expect("serializable"));
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plain.as_ref(),
                aad,
            },
        )
        .expect("encryption cannot fail");
    b64().encode(sealed)
}

fn open(keys: &Keys, direction: u8, aad: &[u8; 32], text: &str) -> Result<Sealed, PairError> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&keys.seal));
    let mut nonce = [0u8; 12];
    nonce[0] = direction;
    let raw = b64()
        .decode(text)
        .map_err(|_| PairError::Protocol("bad base64".into()))?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: raw.as_ref(),
                    aad,
                },
            )
            .map_err(|_| PairError::Protocol("sealed identity failed to open".into()))?,
    );
    serde_json::from_slice(&plain).map_err(|e| PairError::Protocol(e.to_string()))
}

fn public_of(s: &Sealed) -> Result<PublicIdentity, PairError> {
    PublicIdentity::from_b64(&s.x25519, &s.mlkem).map_err(|e| PairError::Protocol(e.to_string()))
}

/// A device's name as the host's prompt shows it: nothing that rearranges
/// or breaks the text around it, 64 at most.
fn shown_name(name: &str) -> String {
    name.chars()
        .filter(|&c| !c.is_control() && !rearranges_text(c))
        .take(64)
        .collect()
}

/// The bidirectional controls (Unicode's UAX #9) and the line and paragraph
/// separators, which are not in Unicode's control category and which
/// `char::is_control` leaves in: unseen, they make a name read otherwise
/// than its characters run. The joiners stay: emoji and several scripts
/// need them, and they reorder nothing.
fn rearranges_text(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// A uniform random 4-digit PIN, as Moonlight shows.
pub fn new_pin() -> String {
    // Reject the tail above the largest multiple of 10,000 so every PIN is
    // equally likely.
    const LIMIT: u32 = (u32::MAX / 10_000) * 10_000;
    loop {
        let n = rand_core::RngCore::next_u32(&mut rand_core::OsRng);
        if n < LIMIT {
            return format!("{:04}", n % 10_000);
        }
    }
}

const CLIENT_ID: &[u8] = b"helio client";
const HOST_ID: &[u8] = b"helio host";

/// What the client learns from a successful pairing.
#[derive(Debug, Clone)]
pub struct PairedHost {
    pub name: String,
    /// The host's WireGuard tunnel UDP port, authenticated in `Msg::Welcome`.
    pub port: u16,
    pub public: PublicIdentity,
    pub extras: Extras,
}

/// Stops a client's pairing from another thread: wakes the event wait and
/// closes the connection, so the host drops the request from its list.
#[derive(Clone, Default)]
pub struct Cancel {
    cancelled: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Arc<mio::Waker>>>>,
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(w) = self.waker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = w.wake();
        }
        if let Some(s) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Client side. Blocks until the user has typed `pin` on the host (or it
/// fails). `on_waiting` fires once the host is showing its PIN prompt.
pub fn pair_client(
    addr: SocketAddr,
    client_name: &str,
    identity: &PublicIdentity,
    pin: &str,
    on_waiting: impl FnOnce(),
) -> Result<PairedHost, PairError> {
    pair_client_with(
        addr,
        client_name,
        identity,
        &Extras::default(),
        pin,
        &Cancel::default(),
        on_waiting,
    )
}

/// [`pair_client`], sending `extras` and stoppable with `cancel`.
pub fn pair_client_with(
    addr: SocketAddr,
    client_name: &str,
    identity: &PublicIdentity,
    extras: &Extras,
    pin: &str,
    cancel: &Cancel,
    on_waiting: impl FnOnce(),
) -> Result<PairedHost, PairError> {
    let result = pair_inner(addr, client_name, identity, extras, pin, cancel, on_waiting);
    *cancel.waker.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *cancel.stream.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if cancel.is_cancelled() {
        return Err(PairError::Cancelled);
    }
    result
}

fn pair_inner(
    addr: SocketAddr,
    client_name: &str,
    identity: &PublicIdentity,
    extras: &Extras,
    pin: &str,
    cancel: &Cancel,
    on_waiting: impl FnOnce(),
) -> Result<PairedHost, PairError> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    let mut poll = mio::Poll::new()?;
    let waker = Arc::new(mio::Waker::new(poll.registry(), WAKE_TOKEN)?);
    *cancel.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(waker);
    *cancel.stream.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.try_clone()?);
    if cancel.is_cancelled() {
        return Err(PairError::Cancelled);
    }
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    let (state, msg_a) = Spake2::<Ed25519Group>::start_a(
        &Password::new(pin.as_bytes()),
        &Identity::new(CLIENT_ID),
        &Identity::new(HOST_ID),
    );
    // This pairing's own ML-KEM key: used once, then gone.
    let (dk, ek) = MlKem768::generate_keypair();
    let kem_key = ek.to_bytes().to_vec();
    write_msg(
        &mut s,
        &Msg::Hello {
            name: client_name.to_string(),
            spake: b64().encode(&msg_a),
            agent: extras.agent,
            kem: b64().encode(&kem_key),
        },
    )?;

    let deadline = Instant::now() + PIN_TIMEOUT + Duration::from_secs(30);
    let mut on_waiting = Some(on_waiting);
    let (msg_b, host_confirm, kem_ct) = loop {
        match wait_for_msg(&mut s, &mut poll, deadline, cancel)? {
            Msg::Waiting => {
                // The host sends `Waiting` once; rejecting repeats stops a
                // peer from keeping this connection open past `PIN_TIMEOUT`.
                let Some(f) = on_waiting.take() else {
                    return Err(PairError::Protocol("duplicate waiting message".into()));
                };
                f();
            }
            Msg::Challenge {
                spake,
                confirm,
                kem,
            } => {
                let b = b64()
                    .decode(spake)
                    .map_err(|_| PairError::Protocol("bad base64".into()))?;
                let c = b64()
                    .decode(confirm)
                    .map_err(|_| PairError::Protocol("bad base64".into()))?;
                let k = b64()
                    .decode(kem)
                    .map_err(|_| PairError::Protocol("bad base64".into()))?;
                break (b, c, k);
            }
            Msg::Refused { reason } => return Err(PairError::Refused(reason)),
            other => return Err(PairError::Protocol(format!("unexpected {other:?}"))),
        }
    };
    let shared = Zeroizing::new(state.finish(&msg_b).map_err(|_| PairError::WrongPin)?);
    let ct: [u8; KEM_CT_LEN] = kem_ct
        .as_slice()
        .try_into()
        .map_err(|_| PairError::Protocol("bad ML-KEM ciphertext".into()))?;
    let kem_shared: Zeroizing<[u8; 32]> = Zeroizing::new(dk.decapsulate(&ct.into()).into());
    let t = Transcript {
        msg_a: &msg_a,
        msg_b: &msg_b,
        kem_key: &kem_key,
        kem_ct: &kem_ct,
    };
    let transcript_hash = t.digest();
    let keys = derive(&shared, &*kem_shared, &transcript_hash);
    if !verify_tag(&keys, HOST_ID, &t, &host_confirm) {
        return Err(PairError::WrongPin);
    }
    let proof = Msg::Proof {
        confirm: b64().encode(confirm_tag(&keys, CLIENT_ID, &t)),
        sealed: seal(
            &keys,
            0,
            &transcript_hash,
            &extras.into_sealed(client_name, identity, None),
        ),
    };
    write_msg(&mut s, &proof)?;
    s.set_read_timeout(Some(IO_TIMEOUT))?;
    match read_msg(&mut s)? {
        Msg::Welcome { sealed } => {
            let host = open(&keys, 1, &transcript_hash, &sealed)?;
            let port = host
                .port
                .ok_or_else(|| PairError::Protocol("missing host port".into()))?;
            Ok(PairedHost {
                public: public_of(&host)?,
                extras: Extras::from_sealed(&host)?,
                name: shown_name(&host.name),
                port,
            })
        }
        Msg::Refused { reason } => Err(PairError::Refused(reason)),
        other => Err(PairError::Protocol(format!("unexpected {other:?}"))),
    }
}

/// Ask a host for its name and id (no pairing, no secrets).
pub fn host_info(addr: SocketAddr) -> Result<(String, String, String, u16), PairError> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    write_msg(&mut s, &Msg::Info)?;
    match read_msg(&mut s)? {
        Msg::HostInfo {
            name,
            id,
            version,
            port,
        } => Ok((name, id, version, port)),
        other => Err(PairError::Protocol(format!("unexpected {other:?}"))),
    }
}

/// Host side: a client asking to pair, waiting for the PIN.
pub struct PairRequest {
    pub client_name: String,
    /// The client says it is an AI agent (for the prompt; `verify` pairs
    /// only if the sealed extras say the same).
    pub agent: bool,
    pub peer: SocketAddr,
    stream: TcpStream,
    msg_a: Vec<u8>,
    kem_key: Vec<u8>,
}

/// Host side after the PIN and sealed client identity have both been verified,
/// ready for the host to persist the client and then send `Msg::Welcome` (or
/// `Msg::Refused` if saving failed).
pub struct VerifiedClient {
    pub client_name: String,
    pub public: PublicIdentity,
    pub extras: Extras,
    stream: TcpStream,
    keys: Keys,
    transcript_hash: [u8; 32],
}

pub enum Incoming {
    /// Answered already; nothing else to do.
    Info,
    Pair(PairRequest),
}

pub struct HostDescription {
    pub name: String,
    pub id: String,
    pub version: String,
    pub port: u16,
}

/// Read a new connection's first message. `Info` is answered here; a pairing
/// request is returned after telling the client the prompt is up.
pub fn accept(mut stream: TcpStream, me: &HostDescription) -> Result<Incoming, PairError> {
    let peer = stream.peer_addr()?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    match read_msg(&mut stream)? {
        Msg::Info => {
            write_msg(
                &mut stream,
                &Msg::HostInfo {
                    name: me.name.clone(),
                    id: me.id.clone(),
                    version: me.version.clone(),
                    port: me.port,
                },
            )?;
            Ok(Incoming::Info)
        }
        Msg::Hello {
            name,
            spake,
            agent,
            kem,
        } => {
            let msg_a = b64()
                .decode(spake)
                .map_err(|_| PairError::Protocol("bad base64".into()))?;
            let kem_key = b64()
                .decode(kem)
                .map_err(|_| PairError::Protocol("bad base64".into()))?;
            if let Err(e) = self::kem_key(&kem_key) {
                let _ = stream.set_write_timeout(Some(REFUSE_TIMEOUT));
                let _ = write_msg(
                    &mut stream,
                    &Msg::Refused {
                        reason: "the pairing request is malformed".into(),
                    },
                );
                return Err(e);
            }
            let name = shown_name(&name);
            write_msg(&mut stream, &Msg::Waiting)?;
            Ok(Incoming::Pair(PairRequest {
                client_name: name,
                agent,
                peer,
                stream,
                msg_a,
                kem_key,
            }))
        }
        other => Err(PairError::Protocol(format!("unexpected {other:?}"))),
    }
}

impl PairRequest {
    /// Whether the client is still connected (it hangs up when it cancels).
    pub fn is_alive(&self) -> bool {
        if self.stream.set_nonblocking(true).is_err() {
            return false;
        }
        let r = self.stream.peek(&mut [0u8; 1]);
        let _ = self.stream.set_nonblocking(false);
        match r {
            Ok(0) => false,
            Ok(_) => true,
            Err(e) => e.kind() == std::io::ErrorKind::WouldBlock,
        }
    }

    /// Refuse without a PIN (the user declined, or it timed out).
    pub fn refuse(mut self, reason: &str) {
        let _ = self.stream.set_write_timeout(Some(REFUSE_TIMEOUT));
        let _ = write_msg(
            &mut self.stream,
            &Msg::Refused {
                reason: reason.to_string(),
            },
        );
    }

    /// Verify the PIN and open the client's sealed identity without sending
    /// `Msg::Welcome` yet, so the host can persist the client before telling
    /// it pairing succeeded.
    pub fn verify(mut self, pin: &str) -> Result<VerifiedClient, PairError> {
        let (state, msg_b) = Spake2::<Ed25519Group>::start_b(
            &Password::new(pin.trim().as_bytes()),
            &Identity::new(CLIENT_ID),
            &Identity::new(HOST_ID),
        );
        let shared = Zeroizing::new(state.finish(&self.msg_a).map_err(|_| PairError::WrongPin)?);
        let (ct, kem_shared) = kem_key(&self.kem_key)?.encapsulate();
        let kem_shared: Zeroizing<[u8; 32]> = Zeroizing::new(kem_shared.into());
        let kem_ct = ct.to_vec();
        let t = Transcript {
            msg_a: &self.msg_a,
            msg_b: &msg_b,
            kem_key: &self.kem_key,
            kem_ct: &kem_ct,
        };
        let transcript_hash = t.digest();
        let keys = derive(&shared, &*kem_shared, &transcript_hash);
        self.stream.set_write_timeout(Some(IO_TIMEOUT))?;
        write_msg(
            &mut self.stream,
            &Msg::Challenge {
                spake: b64().encode(&msg_b),
                confirm: b64().encode(confirm_tag(&keys, HOST_ID, &t)),
                kem: b64().encode(&kem_ct),
            },
        )?;
        self.stream.set_read_timeout(Some(IO_TIMEOUT))?;
        let (confirm, sealed) = match read_msg(&mut self.stream) {
            Ok(Msg::Proof { confirm, sealed }) => (confirm, sealed),
            // A client whose PIN differs rejects our confirmation and hangs up.
            Ok(_) | Err(PairError::Io(_)) => return Err(PairError::WrongPin),
            Err(e) => return Err(e),
        };
        let tag = b64()
            .decode(confirm)
            .map_err(|_| PairError::Protocol("bad base64".into()))?;
        if !verify_tag(&keys, CLIENT_ID, &t, &tag) {
            return Err(PairError::WrongPin);
        }
        let client = open(&keys, 0, &transcript_hash, &sealed)?;
        let public = public_of(&client)?;
        // The prompt showed the Hello, which is not sealed: someone on the
        // way could have changed it (a person's device shown, an agent
        // recorded). What the person typing the PIN saw must be what the
        // device says under the PIN's key, or nothing is paired.
        if client.agent != self.agent || shown_name(&client.name) != self.client_name {
            let _ = self.stream.set_write_timeout(Some(REFUSE_TIMEOUT));
            let _ = write_msg(
                &mut self.stream,
                &Msg::Refused {
                    reason: "The pairing request changed on its way to the host. Pair again, \
                        on a network you trust."
                        .into(),
                },
            );
            return Err(PairError::Protocol(
                "the request the host showed is not the one the device sealed".into(),
            ));
        }
        let extras = Extras::from_sealed(&client)?;
        Ok(VerifiedClient {
            client_name: self.client_name,
            public,
            extras,
            stream: self.stream,
            keys,
            transcript_hash,
        })
    }

    /// Finish with the PIN the user typed, sending `host_port` and `extras`
    /// (the client's rendezvous secret). Returns the client's name, keys and
    /// extras.
    pub fn complete(
        self,
        pin: &str,
        host_name: &str,
        host_port: u16,
        host: &PublicIdentity,
        extras: &Extras,
    ) -> Result<(String, PublicIdentity, Extras), PairError> {
        let verified = self.verify(pin)?;
        let result = (
            verified.client_name.clone(),
            verified.public.clone(),
            verified.extras,
        );
        verified.welcome(host_name, host_port, host, extras)?;
        Ok(result)
    }
}

impl VerifiedClient {
    /// Send the host's sealed identity, tunnel port and rendezvous secret.
    pub fn welcome(
        mut self,
        host_name: &str,
        host_port: u16,
        host: &PublicIdentity,
        extras: &Extras,
    ) -> Result<(), PairError> {
        self.stream.set_write_timeout(Some(IO_TIMEOUT))?;
        write_msg(
            &mut self.stream,
            &Msg::Welcome {
                sealed: seal(
                    &self.keys,
                    1,
                    &self.transcript_hash,
                    &extras.into_sealed(host_name, host, Some(host_port)),
                ),
            },
        )
    }

    /// Tell the client pairing failed (for example when saving it failed).
    pub fn refuse(mut self, reason: &str) {
        let _ = self.stream.set_write_timeout(Some(REFUSE_TIMEOUT));
        let _ = write_msg(
            &mut self.stream,
            &Msg::Refused {
                reason: reason.to_string(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helio_transport::Identity as Keys2;
    use std::net::TcpListener;

    #[test]
    fn a_name_cannot_rearrange_itself_at_the_prompt() {
        for c in [
            '\u{061c}', '\u{200e}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202b}',
            '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ] {
            assert_eq!(
                shown_name(&format!("Ana{c}'s laptop")),
                "Ana's laptop",
                "U+{:04X}",
                c as u32
            );
        }
    }

    #[test]
    fn a_name_keeps_its_own_writing_and_emoji() {
        for name in [
            "Ana's laptop",
            "\u{05d3}\u{05e0}\u{05d4}", // Hebrew: right to left by itself
            "\u{0645}\u{0646}\u{0649}", // Arabic
            "\u{0645}\u{06cc}\u{200c}\u{062e}", // Persian, with its zero-width non-joiner
            "\u{1f469}\u{200d}\u{1f4bb} laptop", // An emoji joined by a zero-width joiner
        ] {
            assert_eq!(shown_name(name), name);
        }
    }

    #[test]
    fn a_name_loses_its_control_characters_and_stops_at_64() {
        assert_eq!(shown_name("Ana\n\u{1b}[2J"), "Ana[2J");
        assert_eq!(shown_name(&"a".repeat(65)).chars().count(), 64);
        // Counted after: what is removed takes up none of the 64.
        assert_eq!(
            shown_name(&format!("{}{}", "\u{202e}".repeat(10), "a".repeat(64))),
            "a".repeat(64)
        );
    }

    type HostResult = Result<(String, PublicIdentity, Extras), PairError>;

    const HOST_EXTRAS: Extras = Extras {
        rendezvous_secret: Some([9; 32]),
        agent: false,
    };

    fn host_thread(
        pin: &'static str,
    ) -> (
        SocketAddr,
        std::thread::JoinHandle<HostResult>,
        PublicIdentity,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let host = Keys2::generate().public().clone();
        let h = host.clone();
        let t = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let me = HostDescription {
                name: "box".into(),
                id: "id".into(),
                version: "3".into(),
                port: 47800,
            };
            match accept(stream, &me)? {
                Incoming::Pair(req) => {
                    assert_eq!(req.client_name, "mac");
                    req.complete(pin, "box", me.port, &h, &HOST_EXTRAS)
                }
                Incoming::Info => unreachable!(),
            }
        });
        (addr, t, host)
    }

    #[test]
    fn matching_pins_exchange_both_identities() {
        let (addr, host, host_public) = host_thread("4821");
        let client = Keys2::generate().public().clone();
        let mut waited = false;
        let mine = Extras {
            rendezvous_secret: None,
            agent: false,
        };
        let paired = pair_client_with(
            addr,
            "mac",
            &client,
            &mine,
            "4821",
            &Cancel::default(),
            || waited = true,
        )
        .unwrap();
        assert!(waited);
        assert_eq!(paired.name, "box");
        assert_eq!(paired.port, 47800);
        assert_eq!(paired.public, host_public);
        assert_eq!(
            paired.extras, HOST_EXTRAS,
            "the client learns its rendezvous secret"
        );
        let (name, got, extras) = host.join().unwrap().unwrap();
        assert_eq!(name, "mac");
        assert_eq!(got, client);
        assert_eq!(extras, mine);
    }

    #[test]
    fn an_agent_says_so_sealed() {
        let (addr, host, _) = host_thread("1111");
        let client = Keys2::generate().public().clone();
        let mine = Extras {
            rendezvous_secret: None,
            agent: true,
        };
        pair_client_with(
            addr,
            "mac",
            &client,
            &mine,
            "1111",
            &Cancel::default(),
            || {},
        )
        .unwrap();
        let (_, _, extras) = host.join().unwrap().unwrap();
        assert!(extras.agent);
    }

    #[test]
    fn a_wrong_pin_pairs_nobody() {
        let (addr, host, _) = host_thread("0000");
        let client = Keys2::generate().public().clone();
        let r = pair_client(addr, "mac", &client, "4821", || {});
        assert!(matches!(r, Err(PairError::WrongPin)), "{r:?}");
        assert!(matches!(host.join().unwrap(), Err(PairError::WrongPin)));
    }

    /// Between client and host, changing the ML-KEM ciphertext on its way:
    /// the keys then differ, so the confirmation fails.
    #[test]
    fn a_changed_ciphertext_pairs_nobody() {
        let (host_addr, host, _) = host_thread("4821");
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut c, _) = proxy.accept().unwrap();
            let mut h = TcpStream::connect(host_addr).unwrap();
            let hello = read_msg(&mut c).unwrap();
            write_msg(&mut h, &hello).unwrap();
            loop {
                let Ok(msg) = read_msg(&mut h) else { return };
                let msg = match msg {
                    Msg::Challenge {
                        spake,
                        confirm,
                        kem,
                    } => {
                        let mut ct = b64().decode(kem).unwrap();
                        ct[0] ^= 1;
                        Msg::Challenge {
                            spake,
                            confirm,
                            kem: b64().encode(ct),
                        }
                    }
                    m => m,
                };
                let challenge = matches!(msg, Msg::Challenge { .. });
                if write_msg(&mut c, &msg).is_err() {
                    return;
                }
                if challenge {
                    // Whatever the client says next goes on to the host.
                    match read_msg(&mut c) {
                        Ok(m) => {
                            let _ = write_msg(&mut h, &m);
                        }
                        Err(_) => return,
                    }
                }
            }
        });
        let client = Keys2::generate().public().clone();
        let r = pair_client(proxy_addr, "mac", &client, "4821", || {});
        assert!(matches!(r, Err(PairError::WrongPin)), "{r:?}");
        assert!(host.join().unwrap().is_err());
    }

    /// A relay that changes the client's Hello (what the host's prompt
    /// shows), then passes everything on unchanged.
    fn relay_changing_hello(host: SocketAddr, change: fn(Msg) -> Msg) -> SocketAddr {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = proxy.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut c, _) = proxy.accept().unwrap();
            let mut h = TcpStream::connect(host).unwrap();
            let hello = read_msg(&mut c).unwrap();
            write_msg(&mut h, &change(hello)).unwrap();
            let (mut c2, mut h2) = (c.try_clone().unwrap(), h.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut h2, &mut c2));
            let _ = std::io::copy(&mut c, &mut h);
        });
        addr
    }

    type Shown = (String, bool);

    /// The host side for a relayed pairing: what its prompt showed (name,
    /// agent), and how completing it went.
    fn host_showing(
        pin: &'static str,
    ) -> (SocketAddr, std::thread::JoinHandle<(Shown, HostResult)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let me = HostDescription {
                name: "box".into(),
                id: "id".into(),
                version: "3".into(),
                port: 47800,
            };
            let Ok(Incoming::Pair(req)) = accept(stream, &me) else {
                panic!("expected a pairing request")
            };
            let shown = (req.client_name.clone(), req.agent);
            let host = Keys2::generate().public().clone();
            (
                shown,
                req.complete(pin, "box", me.port, &host, &HOST_EXTRAS),
            )
        });
        (addr, t)
    }

    fn pair_through(relay: SocketAddr, name: &str, agent: bool) -> Result<PairedHost, PairError> {
        let client = Keys2::generate().public().clone();
        let extras = Extras {
            agent,
            ..Extras::default()
        };
        pair_client_with(
            relay,
            name,
            &client,
            &extras,
            "4821",
            &Cancel::default(),
            || {},
        )
    }

    /// The Hello with `name` and `agent` in place of what the client said.
    fn hello_as(m: Msg, name: Option<&str>, agent: bool) -> Msg {
        match m {
            Msg::Hello {
                name: said,
                spake,
                kem,
                ..
            } => Msg::Hello {
                name: name.map_or(said, str::to_string),
                spake,
                agent,
                kem,
            },
            m => m,
        }
    }

    /// What the person typing the PIN was shown is what the host records,
    /// or nothing is: a Hello changed on its way (it is not sealed) cannot
    /// pair an agent shown as a person's device, or the reverse.
    #[test]
    fn a_hello_changed_on_the_way_pairs_nothing() {
        // How the relay changes the Hello, whether the device is an agent,
        // and what the host's prompt then shows.
        type Case = (fn(Msg) -> Msg, bool, (&'static str, bool));
        let cases: [Case; 3] = [
            (
                |m| hello_as(m, Some("Living Room TV"), false),
                true,
                ("Living Room TV", false),
            ),
            (|m| hello_as(m, None, true), false, ("bot", true)),
            (
                |m| hello_as(m, Some("Living Room TV"), false),
                false,
                ("Living Room TV", false),
            ),
        ];
        for (change, agent, shown) in cases {
            let (host_addr, host) = host_showing("4821");
            let relay = relay_changing_hello(host_addr, change);
            let client = pair_through(relay, "bot", agent);
            let ((name, was_agent), done) = host.join().unwrap();
            assert_eq!((name.as_str(), was_agent), shown);
            assert!(done.is_err(), "the host recorded {done:?}");
            assert!(
                matches!(client, Err(PairError::Refused(_))),
                "the client was told {client:?}"
            );
        }
        // Unchanged, the same relay pairs.
        let (host_addr, host) = host_showing("4821");
        let relay = relay_changing_hello(host_addr, |m| m);
        pair_through(relay, "bot", true).unwrap();
        let ((_, shown_agent), done) = host.join().unwrap();
        assert!(shown_agent && done.unwrap().2.agent);
    }

    #[test]
    fn both_secrets_and_transcript_make_the_keys() {
        let t1 = [7; 32];
        let t2 = [8; 32];
        let a = derive(&[1; 32], &[2; 32], &t1);
        let b = derive(&[1; 32], &[3; 32], &t1);
        assert_ne!(a.seal, b.seal, "the ML-KEM secret changes the keys");
        assert_ne!(
            a.confirm,
            derive(&[4; 32], &[2; 32], &t1).confirm,
            "and so does SPAKE2's"
        );
        let c = derive(&[1; 32], &[2; 32], &t2);
        assert_ne!(a.confirm, c.confirm, "and so does the transcript");
        assert_ne!(a.seal, c.seal, "and the sealing key binds the transcript");

        let id = Keys2::generate().public().clone();
        let sealed = seal(
            &a,
            0,
            &t1,
            &Extras::default().into_sealed("mac", &id, Some(47800)),
        );
        assert!(open(&a, 0, &t1, &sealed).is_ok());
        assert!(
            open(&a, 0, &t2, &sealed).is_err(),
            "a different transcript AAD must fail AEAD verification"
        );
    }

    #[test]
    fn a_duplicate_waiting_message_is_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_msg(&mut s).unwrap();
            write_msg(&mut s, &Msg::Waiting).unwrap();
            write_msg(&mut s, &Msg::Waiting).unwrap();
        });
        let client = Keys2::generate().public().clone();
        let r = pair_client(addr, "mac", &client, "4821", || {});
        assert!(matches!(r, Err(PairError::Protocol(_))), "{r:?}");
        peer.join().unwrap();
    }

    #[test]
    fn a_malformed_rendezvous_secret_fails_instead_of_dropping() {
        let id = Keys2::generate().public().clone();
        let mut s = Extras::default().into_sealed("box", &id, Some(47800));
        s.rendezvous_secret = Some("not-valid-base64!!!".into());
        assert!(matches!(
            Extras::from_sealed(&s),
            Err(PairError::Protocol(_))
        ));
        s.rendezvous_secret = Some(b64().encode([1u8; 16]));
        assert!(matches!(
            Extras::from_sealed(&s),
            Err(PairError::Protocol(_))
        ));
    }

    #[test]
    fn a_verified_client_can_be_refused_before_welcome() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let host = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let me = HostDescription {
                name: "box".into(),
                id: "id".into(),
                version: "3".into(),
                port: 47800,
            };
            let Ok(Incoming::Pair(req)) = accept(stream, &me) else {
                panic!("expected a pairing request")
            };
            let verified = req.verify("4821").unwrap();
            assert_eq!(verified.client_name, "mac");
            verified.refuse("disk full");
        });
        let client = Keys2::generate().public().clone();
        let r = pair_client(addr, "mac", &client, "4821", || {});
        assert!(
            matches!(r, Err(PairError::Refused(ref m)) if m == "disk full"),
            "{r:?}"
        );
        host.join().unwrap();
    }

    #[test]
    fn an_oversized_outbound_frame_is_rejected() {
        let mut buf = Vec::new();
        let big = Msg::Refused {
            reason: "x".repeat(MAX_FRAME + 1),
        };
        assert!(matches!(
            write_msg(&mut buf, &big),
            Err(PairError::Protocol(_))
        ));
        assert!(buf.is_empty());
    }

    #[test]
    fn info_needs_no_pairing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let me = HostDescription {
                name: "box".into(),
                id: "abc".into(),
                version: "3".into(),
                port: 47800,
            };
            let _ = accept(s, &me);
        });
        let (name, id, _, port) = host_info(addr).unwrap();
        assert_eq!((name.as_str(), id.as_str(), port), ("box", "abc", 47800));
    }

    #[test]
    fn a_cancelled_client_is_seen_as_gone_by_the_host() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = Cancel::default();
        let client = {
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                let id = helio_transport::Identity::generate();
                pair_client_with(
                    addr,
                    "laptop",
                    id.public(),
                    &Extras::default(),
                    "1234",
                    &cancel,
                    || {},
                )
            })
        };
        let (stream, _) = listener.accept().unwrap();
        let me = HostDescription {
            name: "h".into(),
            id: "x".into(),
            version: "0".into(),
            port: 1,
        };
        let Ok(Incoming::Pair(req)) = accept(stream, &me) else {
            panic!("expected a pairing request")
        };
        assert!(req.is_alive());
        let cancelled_at = std::time::Instant::now();
        cancel.cancel();
        assert!(matches!(client.join().unwrap(), Err(PairError::Cancelled)));
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(5),
            "cancelling hung for {:?}",
            cancelled_at.elapsed()
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while req.is_alive() {
            assert!(
                std::time::Instant::now() < deadline,
                "host still thinks the client is there"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
