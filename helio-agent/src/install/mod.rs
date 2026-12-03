//! Helio's MCP server in other agents' settings: Claude Code, Codex,
//! OpenCode, Gemini CLI, Antigravity CLI, Qwen Code, Cursor, Copilot CLI,
//! Factory's Droid, Amp, Kiro, Crush, Cline CLI, Kilo Code, Claude Desktop,
//! and Diri's own agent accounts. Adding it writes one entry, `helio`, into
//! the file each of them reads its MCP servers from, the way its own `mcp
//! add` would; removing it takes that entry out and leaves the rest of the
//! file as it was.
//!
//! The files are edited here rather than through each agent's CLI: not every
//! agent has one, a GUI app does not find them on its `PATH`, and Diri's
//! accounts each have a settings folder of their own (`CODEX_HOME`,
//! `CLAUDE_CONFIG_DIR`) that a CLI only reaches through its environment.
//! JSON keeps its keys in their order and its indentation; Codex's TOML keeps
//! its comments (`toml_edit`). A file that is not plain JSON (JSONC, with
//! comments, as OpenCode, Kilo Code and Zed allow) is not rewritten: the
//! person is told to add the entry by hand. Writes go to a temporary file
//! renamed over the old one, keeping its permissions (`~/.claude.json` is the
//! owner's alone).
//!
//! The server is this program with `mcp` (`Helio mcp`, `helio-agent mcp`), and
//! `--data-dir` when Helio's data folder was moved (`HELIO_DATA_DIR`), since
//! agents start their servers with an environment of their own.
//!
//! Which agents there are and where each keeps its servers is in `agents`;
//! reading and writing their files in `files`.

mod agents;
mod files;

use std::path::{Path, PathBuf};

use agents::{targets, Target};
pub use agents::{App, Places};
use files::{edit, read_entry};

/// The entry's name in every agent's settings.
pub const NAME: &str = "helio";

/// How long an agent that asks for a limit waits for a tool call: longer
/// than an action waits while a person holds the host (`Helio mcp`'s
/// `--hold-wait`, 50 s).
const TOOL_TIMEOUT_MS: u64 = 60_000;

/// How an agent starts the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub command: String,
    pub args: Vec<String>,
}

impl Server {
    /// This program as the server.
    pub fn this() -> Result<Server, String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Where this program is is not known: {e}"))?;
        let mut args = vec!["mcp".to_string()];
        if let Some(dir) = std::env::var_os("HELIO_DATA_DIR") {
            args.push("--data-dir".into());
            args.push(PathBuf::from(dir).display().to_string());
        }
        Ok(Server {
            command: exe.display().to_string(),
            args,
        })
    }

    /// The command and its arguments, as one list (OpenCode's shape).
    fn argv(&self) -> Vec<String> {
        std::iter::once(self.command.clone())
            .chain(self.args.iter().cloned())
            .collect()
    }
}

/// What an agent's settings say about the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The agent is not on this computer.
    Missing,
    /// It is, without the server.
    Absent,
    /// The server is there: this program's (`current`), or another copy's
    /// (an older build, one elsewhere), which adding again replaces.
    Added { current: bool },
    /// The settings could not be read (comments in JSON, a syntax error).
    Unreadable(String),
    /// Nothing to add here: the agent reads another one's settings (Diri
    /// with no account of its own uses Claude Code's and Codex's).
    Shared(&'static str),
}

/// What `app`'s settings say about the server.
pub fn state(app: App, places: &Places, server: &Server) -> State {
    let targets = match targets(app, places) {
        Ok(t) => t,
        Err(state) => return state,
    };
    let mut current = true;
    for t in &targets {
        match read_entry(t) {
            Err(e) => return State::Unreadable(e),
            Ok(None) => return State::Absent,
            Ok(Some(entry)) => current &= entry == *server,
        }
    }
    State::Added { current }
}

/// The settings files `app` reads its servers from (for saying where).
pub fn files(app: App, places: &Places) -> Vec<PathBuf> {
    targets(app, places)
        .map(|t| t.iter().map(|t| t.path().to_path_buf()).collect())
        .unwrap_or_default()
}

/// Add the server to `app` (or replace another copy's). Says what it did.
pub fn add(app: App, places: &Places, server: &Server) -> Result<String, String> {
    let targets = targets(app, places).map_err(|s| refusal(app, s))?;
    for t in &targets {
        edit(t, Some(server))?;
    }
    tracing::info!(app = app.id(), files = targets.len(), "MCP server added");
    Ok(format!(
        "Added to {}: its new sessions have your hosts as tools ({}).",
        app.name(),
        where_(&targets, places)
    ))
}

