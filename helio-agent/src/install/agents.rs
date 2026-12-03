//! The agents that can use MCP servers, and where each keeps them: the
//! settings file, the key in it, and the shape of an entry.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::State;

/// An agent that can use MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum App {
    ClaudeCode,
    Codex,
    OpenCode,
    Gemini,
    Antigravity,
    Qwen,
    Cursor,
    Copilot,
    Droid,
    Amp,
    Kiro,
    Crush,
    Cline,
    Kilo,
    ClaudeDesktop,
    Diri,
}

impl App {
    pub const ALL: [App; 16] = [
        App::ClaudeCode,
        App::Codex,
        App::OpenCode,
        App::Gemini,
        App::Antigravity,
        App::Qwen,
        App::Cursor,
        App::Copilot,
        App::Droid,
        App::Amp,
        App::Kiro,
        App::Crush,
        App::Cline,
        App::Kilo,
        App::ClaudeDesktop,
        App::Diri,
    ];

    /// Its name on the command line.
    pub fn id(self) -> &'static str {
        match self {
            App::ClaudeCode => "claude-code",
            App::Codex => "codex",
            App::OpenCode => "opencode",
            App::Gemini => "gemini",
            App::Antigravity => "antigravity",
            App::Qwen => "qwen",
            App::Cursor => "cursor",
            App::Copilot => "copilot",
            App::Droid => "droid",
            App::Amp => "amp",
            App::Kiro => "kiro",
            App::Crush => "crush",
            App::Cline => "cline",
            App::Kilo => "kilo",
            App::ClaudeDesktop => "claude-desktop",
            App::Diri => "diri",
        }
    }

    /// Its name to a person.
    pub fn name(self) -> &'static str {
        match self {
            App::ClaudeCode => "Claude Code",
            App::Codex => "Codex",
            App::OpenCode => "OpenCode",
            App::Gemini => "Gemini CLI",
            App::Antigravity => "Antigravity CLI",
            App::Qwen => "Qwen Code",
            App::Cursor => "Cursor",
            App::Copilot => "GitHub Copilot CLI",
            App::Droid => "Factory Droid",
            App::Amp => "Amp",
            App::Kiro => "Kiro",
            App::Crush => "Crush",
            App::Cline => "Cline CLI",
            App::Kilo => "Kilo Code",
            App::ClaudeDesktop => "Claude Desktop",
            App::Diri => "Diri",
        }
    }

    pub fn parse(s: &str) -> Option<App> {
        let s = s.to_ascii_lowercase();
        // Also by the program people start it with.
        let program = match s.as_str() {
            "claude" => Some(App::ClaudeCode),
            "agy" => Some(App::Antigravity),
            "kilocode" => Some(App::Kilo),
            _ => None,
        };
        program.or_else(|| {
            App::ALL
                .into_iter()
                .find(|a| a.id() == s || a.name().eq_ignore_ascii_case(&s))
        })
    }
}

/// Where an agent keeps things: the home folder and the environment
/// variables that move them. A value, so tests can make up a computer.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    pub env: HashMap<String, String>,
}

