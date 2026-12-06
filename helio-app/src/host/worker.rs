//! One thread talks to the host: every second it asks how things are (the
//! session, pairing requests, devices, the agent's activity), and it carries
//! out what the window asks, one at a time.
//!
//! With no window open only the tray icon is looking, and it needs little:
//! whether the host runs, who streams, who asks to pair. The host is then
//! asked every three seconds, and not for the devices or the agent's log.
//!
//! What macOS lets the host do is not asked: the host says when it changes,
//! to a listener of its own (`grants`), which hands it here. This thread
//! tells the listener each time a host starts answering, which it learns
//! from the status it reads anyway.

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use helio_proto::permission::Permissions;
use serde_json::{json, Value};

use crate::host::api::{Api, Client, Failure, Grants, HostState, LogEntry, Status};

#[derive(Debug, Clone)]
pub enum Cmd {
    /// A pairing request's PIN, and what the device may do (None: what the
    /// host gives by default).
    SubmitPin(u32, String, Option<Permissions>),
    Decline(u32),
    Unpair(String),
    /// What the device with this key may do.
    Permissions(String, Permissions),
    AgentOp(&'static str),
    /// The stopped agent with this key may start sessions again.
    AllowAgent(String),
    EndSession,
    PutConfig(Value),
    /// Whether macOS has allowed Screen Recording since the host asked;
    /// allowed, the host restarts to have it.
    CheckGrants,
    /// What macOS lets the host do, as the host said it changed (`grants`).
    Grants(Grants),
    /// Whether the Logs page is open (logs are read only then).
    WantLogs(bool),
    /// Whether a window is open (see the module's words on the tray).
    Watched(bool),
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Conn {
    #[default]
    Connecting,
    NotRunning,
    /// The host runs, but its token is not this user's to read: another
    /// user's host, or (Windows) one another user turned on.
    NotAllowed,
    Ready,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub conn: Conn,
    pub state: HostState,
    pub status: Option<Status>,
    /// What macOS lets the host do, as it last said it changed (a Mac's;
    /// None elsewhere, and before it said).
    pub grants: Option<Grants>,
    pub clients: Vec<Client>,
    pub log: Vec<LogEntry>,
    pub config: Option<Value>,
    pub logs: Option<String>,
}

impl Snapshot {
    /// What macOS lets the host do, as last heard: what it said changed,
    /// else what its status says (before it said, or a host older than this
    /// app, which says nothing of changes).
    pub fn shown_grants(&self) -> Option<Grants> {
        self.grants.or_else(|| self.status.as_ref()?.grants)
    }
}

#[derive(Debug, Clone)]
pub enum Done {
    Paired(String),
    PinFailed(u32, String),
    /// Done; `restart`: the host restarts for it (now, or when the session
    /// ends).
    Saved {
        restart: bool,
    },
    Failed(String),
}

pub enum Msg {
    Snapshot(Box<Snapshot>),
    Done(Done),
}

/// How often the host is asked how things are while a window shows it:
/// the session's numbers move every second.
const WATCHED_EVERY: Duration = Duration::from_secs(1);

/// And while only the tray icon does: a pairing request or a session
/// starting is said within three seconds, at a third of the requests.
const UNWATCHED_EVERY: Duration = Duration::from_secs(3);

pub fn spawn(wake: impl Fn() + Send + 'static) -> (Sender<Cmd>, Receiver<Msg>) {
    let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<Cmd>();
    let (msg_tx, msg_rx) = crossbeam_channel::unbounded::<Msg>();
    let grants = super::grants::spawn(cmd_tx.clone());
    std::thread::Builder::new()
        .name("host-api".into())
        .spawn(move || run(cmd_rx, msg_tx, grants, wake))
        .expect("spawning the worker");
    (cmd_tx, msg_rx)
}

/// `grants`: where to tell the grants listener a host answers (a Mac's).
fn run(cmds: Receiver<Cmd>, out: Sender<Msg>, grants: Option<Sender<()>>, wake: impl Fn()) {
    let mut api = Api::discover();
    let mut snap = Snapshot::default();
    let mut want_logs = false;
    let mut watched = false;
    // The host the grants listener heard of last, by when it started.
    let mut told: Option<u64> = None;
    let mut clients_at: Option<Instant> = None;
    let mut logs_at: Option<Instant> = None;
    loop {
        let every = if watched {
            WATCHED_EVERY
        } else {
            UNWATCHED_EVERY
        };
        match cmds.recv_timeout(every) {
            Ok(cmd) => {
                // Drain what else is queued before looking again.
                let mut next = Some(cmd);
                while let Some(cmd) = next {
                    match cmd {
                        Cmd::WantLogs(w) => {
                            want_logs = w;
                            logs_at = None;
                        }
                        Cmd::Watched(w) => {
                            watched = w;
                            clients_at = None;
                        }
                        Cmd::Refresh => clients_at = None,
                        Cmd::Grants(g) => snap.grants = Some(g),
                        cmd => {
                            clients_at = None;
                            let done = execute(&mut api, &mut snap, cmd);
                            if out.send(Msg::Done(done)).is_err() {
                                return;
                            }
                        }
                    }
                    next = cmds.try_recv().ok();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let before = snap.conn.clone();
        refresh(
            &mut api,
            &mut snap,
            watched,
            want_logs,
            &mut clients_at,
            &mut logs_at,
        );
        if let Some(grants) = &grants {
            let answering = snap
                .status
                .as_ref()
                .filter(|_| snap.conn == Conn::Ready)
                .map(|s| s.started_unix);
            if super::grants::newly_answering(told, answering) {
                // Full: the listener has one waiting already, which is enough.
                let _ = grants.try_send(());
            }
            told = answering;
        }
        if snap.conn != before {
            match &snap.conn {
                Conn::Ready => tracing::info!(host = snap.state.name, "connected to the host"),
                Conn::NotRunning => tracing::info!("the host is not running"),
                Conn::NotAllowed => {
                    tracing::info!("the host's token is not this user's to read")
                }
                Conn::Connecting => {}
            }
        }
        if out.send(Msg::Snapshot(Box::new(snap.clone()))).is_err() {
            return;
        }
        wake();
    }
}

fn refresh(
    api: &mut Api,
    snap: &mut Snapshot,
    watched: bool,
    want_logs: bool,
    clients_at: &mut Option<Instant>,
    logs_at: &mut Option<Instant>,
) {
    let state = match api.get("/api/state").and_then(|v| {
        serde_json::from_value::<HostState>(v).map_err(|e| Failure::Other(e.to_string()))
    }) {
        Ok(s) => s,
        Err(Failure::NotRunning) => {
            // It may start (and write its certificate and token) any moment.
            *api = Api::discover();
            snap.conn = Conn::NotRunning;
            snap.status = None;
            return;
        }
        Err(e) => {
            tracing::warn!(error = %e, "host state");
            *api = Api::discover();
            snap.conn = Conn::NotRunning;
            return;
        }
    };
    snap.state = state;
    if !api.has_token() {
        *api = Api::discover();
    }
    if !api.has_token() {
        snap.conn = Conn::NotAllowed;
        return;
    }
    match api.get("/api/status").and_then(|v| {
        serde_json::from_value::<Status>(v).map_err(|e| Failure::Other(e.to_string()))
    }) {
        Ok(s) => snap.status = Some(s),
        Err(Failure::NotAllowed) => {
            // A token from before the host started again: the next look
            // reads its new one.
            *api = Api::discover();
            snap.conn = Conn::NotAllowed;
            return;
        }
        Err(Failure::NotRunning) => {
            snap.conn = Conn::NotRunning;
            return;
        }
        Err(e) => tracing::warn!(error = %e, "host status"),
    }
    snap.conn = Conn::Ready;
    if !watched {
        return;
    }
    if clients_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
        if let Ok(v) = api.get("/api/clients") {
            snap.clients = serde_json::from_value(v).unwrap_or_default();
        }
        if snap.config.is_none() {
            snap.config = api.get("/api/config").ok();
        }
        *clients_at = Some(Instant::now());
    }
    if let Ok(v) = api.get("/api/agent/log") {
        snap.log = serde_json::from_value(v).unwrap_or_default();
    }
    if want_logs && logs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
        snap.logs = api.text("/api/logs").ok();
        *logs_at = Some(Instant::now());
    }
}

fn execute(api: &mut Api, snap: &mut Snapshot, cmd: Cmd) -> Done {
    // What is asked, never a PIN or a password.
    match &cmd {
        Cmd::SubmitPin(id, ..) => tracing::info!(request = id, "entering a PIN"),
        Cmd::PutConfig(_) => tracing::info!("saving settings"),
        other => tracing::info!(?other, "asking the host"),
    }
    let done = execute_inner(api, snap, cmd);
    match &done {
        Done::Failed(e) => tracing::warn!(error = e, "the host said no"),
        Done::PinFailed(id, e) => tracing::warn!(request = id, error = e, "pairing failed"),
        Done::Paired(name) => tracing::info!(client = name, "paired"),
        Done::Saved { restart } => tracing::debug!(restart, "done"),
    }
    done
}

fn execute_inner(api: &mut Api, snap: &mut Snapshot, cmd: Cmd) -> Done {
    let fail = |e: Failure| Done::Failed(e.to_string());
    match cmd {
        Cmd::SubmitPin(id, pin, permissions) => {
            let body = match permissions {
                Some(p) => json!({"pin": pin, "permissions": p}),
                None => json!({"pin": pin}),
            };
            match api.post(&format!("/api/pairing/{id}"), &body) {
                Ok(v) => Done::Paired(
                    v.get("client")
                        .and_then(Value::as_str)
                        .unwrap_or("the device")
                        .to_string(),
                ),
                Err(e) => Done::PinFailed(id, e.to_string()),
            }
        }
        Cmd::Decline(id) => api
            .delete(&format!("/api/pairing/{id}"))
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::Unpair(key) => api
            .post("/api/clients/remove", &json!({"key": key}))
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::Permissions(key, permissions) => api
            .post(
                "/api/clients/permissions",
                &json!({"key": key, "permissions": permissions}),
            )
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::AgentOp(op) => api
            .post(&format!("/api/agent/{op}"), &json!({}))
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::AllowAgent(key) => api
            .post("/api/clients/allow", &json!({"key": key}))
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::EndSession => api
            .delete("/api/session")
            .map(|_| Done::Saved { restart: false })
            .unwrap_or_else(fail),
        Cmd::PutConfig(config) => match api.put("/api/config", &config) {
            Ok(v) => {
                snap.config = Some(config);
                Done::Saved {
                    restart: restarts(&v),
                }
            }
            Err(e) => {
                snap.config = None;
                fail(e)
            }
        },
        Cmd::CheckGrants => api
            .post("/api/grants/check", &json!({}))
            .map(|v| Done::Saved {
                restart: restarts(&v),
            })
            .unwrap_or_else(fail),
        Cmd::WantLogs(_) | Cmd::Watched(_) | Cmd::Refresh | Cmd::Grants(_) => {
            Done::Saved { restart: false }
        }
    }
}

/// Whether the host's answer says it restarts (its `restart`: "now" or
/// "after_session").
fn restarts(answer: &Value) -> bool {
    answer.get("restart").and_then(Value::as_str).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_host_said_changed_wins_over_what_its_status_says() {
        let said = Grants {
            screen: true,
            accessibility: true,
        };
        let status_says = Grants {
            screen: true,
            accessibility: false,
        };
        let mut s = Snapshot::default();
        assert_eq!(s.shown_grants(), None);
        s.status = Some(Status {
            grants: Some(status_says),
            ..Default::default()
        });
        assert_eq!(s.shown_grants(), Some(status_says));
        s.grants = Some(said);
        assert_eq!(s.shown_grants(), Some(said));
    }
}