/// Take the server out of `app`'s settings.
pub fn remove(app: App, places: &Places) -> Result<String, String> {
    let targets = targets(app, places).map_err(|s| refusal(app, s))?;
    for t in &targets {
        edit(t, None)?;
    }
    tracing::info!(app = app.id(), "MCP server removed");
    Ok(format!(
        "Removed from {} ({}).",
        app.name(),
        where_(&targets, places)
    ))
}

fn refusal(app: App, state: State) -> String {
    match state {
        State::Missing => format!("{} is not on this computer.", app.name()),
        State::Shared(why) => format!("Nothing to change in {}: {why}", app.name()),
        State::Unreadable(e) => e,
        _ => String::new(),
    }
}

/// The files, with the home folder as `~`.
fn where_(targets: &[Target], places: &Places) -> String {
    targets
        .iter()
        .map(|t| tilde(t.path(), &places.home))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `path` with the home folder as `~`.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

// ---------------------------------------------------------------------------
// The command line: `Helio mcp install ...`, `helio-agent mcp install ...`

/// `install [APP ...|--all]`, `uninstall APP ...`, `status`.
pub fn cli(args: &[String]) -> std::process::ExitCode {
    use std::process::ExitCode;
    let places = Places::here();
    let server = match Server::this() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let verb = args.first().map(String::as_str).unwrap_or("status");
    let named: Vec<&String> = args.iter().skip(1).filter(|a| *a != "--all").collect();
    let mut apps = Vec::new();
    for n in &named {
        match App::parse(n) {
            Some(a) => apps.push(a),
            None => {
                eprintln!(
                    "{n}: not an agent this knows. One of: {}",
                    App::ALL.map(App::id).join(", ")
                );
                return ExitCode::FAILURE;
            }
        }
    }
    let all = apps.is_empty() || args.iter().any(|a| a == "--all");
    let chosen = |apps: &[App]| -> Vec<App> {
        if all {
            App::ALL.to_vec()
        } else {
            apps.to_vec()
        }
    };
    let mut ok = true;
    match verb {
        "status" | "list" => {
            for app in App::ALL {
                let said = match state(app, &places, &server) {
                    State::Missing => "not on this computer".to_string(),
                    State::Absent => "not added".to_string(),
                    State::Added { current: true } => "added".to_string(),
                    State::Added { current: false } => {
                        "added, for another copy of Helio (install again to point it here)"
                            .to_string()
                    }
                    State::Unreadable(e) => e,
                    State::Shared(why) => why.to_string(),
                };
                println!("{:<15} {said}", app.id());
            }
        }
        "install" | "add" => {
            if named.is_empty() && !args.iter().any(|a| a == "--all") {
                eprintln!(
                    "usage: mcp install APP ... | --all   (APP: {})",
                    App::ALL.map(App::id).join(", ")
                );
                return ExitCode::FAILURE;
            }
            for app in chosen(&apps) {
                match state(app, &places, &server) {
                    // --all: only where the agent is, and has room for it.
                    State::Missing | State::Shared(_) if all => continue,
                    State::Added { current: true } => {
                        println!("{}: added already", app.name());
                        continue;
                    }
                    _ => {}
                }
                match add(app, &places, &server) {
                    Ok(said) => println!("{said}"),
                    Err(e) => {
                        ok = false;
                        eprintln!("{e}");
                    }
                }
            }
        }
        "uninstall" | "remove" => {
            if named.is_empty() && !args.iter().any(|a| a == "--all") {
                eprintln!("usage: mcp uninstall APP ... | --all");
                return ExitCode::FAILURE;
            }
            for app in chosen(&apps) {
                if !matches!(state(app, &places, &server), State::Added { .. }) {
                    if !all {
                        println!("{}: not added", app.name());
                    }
                    continue;
                }
                match remove(app, &places) {
                    Ok(said) => println!("{said}"),
                    Err(e) => {
                        ok = false;
                        eprintln!("{e}");
                    }
                }
            }
        }
        _ => {
            eprintln!("usage: mcp install APP ... | --all, mcp uninstall APP ..., mcp status");
            return ExitCode::FAILURE;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests;