impl Places {
    /// This computer, as the signed-in user has it.
    pub fn here() -> Places {
        let env: HashMap<String, String> = std::env::vars().collect();
        let home = env
            .get("HOME")
            .or_else(|| env.get("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_default();
        Places { home, env }
    }

    fn var(&self, key: &str) -> Option<PathBuf> {
        self.env
            .get(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }

    /// `~/.config`, or where XDG_CONFIG_HOME says (on every system: the
    /// agents that use it, OpenCode, Amp, Crush and Kilo Code, read it on
    /// macOS and Windows too).
    fn config(&self) -> PathBuf {
        self.var("XDG_CONFIG_HOME")
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// `~/.local/share`, or where XDG_DATA_HOME says: where Crush and Kilo
    /// Code keep their data, made on their first start, before any setting
    /// is saved.
    fn data(&self) -> PathBuf {
        self.var("XDG_DATA_HOME")
            .unwrap_or_else(|| self.home.join(".local/share"))
    }

    /// Qwen Code's folder (`settings.json` in it): `$QWEN_HOME`, else
    /// `~/.qwen` (its `Storage.getGlobalQwenDir`).
    fn qwen_home(&self) -> PathBuf {
        self.var("QWEN_HOME")
            .unwrap_or_else(|| self.home.join(".qwen"))
    }

    /// Crush's settings folder (`crush.json` in it): `$CRUSH_GLOBAL_CONFIG`,
    /// else `crush` in the config folder (its `config.GlobalConfig`).
    fn crush_config(&self) -> PathBuf {
        self.var("CRUSH_GLOBAL_CONFIG")
            .unwrap_or_else(|| self.config().join("crush"))
    }

    /// Crush's data folder (its `config.GlobalConfigData`): on Windows in
    /// `%LOCALAPPDATA%`, elsewhere in the XDG data folder.
    fn crush_data(&self) -> PathBuf {
        if let Some(dir) = self.var("CRUSH_GLOBAL_DATA") {
            return dir;
        }
        match self.var("XDG_DATA_HOME") {
            Some(data) => data.join("crush"),
            None if cfg!(windows) => self
                .var("LOCALAPPDATA")
                .unwrap_or_else(|| self.home.join("AppData/Local"))
                .join("crush"),
            None => self.data().join("crush"),
        }
    }

    /// Cline's folder: `$CLINE_DIR`, else `~/.cline`.
    fn cline_dir(&self) -> PathBuf {
        self.var("CLINE_DIR")
            .unwrap_or_else(|| self.home.join(".cline"))
    }

    /// Cline's MCP settings (its `resolveMcpSettingsPath`): the file
    /// `$CLINE_MCP_SETTINGS_PATH` names, else `settings/` in its data folder
    /// (`$CLINE_DATA_DIR`, else `data/` in its folder).
    fn cline_mcp_settings(&self) -> PathBuf {
        if let Some(file) = self.var("CLINE_MCP_SETTINGS_PATH") {
            return file;
        }
        self.var("CLINE_DATA_DIR")
            .unwrap_or_else(|| self.cline_dir().join("data"))
            .join("settings/cline_mcp_settings.json")
    }

    /// Kilo Code's settings folder: `$KILO_CONFIG_DIR`, else `kilo` in the
    /// config folder.
    fn kilo_config(&self) -> PathBuf {
        self.var("KILO_CONFIG_DIR")
            .unwrap_or_else(|| self.config().join("kilo"))
    }

    fn codex_home(&self) -> PathBuf {
        self.var("CODEX_HOME")
            .unwrap_or_else(|| self.home.join(".codex"))
    }

    fn claude_json(&self) -> PathBuf {
        match self.var("CLAUDE_CONFIG_DIR") {
            Some(dir) => dir.join(".claude.json"),
            None => self.home.join(".claude.json"),
        }
    }

    fn claude_desktop(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home.join("Library/Application Support/Claude")
        } else if cfg!(windows) {
            self.var("APPDATA")
                .unwrap_or_else(|| self.home.join("AppData/Roaming"))
                .join("Claude")
        } else {
            self.config().join("Claude")
        }
    }

    /// Where Diri keeps its agent accounts (`accounts.json`, beside its
    /// daemon's socket): its own data folder on a Mac, the runtime folder
    /// on Linux.
    fn diri(&self) -> PathBuf {
        if let Some(root) = self.var("DIRI_APP_SUPPORT") {
            return root;
        }
        if cfg!(target_os = "macos") {
            self.home.join("Library/Application Support/Dirijor")
        } else if cfg!(target_os = "linux") {
            match self.var("XDG_RUNTIME_DIR") {
                Some(run) => run.join("diri"),
                None => self
                    .var("XDG_STATE_HOME")
                    .unwrap_or_else(|| self.home.join(".local/state"))
                    .join("diri/run"),
            }
        } else {
            self.home.join(".diri")
        }
    }
}

/// How an entry is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// `{"command": ..., "args": [...]}` (Claude Desktop, Cursor, Gemini,
    /// Antigravity CLI, Qwen Code, Amp, Kiro).
    Plain,
    /// Plus `"type": "stdio"` (Claude Code, Factory Droid, Crush, Cline).
    Stdio,
    /// `{"type": "local", "command": [...], "enabled": true, "timeout":
    /// 60000}` (OpenCode and Kilo Code, built on it, whose requests
    /// otherwise give up after 5 s).
    OpenCode,
    /// `{"type": "local", ..., "tools": ["*"]}` (Copilot CLI: without
    /// `tools` it offers none of them).
    Copilot,
}

/// One settings file and where in it the servers are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// A JSON file; `key` is the object holding the servers.
    Json {
        path: PathBuf,
        key: &'static str,
        shape: Shape,
    },
    /// Codex's `config.toml`, `[mcp_servers.NAME]`.
    CodexToml { path: PathBuf },
}

impl Target {
    fn json(path: PathBuf, key: &'static str, shape: Shape) -> Target {
        Target::Json { path, key, shape }
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Target::Json { path, .. } | Target::CodexToml { path } => path,
        }
    }
}

