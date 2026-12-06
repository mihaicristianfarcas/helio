//! Talking to the host on this computer: its API over HTTPS on
//! localhost, trusting only the certificate Helio Host made for itself, with the
//! local token Helio Host leaves for its own user (on Windows, for SYSTEM,
//! Administrators and the user who turned hosting on).
//!
//! HELIO_HOST_APP_URL, HELIO_HOST_APP_CERT and HELIO_HOST_APP_TOKEN point it at another host
//! (tests).

use std::path::{Path, PathBuf};
use std::time::Duration;

use helio_proto::permission::Permissions;
use serde::Deserialize;
use serde_json::Value;

/// Where Helio Host keeps its state: the same place `helio-host` does.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("HELIO_HOST_DATA_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("Helio Host")
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("Library/Application Support/Helio Host")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = env("HOME").unwrap_or_else(std::env::temp_dir);
        env("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("helio-host")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Nothing answers: Helio Host is not running.
    NotRunning,
    /// The host runs, but takes no token this user may read: another
    /// user's host, or (Windows) one another user turned on.
    NotAllowed,
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NotRunning => write!(f, "Helio Host is not running"),
            Failure::NotAllowed => write!(f, "Helio Host's token is not this user's to read"),
            Failure::Other(e) => write!(f, "{e}"),
        }
    }
}

pub struct Api {
    base: String,
    http: ureq::Agent,
    token: Option<String>,
}

#[derive(Deserialize)]
struct PortOnly {
    #[serde(default = "default_api_port")]
    api_port: u16,
}

fn default_api_port() -> u16 {
    47802
}

