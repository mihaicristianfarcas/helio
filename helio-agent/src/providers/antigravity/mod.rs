//! Antigravity CLI (`agy -p --output-format stream-json`), signed in with a
//! Google account, run headless with Helio's MCP server as its only tools.
//!
//! agy has no flag that switches its built-in tools off, so the run gives it
//! a workspace of its own (the run's `work` folder) that does:
//!
//! - `.agents/agents/helio.md`, a custom agent (`--agent helio`): with
//!   `excludeDefaultComponents` and `tools: [read_file]` the model is offered
//!   none of agy's tools (its shell, file edits, browser, web search,
//!   subagents) but `read_file` and four a custom agent always keeps
//!   (`call_mcp_tool`, `list_resources`, `read_resource`, `manage_task`),
//!   and the file's text is the whole system prompt, in place of agy's own.
//!   A workspace agent wins over one of the same name in `~/.gemini`.
//! - `.agents/mcp_config.json`: Helio's server, named `helio_run`, since a
//!   server the user added as `helio` (`Helio mcp install antigravity`) wins
//!   over a workspace one of the same name. Every tool is listed as eager,
//!   so the model is offered each as a function (`mcp_helio_run_screenshot`):
//!   agy offers a lazy tool by asking the model to read its schema from a
//!   file. A `"*"` for all of them is not read.
//! - `.agents/hooks.json`: a `PreToolUse` hook, this program again (`mcp
//!   agy-hook`, through a launcher beside it, so no path goes through `sh
//!   -c` or `cmd /c` quoting), that refuses those five tools, but
//!   `read_file` of a screenshot. Signed in with a Google account, agy
//!   gives the model (Claude and Gemini alike) an MCP tool's image as a
//!   file (`[Resource offloaded to file:///...]`) for it to open with
//!   `read_file`; with a Gemini API key the image goes inline.
//!   `list_resources` and `read_resource` reach the user's other MCP servers
//!   without any permission check, and `read_file` reads the workspace (a
//!   session's token is in it) without one. A hook that fails, or prints
//!   what is not JSON, refuses the call; one that prints nothing allows it.
//!
//! `--settings` (for this run only, never saved) allows `mcp(helio_run/*)`
//! and `read_file` in agy's `brain` folder, nothing else, replacing the
//! user's lists, and sets `toolPermission`, as a user's `always-proceed`
//! would otherwise let other servers' tools through. In print mode a call
//! that is not allowed is refused, and the run ends.
//!
//! Checked with agy 1.5.21: against a local stand-in for the Gemini API
//! that recorded what the model is offered (the agent's functions, the
//! denials, images inline), and in real runs with Claude Sonnet 5.5 and
//! Gemini 4 Neon through a Google account (screenshots as files).
//!
//! agy keeps every run's conversation, and the screenshots it was shown, in
//! its own folder (`~/.gemini/antigravity-cli`). A conversation's later
//! turns resume it (`--conversation ID`, in the same workspace and with the
//! same agent).

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{json, Map};

use super::cli::Program;
use super::cli::{home, mcp_command, on_path, supervise, turn_prompt, version_of};
use super::{AgentSettings, RunContext, RunEvent};
use crate::runner::Resume;

mod stream;
mod workspace;

use stream::{stderr_error, Stream};
pub use workspace::hook_main;
use workspace::{brain, run_settings, write_workspace};

/// The custom agent's name (`--agent`, and its file's).
const AGENT: &str = "helio";

/// The run's MCP server's name in agy (see the module doc).
const SERVER: &str = "helio_run";

/// What agy calls the server's tools: `mcp_<server>_<tool>`.
const TOOL_PREFIX: &str = "mcp_helio_run_";

/// Antigravity CLI: the one set in settings, else on PATH or where its
/// installer or Homebrew put it.
pub fn antigravity_program(settings: &AgentSettings) -> Result<Program, String> {
    if !settings.antigravity_path.trim().is_empty() {
        let path = PathBuf::from(settings.antigravity_path.trim());
        let version =
            version_of(&path).ok_or_else(|| format!("{} does not run", path.display()))?;
        return Ok(Program { path, version });
    }
    let exe = if cfg!(windows) { "agy.exe" } else { "agy" };
    let mut found = on_path(exe);
    found.push(home().join(".local/bin").join(exe));
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            found.push(PathBuf::from(local).join("agy\\bin\\agy.exe"));
        }
    } else {
        found.extend(["/opt/homebrew/bin/agy", "/usr/local/bin/agy"].map(PathBuf::from));
    }
    found
        .into_iter()
        .filter(|p| p.is_file())
        .find_map(|path| version_of(&path).map(|version| Program { path, version }))
        .ok_or_else(|| {
            "Antigravity CLI is not installed; install it, then sign in by running `agy` once."
                .to_string()
        })
}

/// The effort to pass. None when the model names its own
/// (`gemini-4-neon-high`): agy refuses that with any `--effort`.
fn effort<'a>(model: &str, effort: &'a str) -> Option<&'a str> {
    let named = ["-low", "-medium", "-high", "-xhigh", "-max"]
        .iter()
        .any(|e| model.ends_with(e));
    let known = matches!(effort, "low" | "medium" | "high" | "xhigh" | "max");
    (known && !named).then_some(effort)
}

/// agy's command line, after the program.
fn command_args(settings: &AgentSettings, prompt: &str, conversation: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        prompt.into(),
        "--output-format".into(),
        "stream-json".into(),
        "--agent".into(),
        AGENT.into(),
        // The words are the task's, never a command or a skill's name.
        "--disable-slash-commands".into(),
        "--settings".into(),
        run_settings(&brain()).to_string(),
    ];
    let model = settings.model.trim();
    if !model.is_empty() {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(e) = effort(model, &settings.effort) {
        args.extend(["--effort".into(), e.into()]);
    }
    if let Some(id) = conversation {
        args.extend(["--conversation".into(), id.into()]);
    }
    args
}

