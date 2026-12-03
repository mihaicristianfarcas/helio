//! An agent's session with a host: the same stream a person gets (tunnel,
//! loss recovery, input), but as this device's agent identity and without a
//! window -- pictures decoded into memory for screenshots.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use helio_client::input::InputSender;
use helio_client::stats::{Stats, StatsCollector};
use helio_client::store::{self, Hosts, KnownHost};
use helio_client::stream::{ControlSender, Event, Stream, StreamSettings};
use helio_proto::control::{self, AgentState, SessionAck};
use parking_lot::{Condvar, Mutex};

use crate::decode::{FrameStore, HeadlessVideo};

/// What an agent's session asks for.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HeadlessOptions {
    /// The host's display is made this size (a Windows or Mac host), so
    /// screenshots, the display and clicks share one coordinate space.
    pub width: u16,
    pub height: u16,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// Only the internet path (tests).
    pub wan_only: bool,
    /// Keep the host's own monitors on beside the agent's display.
    pub keep_host_displays: bool,
}

impl Default for HeadlessOptions {
    fn default() -> Self {
        // 1280x800: what Anthropic and OpenAI suggest for computer use, small
        // enough for a model to read whole, big enough for real apps.
        HeadlessOptions {
            width: 1280,
            height: 800,
            fps: 30,
            bitrate_kbps: 12_000,
            wan_only: false,
            keep_host_displays: false,
        }
    }
}

/// What the stream said about itself.
#[derive(Default)]
struct Seen {
    ack: Option<SessionAck>,
    agent: Option<AgentState>,
    /// Why it ended (and whether that was an error).
    ended: Option<(String, bool)>,
    status: Option<String>,
    warning: Option<String>,
    /// What the agent may do on the host (`permission::*`; 0: not said).
    permissions: u16,
    /// Called when `agent` or `ended` changes (wakes a UI without polling).
    on_change: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Wakes a thread parked in [`HeadlessSession::wait_seen`].
#[derive(Clone)]
pub struct SessionWaker(Arc<(Mutex<Seen>, Condvar)>);

impl SessionWaker {
    pub fn wake(&self) {
        // Lock briefly so a waiter checking external state (such as `Waits`)
        // under the same mutex cannot miss this notification.
        let _guard = self.0 .0.lock();
        self.0 .1.notify_all();
    }
}

pub struct HeadlessSession {
    stream: Stream,
    pub frames: Arc<FrameStore>,
    seen: Arc<(Mutex<Seen>, Condvar)>,
    stats: Arc<StatsCollector>,
    pub host_name: String,
    pub host_os: u8,
}

/// The tunnel's handshake got no answer, as this device's agent: Helio Host is
/// off, or no longer has the agent paired (removed in Helio Host, or the host's
/// pairings lost), which Helio's own pairing with it says nothing about.
fn no_answer(host: &str) -> String {
    format!(
        "{host} did not answer this device's AI agent. Either Helio Host is not running there, or it \
            no longer has the agent paired: pair it again with Allow… on Helio's Agents page (or \
            `helio pair-agent {host}`), and type the PIN on the host, in Helio."
    )
}

/// The paired hosts this device's agent can use.
pub fn agent_hosts(data_dir: &Path) -> Vec<KnownHost> {
    Hosts::load(&store::agent_dir(data_dir)).list().to_vec()
}

fn find_host(data_dir: &Path, host: &str) -> Result<KnownHost, String> {
    let hosts = agent_hosts(data_dir);
    if let Some(h) = hosts
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(host) || h.x25519 == host)
    {
        return Ok(h.clone());
    }
    let person = Hosts::load(data_dir);
    let names: Vec<&str> = hosts.iter().map(|h| h.name.as_str()).collect();
    if person.find(host).is_some() {
        return Err(format!(
            "This device's AI agent is not paired with {host} yet (only Helio is). Pair it once: `helio pair-agent {host}` \
                or Helio > Agents > Pair, then type the PIN in Helio on {host} (This computer > Devices), \
                or run `helio host pair PIN` there."
        ));
    }
    Err(if names.is_empty() {
        "This device's AI agent is not paired with any host. Pair it with `helio pair-agent \
            HOST` or in Helio > Agents."
            .to_string()
    } else {
        format!(
            "No host named {host}. The agent can use: {}.",
            names.join(", ")
        )
    })
}

