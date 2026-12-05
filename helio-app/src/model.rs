//! The host list, kept fresh the way Moonlight's is: browse the local network
//! and ask each paired host whether it is up, every few seconds; and the
//! pairing attempts, wakes and streams started from it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use helio_client::pair::{self, Discovered, Reach, Reachability};
use helio_client::store::{self, Hosts};
use helio_pairing::pair::Cancel;

const POLL_EVERY: Duration = Duration::from_secs(4);
/// With Helio in the background: nobody is looking at the list, and each
/// poll is a new mDNS browse and a probe of every host.
const POLL_EVERY_IN_BACKGROUND: Duration = Duration::from_secs(30);
const DISCOVER_FOR: Duration = Duration::from_millis(1200);
/// One browse can miss a host that is there, so a host stays listed until it
/// has been unseen this long.
const FORGET_AFTER: Duration = Duration::from_secs(30);
/// How long a woken host's card says "Waking…" at most.
pub const WAKE_FOR: Duration = Duration::from_secs(60);
/// Away from the host's network, a host that does not answer is called
/// asleep only after it has been silent this long. The probe gets through
/// the host's NAT once the host has opened a path towards this device,
/// which it does on seeing Helio's presence (docs/networking.md, "The warm
/// path"): Helio joins the DHT (3-5 s) and publishes (~4.7 s), the host
/// reads one client's record per round (~2.5 s each) and warms every 20 s.
/// With a few clients paired, the path opens within a minute of Helio
/// starting or this device changing networks. Until then the card keeps
/// what it said ("Checking…" at first).
const AWAY_GRACE: Duration = Duration::from_secs(90);

/// A host this computer has paired with.
#[derive(Debug, Clone, PartialEq)]
pub struct Paired {
    pub name: String,
    /// The short id discovery announces.
    pub id: String,
    /// Its X25519 key: how the core names it.
    pub key: String,
    pub address: String,
    pub local_address: Option<String>,
    /// It announced how to wake it.
    pub can_wake: bool,
    /// Its system as it last announced it ("windows", "macos", "linux"), and
    /// a Linux host's distribution ("ubuntu"); empty if it never did.
    pub os: String,
    pub distro: String,
}

/// The system a host runs, which its card and rows show the mark of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Windows,
    Mac,
    Ubuntu,
    /// Any other Linux distribution, or one that did not say which.
    Linux,
    /// A host that did not say (one paired by hand and not seen since).
    Unknown,
}

impl System {
    /// From what the host announces: its `os` and, on Linux, its
    /// distribution (os-release's `ID`). Ubuntu's own flavours share its
    /// `ID`; others built on it (Linux Mint, Pop!_OS) have their own, and
    /// show as Linux.
    pub fn of(os: &str, distro: &str) -> System {
        match (os, distro) {
            ("windows", _) => System::Windows,
            ("macos", _) => System::Mac,
            ("linux", "ubuntu") => System::Ubuntu,
            ("linux", _) => System::Linux,
            _ => System::Unknown,
        }
    }