fn read_token(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

impl Api {
    /// Look at what the host left on disk: its port, its certificate, a token.
    pub fn discover() -> Api {
        let dir = data_dir();
        let base = std::env::var("HELIO_HOST_APP_URL").unwrap_or_else(|_| {
            let port = std::fs::read_to_string(dir.join("config.toml"))
                .ok()
                .and_then(|t| toml::from_str::<PortOnly>(&t).ok())
                .map(|c| c.api_port)
                .unwrap_or(default_api_port());
            format!("https://localhost:{port}")
        });
        let cert_path = std::env::var_os("HELIO_HOST_APP_CERT")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("web-cert.pem"));
        let pem = std::fs::read(&cert_path).ok();
        let mut tls = ureq::tls::TlsConfig::builder();
        match pem
            .as_deref()
            .and_then(|p| ureq::tls::Certificate::from_pem(p).ok())
        {
            Some(cert) => tls = tls.root_certs(ureq::tls::RootCerts::new_with_certs(&[cert])),
            // No certificate yet: the host has not run. Nothing will answer.
            // Said once: this is looked for again every few seconds, for as
            // long as the app sits in the tray.
            None => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(
                    || tracing::info!(path = %cert_path.display(), "no certificate from Helio Host yet"),
                );
            }
        }
        let http: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls.build())
            .timeout_global(Some(Duration::from_secs(8)))
            .timeout_connect(Some(Duration::from_millis(1500)))
            .http_status_as_error(false)
            .build()
            .into();
        let token = std::env::var("HELIO_HOST_APP_TOKEN")
            .ok()
            .or_else(|| read_token(&dir.join("local-token")));
        Api { base, http, token }
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), Failure> {
        let url = format!("{}{path}", self.base);
        let auth = self.token.as_ref().map(|t| format!("Bearer {t}"));
        let result = match (method, body) {
            ("GET", _) => {
                let mut r = self.http.get(&url);
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.call()
            }
            ("DELETE", _) => {
                let mut r = self.http.delete(&url);
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.call()
            }
            (m, body) => {
                let mut r = if m == "PUT" {
                    self.http.put(&url)
                } else {
                    self.http.post(&url)
                };
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.send_json(body.cloned().unwrap_or(Value::Object(Default::default())))
            }
        };
        answer(result)
    }

    /// What macOS lets the host do once it is not `shown`
    /// (`/api/grants/next`): the host answers when macOS changes it, hours
    /// away perhaps, so this has no time limit. Returns when the host
    /// answers, or fails when it goes.
    pub fn next_grants(&self, shown: Option<Grants>) -> Result<Grants, Failure> {
        let query = shown.map_or(String::new(), |g| {
            format!("?screen={}&accessibility={}", g.screen, g.accessibility)
        });
        let mut r = self
            .http
            .get(format!("{}/api/grants/next{query}", self.base))
            .config()
            .timeout_global(None)
            .build();
        if let Some(t) = &self.token {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        let (status, text) = answer(r.call())?;
        if !(200..300).contains(&status) {
            return Err(Failure::Other(format!("HTTP {status}")));
        }
        serde_json::from_str(&text).map_err(|e| Failure::Other(e.to_string()))
    }

    fn json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Failure> {
        let (status, text) = self.call(method, path, body)?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if (200..300).contains(&status) {
            Ok(value)
        } else {
            let msg = value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("HTTP {status}"));
            Err(Failure::Other(msg))
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, Failure> {
        self.json("GET", path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.json("POST", path, Some(body))
    }

    pub fn put(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.json("PUT", path, Some(body))
    }

    pub fn delete(&self, path: &str) -> Result<Value, Failure> {
        self.json("DELETE", path, None)
    }

    pub fn text(&self, path: &str) -> Result<String, Failure> {
        let (status, text) = self.call("GET", path, None)?;
        if (200..300).contains(&status) {
            Ok(text)
        } else {
            Err(Failure::Other(format!("HTTP {status}")))
        }
    }
}

/// A response as `Api` takes it: the status and the body, or why there is
/// none.
fn answer(
    result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, String), Failure> {
    match result {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let text = response.body_mut().read_to_string().unwrap_or_default();
            if status == 401 {
                return Err(Failure::NotAllowed);
            }
            Ok((status, text))
        }
        Err(ureq::Error::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(Failure::NotRunning)
        }
        Err(ureq::Error::ConnectionFailed) | Err(ureq::Error::HostNotFound) => {
            Err(Failure::NotRunning)
        }
        Err(e) => Err(Failure::Other(e.to_string())),
    }
}

// ---------------------------------------------------------------------------
// What the host reports

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct HostState {
    pub signed_in: bool,
    pub name: String,
    pub os: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub name: String,
    pub id: String,
    pub version: String,
    pub port: u16,
    pub session: Option<Session>,
    pub clients: usize,
    pub pending: Vec<Pending>,
    pub tunnels: usize,
    pub internet: bool,
    pub public: Vec<String>,
    /// The router's port mapping ("" before the first try).
    pub port_mapping: String,
    /// What macOS lets the host do, as its status says: shown only until
    /// the host answers `/api/grants/next`, and from a host older than
    /// this app, which has no such answer (`Snapshot::shown_grants`).
    pub grants: Option<Grants>,
    /// A restart the host has ahead: "after_session" (it waits for the
    /// session to end) or "now" (it is stopping to start again).
    pub restart: Option<String>,
    /// When the host's process started (Unix seconds): another value is a
    /// host that started again.
    pub started_unix: u64,
}

/// What macOS lets the host do: Screen Recording, to capture at all, and
/// Accessibility, for a device's keyboard and mouse to act. Heard as it
/// changes (`grants`).
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Grants {
    pub screen: bool,
    pub accessibility: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Session {
    pub client: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: String,
    pub bitrate_kbps: u32,
    pub started_unix: u64,
    pub encoded_fps: f64,
    pub mbps: f64,
    pub host_latency_ms: f64,
    pub recoveries: u64,
    pub client_loss_pct: f64,
    pub rtt_ms: f64,
    pub agent: Option<AgentStatus>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentStatus {
    pub permissions: Permissions,
    pub flags: u8,
    pub watchers: Vec<String>,
    pub controller: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Pending {
    pub id: u32,
    pub client_name: String,
    pub agent: bool,
    pub peer: String,
    pub waiting_secs: u64,
    /// What it gets unless chosen otherwise.
    pub permissions: Permissions,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Client {
    pub name: String,
    pub id: String,
    pub key: String,
    pub paired_at: u64,
    pub online: bool,
    pub agent: bool,
    /// What it may do here.
    pub permissions: Permissions,
    /// An agent a person stopped: refused until allowed again.
    pub stopped: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct LogEntry {
    pub unix_ms: u64,
    pub client: String,
    pub text: String,
}