/// Run the task, or a conversation's turn, with Antigravity CLI.
pub fn run(ctx: &RunContext) -> Result<String, String> {
    let program = antigravity_program(&ctx.settings)?;
    let dir = ctx.run_dir.clone();
    let events = dir.join("events.jsonl");
    let work = dir.join("work");
    let session = ctx.session.as_ref();
    let (server, prompt, conversation) = match session {
        // The conversation's own endpoint: its connection outlives the turn.
        Some(link) => {
            let mut server = Map::new();
            server.insert("serverUrl".into(), link.mcp_url.clone().into());
            server.insert(
                "headers".into(),
                json!({"Authorization": format!("Bearer {}", link.mcp_token)}),
            );
            let conversation = match &link.continuity.lock().resume {
                Resume::Antigravity(id) => Some(id.clone()),
                _ => None,
            };
            (server, turn_prompt(ctx, true), conversation)
        }
        None => {
            let (command, args) = mcp_command(ctx, &events)?;
            let mut server = Map::new();
            server.insert("command".into(), command.into());
            server.insert("args".into(), args.into());
            let prompt = format!(
                "Use the helio tools (they connect to \"{}\" by themselves). Task:\n{}",
                ctx.host, ctx.task
            );
            (server, prompt, None)
        }
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    write_workspace(&work, &super::prompt_for(ctx), server, &exe)?;
    match &conversation {
        Some(id) => {
            ctx.emit(RunEvent::Status("Antigravity CLI goes on…".into()));
            tracing::info!(
                conversation = id,
                "Antigravity CLI resumes the conversation"
            );
        }
        None => {
            ctx.emit(RunEvent::Status(format!(
                "Starting Antigravity CLI {}…",
                program.version
            )));
            tracing::info!(agy = %program.path.display(), version = program.version,
                conversation = session.is_some(), "Antigravity CLI starts");
        }
    }
    let mut cmd = Command::new(&program.path);
    cmd.current_dir(&work)
        .args(command_args(
            &ctx.settings,
            &prompt,
            conversation.as_deref(),
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|e| format!("{}: {e}", program.path.display()))?;
    tracing::info!(pid = child.id(), "Antigravity CLI running");
    let mut stream = Stream::default();
    let (status, stderr) = supervise(child, ctx, &events, |v| {
        let first = stream.conversation.is_none();
        for ev in stream.read(v) {
            ctx.emit(ev);
        }
        // A conversation's first turn: its id, for the next to resume.
        if let (true, Some(link), Some(id)) = (first, session, &stream.conversation) {
            let mut continuity = link.continuity.lock();
            if continuity.resume != Resume::Antigravity(id.clone()) {
                tracing::info!(conversation = id, "Antigravity CLI conversation");
                continuity.resume = Resume::Antigravity(id.clone());
            }
        }
    });
    tracing::info!(status = ?status, conversation = stream.conversation.as_deref().unwrap_or(""),
        "Antigravity CLI exited");
    if let Some(reason) = ctx.stop_reason() {
        return Err(reason);
    }
    match stream.result {
        Some(Ok(text)) if !text.is_empty() => Ok(text),
        Some(Ok(_)) if !stream.last_text.is_empty() => Ok(stream.last_text),
        Some(Ok(_)) => Ok("Antigravity CLI finished without a summary.".into()),
        Some(Err(e)) => Err(format!("Antigravity CLI: {e}")),
        None => Err(format!(
            "Antigravity CLI exited with {}: {}",
            status.map_or("a signal".into(), |c| c.to_string()),
            stderr_error(&stderr)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn settings(model: &str, effort: &str) -> AgentSettings {
        AgentSettings {
            model: model.into(),
            effort: effort.into(),
            ..AgentSettings::default()
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let i = args.iter().position(|a| a == flag)?;
        args.get(i + 1).map(String::as_str)
    }

    #[test]
    fn a_model_that_names_its_effort_gets_no_other() {
        assert_eq!(effort("gemini-4-neon-high", "low"), None);
        assert_eq!(effort("claude-opus-5-5-medium", "high"), None);
        assert_eq!(effort("gemini-4-neon", "high"), Some("high"));
        assert_eq!(effort("", "low"), Some("low"));
        assert_eq!(effort("gemini-4-neon", "turbo"), None);
    }

    #[test]
    fn the_command_line_runs_the_agent_with_only_helios_tools() {
        let args = command_args(&settings("gemini-4-neon", "medium"), "Task: x", None);
        assert_eq!(after(&args, "-p"), Some("Task: x"));
        assert_eq!(after(&args, "--output-format"), Some("stream-json"));
        assert_eq!(after(&args, "--agent"), Some(AGENT));
        assert_eq!(after(&args, "--model"), Some("gemini-4-neon"));
        assert_eq!(after(&args, "--effort"), Some("medium"));
        assert!(args.iter().any(|a| a == "--disable-slash-commands"));
        assert!(!args.iter().any(|a| a == "--conversation"));
        let run: Value = serde_json::from_str(after(&args, "--settings").unwrap()).unwrap();
        assert_eq!(run["permissions"]["allow"][0], "mcp(helio_run/*)");
        assert_eq!(run["toolPermission"], "request-review");
        // The defaults: no model, and a later turn goes on.
        let args = command_args(&settings("", "high"), "more", Some("abc"));
        assert!(!args.iter().any(|a| a == "--model"));
        assert_eq!(after(&args, "--conversation"), Some("abc"));
    }
}