    pub fn icon(self) -> helio_ui::IconName {
        use helio_ui::IconName;
        match self {
            System::Windows => IconName::Windows,
            System::Mac => IconName::Apple,
            System::Ubuntu => IconName::Ubuntu,
            System::Linux => IconName::Linux,
            System::Unknown => IconName::Monitor,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub paired: Option<Paired>,
    pub found: Option<Discovered>,
    /// None: not known yet.
    pub online: Option<bool>,
    /// Where it last answered on its pairing port (through a VPN too).
    pub pairing_at: Option<SocketAddr>,
}

impl Item {
    pub fn is_paired(&self) -> bool {
        self.paired.is_some()
    }

    /// The system it runs: as it announces it on the network now, else as
    /// it last did.
    pub fn system(&self) -> System {
        match (&self.found, &self.paired) {
            (Some(f), _) if !f.os.is_empty() => System::of(&f.os, &f.distro),
            (_, Some(p)) => System::of(&p.os, &p.distro),
            _ => System::Unknown,
        }
    }

    /// Paired, and it announced how to wake it.
    pub fn can_wake(&self) -> bool {
        self.paired.as_ref().is_some_and(|p| p.can_wake)
    }

    /// Asleep (or off), but it can be woken: a click wakes it, as in Moonlight.
    pub fn offline_but_wakeable(&self) -> bool {
        self.can_wake() && self.online == Some(false)
    }

    /// The host's address and one of its ports: from discovery, else where
    /// it last answered on its pairing port (the others follow that one),
    /// else from the paired address (whose tunnel port the others follow).
    /// Away from home through a VPN, the second is the VPN's address, where
    /// the saved home address would not answer.
    fn address_at(&self, found_port: impl Fn(&Discovered) -> u16, offset: u16) -> Option<String> {
        if let Some(f) = &self.found {
            return Some(join(f.address, found_port(f)));
        }
        if let Some(at) = self.pairing_at {
            return Some(join(
                at.ip(),
                at.port().wrapping_sub(1).wrapping_add(offset),
            ));
        }
        let p = self.paired.as_ref()?;
        let (host, port) = split(p.local_address.as_deref().unwrap_or(&p.address))?;
        Some(join_str(&host, port.wrapping_add(offset)))
    }

    /// `HOST:PORT` of the host's pairing listener.
    pub fn pairing_address(&self) -> Option<String> {
        self.address_at(|f| f.pairing_port, 1)
    }
}

/// Whether a host is up after a poll: `was` is what its card said, and
/// `silent_away_for` how long it has been silent from another network.
fn judge(reach: Reach, was: Option<bool>, silent_away_for: Duration) -> Option<bool> {
    match reach {
        Reach::Pairing(_) | Reach::Tunnel(_) => Some(true),
        Reach::Silent { away: false } => Some(false),
        Reach::Silent { away: true } if silent_away_for < AWAY_GRACE => was,
        Reach::Silent { away: true } => Some(false),
        // A stream holds the tunnel: nothing new to say.
        Reach::Unknown => was,
    }
}

fn join(ip: IpAddr, port: u16) -> String {
    join_str(&ip.to_string(), port)
}

fn join_str(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn split(address: &str) -> Option<(String, u16)> {
    let (host, port) = address.rsplit_once(':')?;
    Some((
        host.trim_matches(|c| c == '[' || c == ']').to_string(),
        port.parse().ok()?,
    ))
}

/// `hosts-sample`: one card of each thing a host can say at rest, in the
/// page's own order, on the documentation's addresses.
fn sample_hosts() -> Vec<Item> {
    // The Linux host is an Ubuntu one, the distribution with a mark of its
    // own.
    let distro = |os: &str| if os == "linux" { "ubuntu" } else { "" };
    let host =
        |name: &str, os: &str, address: IpAddr, paired: bool, online: bool, can_wake: bool| {
            let id = format!("{name}-sample");
            Item {
                id: id.clone(),
                name: name.into(),
                paired: paired.then(|| Paired {
                    name: name.into(),
                    id: id.clone(),
                    key: id.clone(),
                    address: join(address, pair::DEFAULT_PAIRING_PORT - 1),
                    local_address: None,
                    can_wake,
                    os: os.into(),
                    distro: distro(os).into(),
                }),
                found: online.then(|| Discovered {
                    name: name.into(),
                    id: id.clone(),
                    address,
                    port: pair::DEFAULT_PAIRING_PORT - 1,
                    os: os.into(),
                    distro: distro(os).into(),
                    pairing_port: pair::DEFAULT_PAIRING_PORT,
                    wake: Vec::new(),
                    paired,
                }),
                online: Some(online),
                pairing_at: None,
            }
        };
    let lan = |last| IpAddr::from([192, 168, 1, last]);
    vec![
        host("gaming-pc", "windows", lan(20), true, true, true),
        host("living-room", "windows", lan(21), true, false, true),
        host("mac-studio", "macos", lan(22), true, true, false),
        host("linux-box", "linux", lan(23), false, true, false),
    ]
}

struct Poll {
    found: Vec<Discovered>,
    reach: Vec<Reachability>,
}

pub struct Model {
    pub items: Vec<Item>,
    pub searching: bool,
    /// Hosts sent Wake-on-LAN and not up yet: id → until when to say so.
    waking: HashMap<String, Instant>,
    seen: HashMap<String, (Discovered, Instant)>,
    /// Paired hosts' keys → whether they answered.
    reach: HashMap<String, bool>,
    /// Paired hosts' keys → since when they have been silent from another
    /// network (see `AWAY_GRACE`).
    silent_away: HashMap<String, Instant>,
    /// Paired hosts' keys → where they last answered on their pairing port.
    pairing_at: HashMap<String, SocketAddr>,
    dir: PathBuf,
    poll_now: Sender<()>,
    polled: Receiver<Poll>,
    /// While streaming, nothing polls (the network is the stream's).
    paused: Arc<AtomicBool>,
    /// Helio is the app in front: the list is polled at `POLL_EVERY`.
    foreground: Arc<AtomicBool>,
    /// Hosts found on the network are left out (HELIO_UI_DEMO's `alone`, so
    /// the page with no hosts can be seen on a network that has some).
    pub alone: bool,
    /// Made-up hosts instead of this computer's (HELIO_UI_DEMO's
    /// `hosts-sample`, so the page can be pictured with nothing paired).
    pub sample: bool,
    /// This computer's own host (its short id), once hosting has been on:
    /// not one to play from here, so not in the list.
    own: Option<String>,
}

impl Model {
    /// Starts polling; `wake_ui` is called whenever there is news.
    pub fn new(wake_ui: impl Fn() + Send + 'static) -> Model {
        let dir = store::data_dir();
        let (poll_now, trigger) = crossbeam_channel::bounded::<()>(1);
        let (report, polled) = crossbeam_channel::unbounded();
        let paused = Arc::new(AtomicBool::new(false));
        let foreground = Arc::new(AtomicBool::new(true));
        {
            let (dir, paused, foreground) = (dir.clone(), paused.clone(), foreground.clone());
            std::thread::Builder::new()
                .name("helio-poll".into())
                .spawn(move || loop {
                    if !paused.load(Ordering::Relaxed) {
                        let found = pair::discover(&dir, DISCOVER_FOR).unwrap_or_default();
                        let reach = pair::probe(&dir);
                        if report.send(Poll { found, reach }).is_err() {
                            return;
                        }
                        wake_ui();
                    }
                    let every = if foreground.load(Ordering::Relaxed) {
                        POLL_EVERY
                    } else {
                        POLL_EVERY_IN_BACKGROUND
                    };
                    match trigger.recv_timeout(every) {
                        Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                })
                .expect("spawning the poll thread");
        }
        let mut model = Model {
            items: Vec::new(),
            searching: true,
            waking: HashMap::new(),
            seen: HashMap::new(),
            reach: HashMap::new(),
            silent_away: HashMap::new(),
            pairing_at: HashMap::new(),
            dir,
            poll_now,
            polled,
            paused,
            foreground,
            alone: false,
            sample: false,
            own: None,
        };
        model.rebuild();
        model
    }

    /// Take in what the poll thread found. Returns whether anything did.
    pub fn update(&mut self) -> bool {
        let mut any = false;
        while let Ok(p) = self.polled.try_recv() {
            any = true;
            let now = Instant::now();
            for h in p.found {
                self.seen.insert(h.id.clone(), (h, now));
            }
            self.seen
                .retain(|_, (_, at)| now.duration_since(*at) < FORGET_AFTER);
            let before = std::mem::take(&mut self.reach);
            self.silent_away
                .retain(|key, _| p.reach.iter().any(|r| r.x25519 == *key));
            for r in p.reach {
                let silent_away_for = match r.reach {
                    Reach::Silent { away: true } => {
                        let since = self.silent_away.entry(r.x25519.clone()).or_insert(now);
                        now.duration_since(*since)
                    }
                    Reach::Unknown => Duration::ZERO,
                    _ => {
                        self.silent_away.remove(&r.x25519);
                        Duration::ZERO
                    }
                };
                match r.reach {
                    Reach::Pairing(at) => {
                        self.pairing_at.insert(r.x25519.clone(), at);
                    }
                    Reach::Unknown => {}
                    _ => {
                        self.pairing_at.remove(&r.x25519);
                    }
                }
                let was = before.get(&r.x25519).copied();
                if let Some(online) = judge(r.reach, was, silent_away_for) {
                    self.reach.insert(r.x25519, online);
                }
            }
            // Found on the network: it is up even if the probe raced it.
            let paired = Hosts::load(&self.dir);
            for (h, _) in self.seen.values().filter(|(h, _)| h.paired) {
                if let Some(k) = paired
                    .list()
                    .iter()
                    .find(|k| k.public().is_some_and(|p| p.short_id() == h.id))
                {
                    self.reach.insert(k.x25519.clone(), true);
                }
            }
            self.searching = false;
        }
        if any {
            self.rebuild();
        }
        let before = self.waking.len();
        let now = Instant::now();
        let online: Vec<String> = self
            .items
            .iter()
            .filter(|i| i.online == Some(true))
            .map(|i| i.id.clone())
            .collect();
        self.waking
            .retain(|id, until| now < *until && !online.contains(id));
        any || before != self.waking.len()
    }

    /// Re-read the paired hosts and merge in what the network says.
    /// This computer's own host is the one with this short id (None: not
    /// known yet). Whether that changed (then [`Model::rebuild`]).
    pub fn set_own(&mut self, id: Option<String>) -> bool {
        let id = id.filter(|id| !id.is_empty());
        let changed = self.own != id;
        self.own = id;
        changed
    }

    pub fn rebuild(&mut self) {
        if self.sample {
            self.items = sample_hosts();
            return;
        }
        let hosts = Hosts::load(&self.dir);
        let mut list: Vec<Item> = hosts
            .list()
            .iter()
            .map(|h| {
                let id = h.public().map(|p| p.short_id()).unwrap_or_default();
                Item {
                    found: self.seen.get(&id).map(|(f, _)| f.clone()),
                    online: self.reach.get(&h.x25519).copied(),
                    pairing_at: self.pairing_at.get(&h.x25519).copied(),
                    name: h.name.clone(),
                    paired: Some(Paired {
                        name: h.name.clone(),
                        id: id.clone(),
                        key: h.x25519.clone(),
                        address: h.address.clone(),
                        local_address: h.local_address.clone(),
                        can_wake: !h.wake.is_empty(),
                        os: h.os.clone(),
                        distro: h.distro.clone(),
                    }),
                    id,
                }
            })
            .collect();
        for (f, _) in self.seen.values().filter(|_| !self.alone) {
            if !list.iter().any(|i| i.id == f.id) {
                list.push(Item {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    paired: None,
                    found: Some(f.clone()),
                    online: Some(true),
                    pairing_at: None,
                });
            }
        }
        leave_out_own(&mut list, self.own.as_deref());
        list.sort_by(|a, b| (!a.is_paired(), &a.name).cmp(&(!b.is_paired(), &b.name)));
        // Hosts coming, going, waking up or going away.
        for item in &list {
            match self.items.iter().find(|i| i.id == item.id) {
                None => {
                    tracing::info!(host = item.name, paired = item.is_paired(), online = ?item.online, "host listed")
                }
                Some(old) if old.online != item.online && item.online.is_some() => {
                    tracing::info!(host = item.name, online = ?item.online, "host state")
                }
                _ => {}
            }
        }
        for old in &self.items {
            if !list.iter().any(|i| i.id == old.id) {
                tracing::info!(host = old.name, "host no longer listed");
            }
        }
        self.items = list;
    }

    /// Look again now.
    pub fn refresh(&mut self) {
        self.searching = true;
        let _ = self.poll_now.try_send(());
    }

    /// Helio came to the front (poll now, then often) or went behind (poll
    /// seldom).
    pub fn set_foreground(&self, foreground: bool) {
        if self.foreground.swap(foreground, Ordering::Relaxed) != foreground && foreground {
            let _ = self.poll_now.try_send(());
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_waking(&self, item: &Item) -> bool {
        self.waking.contains_key(&item.id)
    }

    /// Moonlight's "Wake PC": send the magic packets, then watch for the
    /// host for up to a minute, its card saying so meanwhile.
    pub fn wake(&mut self, item: &Item) -> Result<(), String> {
        let key = item
            .paired
            .as_ref()
            .map(|p| p.key.clone())
            .ok_or("That host is not paired.")?;
        let hosts = Hosts::load(&self.dir);
        let host = hosts
            .list()
            .iter()
            .find(|h| h.x25519 == key)
            .ok_or("That host is not paired.")?;
        helio_client::wake::wake(host)?;
        self.waking
            .insert(item.id.clone(), Instant::now() + WAKE_FOR);
        self.refresh();
        Ok(())
    }

    /// Forget a paired host.
    pub fn remove(&mut self, item: &Item) {
        let mut hosts = Hosts::load(&self.dir);
        if let Some(p) = &item.paired {
            if let Err(e) = hosts.remove(&p.name) {
                tracing::warn!(error = %e, "host not removed");
            }
        }
        self.rebuild();
    }
}

// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum PairState {
    Connecting,
    /// The host is showing the prompt for the PIN.
    Waiting,
    /// Paired with the host of this name.
    Paired(String),
    Failed(String),
}

/// One pairing attempt: this computer shows `pin`; the user types it into
/// Helio on the host (This computer → Devices), or gives it to `helio host
/// pair` there.
pub struct Pairing {
    pub title: String,
    pub pin: String,
    pub state: PairState,
    cancel: Cancel,
    events: Receiver<PairState>,
}

impl Pairing {
    /// Pair this device's AI agent (its own identity) instead of Helio.
    pub fn start_as(
        title: String,
        address: String,
        agent: bool,
        wake_ui: impl Fn() + Send + 'static,
    ) -> Pairing {
        let pin = helio_pairing::pair::new_pin();
        let cancel = Cancel::default();
        let (tx, events) = crossbeam_channel::unbounded();
        {
            let (pin, cancel) = (pin.clone(), cancel.clone());
            std::thread::Builder::new()
                .name("helio-pair".into())
                .spawn(move || {
                    let dir = store::data_dir();
                    let waiting = {
                        let tx = tx.clone();
                        move || {
                            let _ = tx.send(PairState::Waiting);
                        }
                    };
                    let waiting = {
                        let wake_ui = &wake_ui;
                        move || {
                            waiting();
                            wake_ui();
                        }
                    };
                    let result = pair::resolve(&address).and_then(|addr| {
                        if agent {
                            pair::pair_agent(&dir, addr, &pin, &cancel, waiting)
                        } else {
                            pair::pair_with(
                                &dir,
                                addr,
                                &pair::client_name(),
                                &pin,
                                &cancel,
                                waiting,
                            )
                        }
                    });
                    let _ = tx.send(match result {
                        Ok(host) => PairState::Paired(host.name),
                        // Cancelled: the sheet is gone already.
                        Err(_) if cancel.is_cancelled() => return,
                        Err(e) => PairState::Failed(e),
                    });
                    wake_ui();
                })
                .expect("spawning the pairing thread");
        }
        Pairing {
            title,
            pin,
            state: PairState::Connecting,
            cancel,
            events,
        }
    }

    /// Take in the pairing's progress. Returns true once it has just paired.
    pub fn update(&mut self) -> bool {
        let mut paired = false;
        while let Ok(s) = self.events.try_recv() {
            paired |= matches!(s, PairState::Paired(_));
            self.state = s;
        }
        paired
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// This computer's own host (short id `own`) is not one to play from here.
fn leave_out_own(list: &mut Vec<Item>, own: Option<&str>) {
    list.retain(|i| own != Some(i.id.as_str()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_hosts_show_each_thing_a_host_can_say_at_rest() {
        let hosts = sample_hosts();
        assert!(hosts
            .iter()
            .any(|h| h.is_paired() && h.online == Some(true)));
        assert!(hosts.iter().any(|h| h.offline_but_wakeable()));
        assert!(hosts.iter().any(|h| h.system() == System::Mac));
        assert!(hosts.iter().any(|h| h.system() == System::Ubuntu));
        assert!(hosts.iter().any(|h| !h.is_paired()));
    }

    #[test]
    fn this_computers_own_host_is_left_out_of_the_list() {
        let mut list = vec![paired("192.168.1.20:47800", None), {
            let mut mine = paired("192.168.1.30:47800", None);
            mine.id = "0123456789abcdef".into();
            mine
        }];
        leave_out_own(&mut list, None);
        assert_eq!(list.len(), 2);
        leave_out_own(&mut list, Some("0123456789abcdef"));
        assert_eq!(
            list.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["abcd"]
        );
    }

    fn paired(address: &str, local: Option<&str>) -> Item {
        Item {
            id: "abcd".into(),
            name: "gaming-pc".into(),
            paired: Some(Paired {
                name: "gaming-pc".into(),
                id: "abcd".into(),
                key: "k".into(),
                address: address.into(),
                local_address: local.map(Into::into),
                can_wake: true,
                os: String::new(),
                distro: String::new(),
            }),
            found: None,
            online: Some(false),
            pairing_at: None,
        }
    }

    #[test]
    fn a_hosts_mark_is_its_system_as_found_else_as_kept() {
        assert_eq!(System::of("linux", "ubuntu"), System::Ubuntu);
        assert_eq!(System::of("linux", "fedora"), System::Linux);
        assert_eq!(System::of("linux", ""), System::Linux);
        assert_eq!(System::of("windows", ""), System::Windows);
        assert_eq!(System::of("", ""), System::Unknown);
        let mut item = paired("192.168.1.30:47800", None);
        assert_eq!(item.system(), System::Unknown);
        if let Some(p) = item.paired.as_mut() {
            p.os = "linux".into();
            p.distro = "ubuntu".into();
        }
        // Asleep, it keeps the mark it last announced.
        assert_eq!(item.system(), System::Ubuntu);
        item.found = sample_hosts()
            .into_iter()
            .find(|h| h.name == "gaming-pc")
            .and_then(|h| h.found);
        assert_eq!(item.system(), System::Windows);
    }

    #[test]
    fn ports_follow_the_tunnel_port_without_discovery() {
        let item = paired("192.168.1.30:47800", None);
        assert_eq!(
            item.pairing_address().as_deref(),
            Some("192.168.1.30:47801")
        );
        let v6 = paired("[fe80::1]:47800", Some("[fe80::2]:47800"));
        assert_eq!(v6.pairing_address().as_deref(), Some("[fe80::2]:47801"));
        assert!(item.offline_but_wakeable());
    }

    #[test]
    fn pairing_goes_where_the_host_last_answered_on_its_pairing_port() {
        // Seen at home once, now answering through a VPN.
        let mut item = paired("100.64.0.7:47800", Some("192.168.1.20:47800"));
        assert_eq!(
            item.pairing_address().as_deref(),
            Some("192.168.1.20:47801")
        );
        item.pairing_at = Some("100.64.0.7:47801".parse().unwrap());
        assert_eq!(item.pairing_address().as_deref(), Some("100.64.0.7:47801"));
    }

    #[test]
    fn a_host_that_answers_anywhere_is_up() {
        let tunnel = Reach::Tunnel("203.0.113.7:47800".parse().unwrap());
        assert_eq!(judge(tunnel, Some(false), Duration::ZERO), Some(true));
        assert_eq!(judge(tunnel, None, Duration::ZERO), Some(true));
    }

    #[test]
    fn on_the_hosts_network_a_silent_host_is_asleep_at_once() {
        let silent = Reach::Silent { away: false };
        assert_eq!(judge(silent, Some(true), Duration::ZERO), Some(false));
        assert_eq!(judge(silent, None, Duration::ZERO), Some(false));
    }

    #[test]
    fn away_a_silent_host_keeps_its_state_until_its_path_had_time_to_open() {
        let silent = Reach::Silent { away: true };
        assert_eq!(judge(silent, None, Duration::ZERO), None);
        assert_eq!(
            judge(silent, Some(true), Duration::from_secs(60)),
            Some(true)
        );
        assert_eq!(judge(silent, Some(true), AWAY_GRACE), Some(false));
        assert_eq!(judge(silent, None, AWAY_GRACE), Some(false));
    }

    #[test]
    fn a_host_not_asked_keeps_its_state() {
        assert_eq!(judge(Reach::Unknown, Some(true), AWAY_GRACE), Some(true));
        assert_eq!(judge(Reach::Unknown, None, Duration::ZERO), None);
    }
}