/// Where `app` keeps its servers; empty when it is not here.
pub(super) fn targets(app: App, places: &Places) -> Result<Vec<Target>, State> {
    let present = |p: PathBuf| {
        if p.exists() {
            Ok(())
        } else {
            Err(State::Missing)
        }
    };
    let home = &places.home;
    let one = |t: Target| Ok(vec![t]);
    match app {
        App::ClaudeCode => {
            let file = places.claude_json();
            if !file.exists() && !home.join(".claude").exists() {
                return Err(State::Missing);
            }
            one(Target::json(file, "mcpServers", Shape::Stdio))
        }
        App::Codex => {
            let dir = places.codex_home();
            present(dir.clone())?;
            one(Target::CodexToml {
                path: dir.join("config.toml"),
            })
        }
        App::OpenCode => {
            let dir = places.config().join("opencode");
            if !dir.exists() && !home.join(".local/share/opencode").exists() {
                return Err(State::Missing);
            }
            // Its settings file may be JSONC (then left alone, below).
            let path = ["opencode.json", "opencode.jsonc", "config.json"]
                .iter()
                .map(|f| dir.join(f))
                .find(|p| p.exists())
                .unwrap_or_else(|| dir.join("opencode.json"));
            one(Target::json(path, "mcp", Shape::OpenCode))
        }
        App::Gemini => {
            present(home.join(".gemini"))?;
            one(Target::json(
                home.join(".gemini/settings.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Antigravity => {
            // Its own folder: `~/.gemini` alone may be Gemini CLI's. The
            // servers are in the shared config folder (`agy mcp add`).
            present(home.join(".gemini/antigravity-cli"))?;
            one(Target::json(
                home.join(".gemini/config/mcp_config.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Qwen => {
            let dir = places.qwen_home();
            present(dir.clone())?;
            one(Target::json(
                dir.join("settings.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Cursor => {
            present(home.join(".cursor"))?;
            one(Target::json(
                home.join(".cursor/mcp.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Copilot => {
            present(home.join(".copilot"))?;
            one(Target::json(
                home.join(".copilot/mcp-config.json"),
                "mcpServers",
                Shape::Copilot,
            ))
        }
        App::Droid => {
            present(home.join(".factory"))?;
            one(Target::json(
                home.join(".factory/mcp.json"),
                "mcpServers",
                Shape::Stdio,
            ))
        }
        App::Amp => {
            let dir = places.config().join("amp");
            present(dir.clone())?;
            // One key with a dot in it, not a nested object.
            one(Target::json(
                dir.join("settings.json"),
                "amp.mcpServers",
                Shape::Plain,
            ))
        }
        App::Kiro => {
            present(home.join(".kiro"))?;
            one(Target::json(
                home.join(".kiro/settings/mcp.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Crush => {
            let dir = places.crush_config();
            if !dir.exists() && !places.crush_data().exists() {
                return Err(State::Missing);
            }
            one(Target::json(dir.join("crush.json"), "mcp", Shape::Stdio))
        }
        App::Cline => {
            let file = places.cline_mcp_settings();
            // Its folder, or the one its variables point the file to.
            let folder = file.parent().is_some_and(Path::exists);
            if !folder && !places.cline_dir().exists() {
                return Err(State::Missing);
            }
            one(Target::json(file, "mcpServers", Shape::Stdio))
        }
        App::Kilo => {
            let dir = places.kilo_config();
            if !dir.exists() && !places.data().join("kilo").exists() {
                return Err(State::Missing);
            }
            // The file Kilo Code itself writes to (its `globalConfigFile`):
            // the first of these that is there. It reads them all.
            let path = [
                "kilo.jsonc",
                "kilo.json",
                "opencode.jsonc",
                "opencode.json",
                "config.json",
            ]
            .iter()
            .map(|f| dir.join(f))
            .find(|p| p.exists())
            .unwrap_or_else(|| dir.join("kilo.json"));
            one(Target::json(path, "mcp", Shape::OpenCode))
        }
        App::ClaudeDesktop => {
            let dir = places.claude_desktop();
            present(dir.clone())?;
            one(Target::json(
                dir.join("claude_desktop_config.json"),
                "mcpServers",
                Shape::Plain,
            ))
        }
        App::Diri => {
            let dir = places.diri();
            present(dir.clone())?;
            let targets = diri_targets(&dir.join("accounts.json"));
            if targets.is_empty() {
                return Err(State::Shared(
                    "Its agents use your Claude Code and Codex settings.",
                ));
            }
            Ok(targets)
        }
    }
}

/// Diri's agent accounts on this computer that keep settings of their own:
/// a Codex account's `CODEX_HOME`, a Claude Code account's
/// `CLAUDE_CONFIG_DIR` (one that only signs in apart shares `~/.claude`).
fn diri_targets(accounts: &Path) -> Vec<Target> {
    let Some(file) = std::fs::read(accounts)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return Vec::new();
    };
    let profiles = file
        .get("profiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for p in profiles {
        let remote = p.get("host").is_some_and(|h| !h.is_null());
        let home = p.get("config_home").and_then(Value::as_str).unwrap_or("");
        if remote || home.is_empty() || !Path::new(home).is_absolute() {
            continue;
        }
        let home = PathBuf::from(home);
        let target = match p.get("agent").and_then(Value::as_str) {
            Some("codex") => Target::CodexToml {
                path: home.join("config.toml"),
            },
            Some("claude-code") if p.get("login_store").is_none_or(Value::is_null) => {
                Target::json(home.join(".claude.json"), "mcpServers", Shape::Stdio)
            }
            _ => continue,
        };
        if !out.contains(&target) {
            out.push(target);
        }
    }
    out
}