impl HeadlessSession {
    /// Connect to `host` as this device's agent and wait for its first
    /// picture (at most `timeout`).
    pub fn connect(
        data_dir: &Path,
        host: &str,
        opts: &HeadlessOptions,
        timeout: Duration,
    ) -> Result<HeadlessSession, String> {
        let dir = store::agent_dir(data_dir);
        let known = find_host(data_dir, host)?;
        let target = helio_client::session::host_target(&dir, &known, opts.wan_only)?;
        let identity = Arc::new(store::identity(&dir)?);
        let host_id = target.public.short_id();
        let frames = Arc::new(FrameStore::default());
        let stats = Arc::new(StatsCollector::default());
        let seen: Arc<(Mutex<Seen>, Condvar)> = Arc::default();
        let events: helio_client::stream::EventSink = {
            let seen = seen.clone();
            Arc::new(move |ev| {
                let notify = {
                    let (lock, cond) = &*seen;
                    let mut s = lock.lock();
                    let mut state_changed = false;
                    match ev {
                        Event::Started(ack) => {
                            s.ack = Some(ack);
                            // "Starting the video…" is over.
                            s.status = None;
                        }
                        Event::Agent(a) => {
                            s.agent = Some(a);
                            state_changed = true;
                        }
                        Event::Permissions(p) => s.permissions = p,
                        Event::Ended { reason, error } => {
                            s.ended = Some((reason, error));
                            state_changed = true;
                        }
                        Event::Status(t) => s.status = Some(t),
                        Event::Notice(t) => s.status = t,
                        Event::Warning(t) => s.warning = t,
                        Event::Rumble { .. } => {}
                    }
                    cond.notify_all();
                    state_changed.then(|| s.on_change.clone()).flatten()
                };
                if let Some(cb) = notify {
                    cb();
                }
            })
        };
        let settings = StreamSettings {
            width: opts.width & !1,
            height: opts.height & !1,
            fps: opts.fps.clamp(5, 60),
            bitrate_kbps: opts.bitrate_kbps.max(1000),
            codecs: control::codec::H264 | control::codec::HEVC,
            audio_channels: 0,
            host_audio: false,
            vsync: false,
            frame_pacing: false,
            keep_host_displays: opts.keep_host_displays,
            slices: 1,
            app: control::app::DESKTOP,
            watch: false,
            clipboard: false,
            mouse: Default::default(),
            video: 0,
            agent: true,
        };
        let video = Box::new(HeadlessVideo::new(frames.clone(), stats.clone()));
        let stream = Stream::start(identity, target, settings, video, events, stats.clone())?;
        // Look for the host on the local network meanwhile, as Helio does.
        if !opts.wan_only {
            let candidates = stream.candidates();
            let dir = dir.clone();
            std::thread::spawn(move || {
                let found = helio_client::pair::discover(&dir, Duration::from_millis(1500))
                    .unwrap_or_default();
                if let Some(f) = found.iter().find(|f| f.id == host_id) {
                    candidates.add_local(std::net::SocketAddr::new(f.address, f.port));
                }
            });
        }
        let deadline = Instant::now() + timeout;
        {
            let (lock, cond) = &*seen;
            let mut s = lock.lock();
            while s.ack.is_none() && s.ended.is_none() {
                if cond.wait_until(&mut s, deadline).timed_out() {
                    break;
                }
            }
            if let Some((reason, _)) = &s.ended {
                return Err(if reason == helio_client::stream::NO_ANSWER {
                    no_answer(&known.name)
                } else {
                    reason.clone()
                });
            }
            if s.ack.is_none() {
                return Err(format!(
                    "{} did not start the session within {} s.",
                    known.name,
                    timeout.as_secs()
                ));
            }
        }
        if frames
            .wait_first(
                deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_secs(5)),
            )
            .is_none()
        {
            return Err(format!(
                "{} started the session but sent no picture.",
                known.name
            ));
        }
        let host_os = seen.0.lock().ack.map_or(control::host::WINDOWS, |a| a.host);
        Ok(HeadlessSession {
            stream,
            frames,
            seen,
            stats,
            host_name: known.name,
            host_os,
        })
    }

    /// The stream's size: screenshots' and clicks' coordinates.
    pub fn size(&self) -> (u32, u32) {
        let s = self.seen.0.lock();
        match s.ack {
            Some(a) => (a.width as u32, a.height as u32),
            None => (0, 0),
        }
    }

    pub fn input(&self) -> &InputSender {
        self.stream.input()
    }

    pub fn controls(&self) -> ControlSender {
        self.stream.controls()
    }

    /// Who drives, as the host last said (None: it has not said).
    pub fn agent_state(&self) -> Option<AgentState> {
        self.seen.0.lock().agent
    }

    /// Hear when the host's agent state changes or the session ends.
    pub fn observe_state(&self, observer: Arc<dyn Fn() + Send + Sync>) {
        self.seen.0.lock().on_change = Some(observer);
    }

    /// What the agent may do on the host, as it last said (None: it has
    /// not said yet; an admitted session always may `VIEW`).
    pub fn permissions(&self) -> Option<helio_proto::permission::Permissions> {
        let bits = self.seen.0.lock().permissions;
        (bits != 0).then(|| helio_proto::permission::Permissions::from_bits(bits))
    }

    /// Why the session ended, if it has.
    pub fn ended(&self) -> Option<String> {
        if let Some((reason, _)) = &self.seen.0.lock().ended {
            return Some(reason.clone());
        }
        (!self.stream.is_running()).then(|| "The session ended.".to_string())
    }

    /// Something the stream is saying now ("Reconnecting…"), if anything.
    pub fn notice(&self) -> Option<String> {
        let s = self.seen.0.lock();
        s.warning.clone().or_else(|| s.status.clone())
    }

    pub fn stats(&self) -> Stats {
        self.stats.snapshot()
    }

    pub fn ack(&self) -> Option<SessionAck> {
        self.seen.0.lock().ack
    }

    pub fn close(mut self) {
        self.stream.stop();
    }

    /// A handle that wakes any thread parked in [`HeadlessSession::wait_seen`].
    pub fn waker(&self) -> SessionWaker {
        SessionWaker(self.seen.clone())
    }

    /// Wait on the session's event condvar until `decide` returns `Some(T)` or
    /// `deadline` passes. When `poll_cap` is `Some`, wakes at least that often
    /// to let `decide` re-check external state (such as a parent PID).
    pub fn wait_seen<T>(
        &self,
        deadline: Instant,
        poll_cap: Option<Duration>,
        mut decide: impl FnMut(Option<AgentState>, Option<&str>) -> Option<T>,
    ) -> Option<T> {
        wait_seen_on(&self.seen, deadline, poll_cap, |agent, ended| {
            let ended =
                ended.or_else(|| (!self.stream.is_running()).then_some("The session ended."));
            decide(agent, ended)
        })
    }
}

fn wait_seen_on<T>(
    seen: &(Mutex<Seen>, Condvar),
    deadline: Instant,
    poll_cap: Option<Duration>,
    mut decide: impl FnMut(Option<AgentState>, Option<&str>) -> Option<T>,
) -> Option<T> {
    let (lock, cond) = seen;
    let mut s = lock.lock();
    loop {
        let ended = s.ended.as_ref().map(|(r, _)| r.as_str());
        if let Some(out) = decide(s.agent, ended) {
            return Some(out);
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let until = match poll_cap {
            Some(cap) => (now + cap).min(deadline),
            None => deadline,
        };
        cond.wait_until(&mut s, until);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_the_host_does_not_answer_is_told_to_pair_again() {
        let said = no_answer("gaming-pc");
        assert!(said.starts_with("gaming-pc did not answer this device's AI agent."));
        assert!(said.contains("`helio pair-agent gaming-pc`"));
        assert_ne!(said, helio_client::stream::NO_ANSWER);
    }

    #[test]
    fn wait_seen_wakes_immediately_on_agent_state_and_waker() {
        let seen: Arc<(Mutex<Seen>, Condvar)> = Arc::default();
        let waker = SessionWaker(seen.clone());
        let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));

        // 1. Waker wakes an in-flight wait immediately.
        let started = Instant::now();
        let flag = interrupted.clone();
        let w = waker.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            flag.store(true, std::sync::atomic::Ordering::Release);
            w.wake();
        });
        let got = wait_seen_on(
            &seen,
            Instant::now() + Duration::from_secs(5),
            None,
            |_, _| {
                interrupted
                    .load(std::sync::atomic::Ordering::Acquire)
                    .then_some("interrupted")
            },
        );
        setter.join().unwrap();
        assert_eq!(got, Some("interrupted"));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "waker wait took {:?}",
            started.elapsed()
        );

        // 2. AgentState update wakes immediately.
        let started = Instant::now();
        let seen2 = seen.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            seen2.0.lock().agent = Some(AgentState {
                flags: 0,
                watchers: 0,
            });
            seen2.1.notify_all();
        });
        let got = wait_seen_on(
            &seen,
            Instant::now() + Duration::from_secs(5),
            None,
            |agent, _| agent.filter(|a| a.agent_may_act()),
        );
        setter.join().unwrap();
        assert!(got.is_some());
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "agent update wait took {:?}",
            started.elapsed()
        );
    }
}
