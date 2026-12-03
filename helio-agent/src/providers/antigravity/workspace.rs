//! The run's workspace for agy: the custom agent, Helio's MCP server,
//! the hook and its launcher, the run's settings, and the hook's own
//! decision (`Helio mcp agy-hook`). Why each is there: the module doc of
//! `providers::antigravity`.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{AGENT, SERVER};
use crate::providers::cli::{home, tool_timeout};

/// The built-in tools the agent has, which the hook decides on.
const BUILT_INS: &str = "^(read_file|call_mcp_tool|list_resources|read_resource|manage_task)$";

/// How the model is to see a screenshot agy gave it as a file.
const SCREENSHOT_NOTE: &str = "When a helio tool's result says a resource was offloaded to a file, it is the \
    screenshot: open it with read_file, giving the file's path without file://, to see the screen. read_file opens \
    nothing else.";

/// The custom agent: of agy's tools only `read_file` (for screenshots),
/// Helio's prompt in place of agy's.
fn agent_file(prompt: &str) -> String {
    format!(
        "---\nname: {AGENT}\ndescription: Operates a computer through Helio.\n\
            excludeDefaultComponents: true\nmainAgent: true\nsubagent: false\n\
            tools: [read_file]\n---\n\n{prompt}\n\n{SCREENSHOT_NOTE}\n"
    )
}

/// The workspace's MCP servers: `server` (a command, or a URL) as
/// `helio_run`, its tools eager, its calls as long as an action can wait.
fn mcp_config(mut server: Map<String, Value>) -> Value {
    let tools: Map<String, Value> = crate::mcp::tool_list()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str())
        .map(|name| (name.to_string(), json!({"eager": true})))
        .collect();
    server.insert("tools".into(), Value::Object(tools));
    // Both the wait to start and list the tools (300 s unset) and each call
    // (180 s unset): a call may wait for a person who took over.
    server.insert("timeoutSeconds".into(), tool_timeout().as_secs().into());
    json!({"mcpServers": {SERVER: server}})
}

/// The hook's launcher, in `.agents` (where agy runs hooks from).
const LAUNCHER: &str = if cfg!(windows) {
    "helio-hook.cmd"
} else {
    "helio-hook"
};

/// The hooks: Helio's hook decides on the built-in tools.
fn hooks() -> Value {
    let command = if cfg!(windows) {
        LAUNCHER.to_string()
    } else {
        format!("./{LAUNCHER}")
    };
    json!({"helio-only": {"PreToolUse": [{"matcher": BUILT_INS,
        "hooks": [{"type": "command", "command": command, "timeout": 10}]}]}})
}

/// The launcher: runs `exe mcp agy-hook`, its path quoted for the shell
/// that reads the launcher (a `.cmd` file: `%` doubled; `"` cannot be in a
/// Windows path).
fn launcher(exe: &Path) -> String {
    let exe = exe.display().to_string();
    if cfg!(windows) {
        format!("@\"{}\" mcp agy-hook\r\n", exe.replace('%', "%%"))
    } else {
        format!(
            "#!/bin/sh\nexec '{}' mcp agy-hook\n",
            exe.replace('\'', "'\\''")
        )
    }
}

/// agy's folder of conversations, screenshots included.
pub(super) fn brain() -> PathBuf {
    home().join(".gemini").join("antigravity-cli").join("brain")
}

/// Settings for this run only: Helio's server's tools allowed, and reading
/// in agy's `brain` folder (for the screenshots), nothing else, and nothing
/// asked (print mode refuses what is not allowed).
pub(super) fn run_settings(brain: &Path) -> Value {
    json!({"permissions": {"allow": [format!("mcp({SERVER}/*)"),
            format!("read_file({})", brain.display())]},
        "toolPermission": "request-review"})
}

/// The hook's answer about a call agy is about to make (`input` is what it
/// gives a `PreToolUse` hook): `read_file` of a screenshot agy saved in this
/// conversation's folder, and nothing else.
fn hook_decision(input: &Value) -> Value {
    let call = &input["toolCall"];
    let deny = |reason: &str| json!({"decision": "deny", "reason": reason});
    if call["name"] != "read_file" {
        return deny("Not in a Helio run: use only the mcp_helio_run tools.");
    }
    let (Some(folder), Some(path)) = (
        input["artifactDirectoryPath"].as_str(),
        call["args"]["Path"].as_str(),
    ) else {
        return deny("read_file opens only the screenshots helio tools returned.");
    };
    if path.starts_with("file:") {
        return deny("Give read_file the file's path, without file://.");
    }
    if is_screenshot(Path::new(folder), Path::new(path)) {
        json!({"decision": "allow"})
    } else {
        deny("read_file opens only the screenshots helio tools returned.")
    }
}

/// Whether `path` is an image agy saved from a tool's result in the
/// conversation's `folder` (`.system_generated/steps/N/media_K.png`), once
/// links and `..` are resolved.
fn is_screenshot(folder: &Path, path: &Path) -> bool {
    let (Ok(steps), Ok(file)) = (
        folder
            .join(".system_generated")
            .join("steps")
            .canonicalize(),
        path.canonicalize(),
    ) else {
        return false;
    };
    path.is_absolute()
        && file.starts_with(&steps)
        && file.is_file()
        && file
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("media_"))
}

/// `Helio mcp agy-hook`: agy's `PreToolUse` hook in a Helio run. Reads the
/// call on stdin and prints the decision, always: a hook that prints
/// nothing lets the call through.
pub fn hook_main() -> std::process::ExitCode {
    use std::io::Read;
    let mut text = String::new();
    // A call is a few hundred bytes; what is past 1 MiB is not one.
    let _ = std::io::stdin().take(1024 * 1024).read_to_string(&mut text);
    let input = serde_json::from_str(&text).unwrap_or(Value::Null);
    println!("{}", hook_decision(&input));
    std::process::ExitCode::SUCCESS
}

/// Write the workspace's agent, MCP servers, hook and its launcher (which
/// runs `exe`) into `work`. The MCP file can hold a session's token: it is
/// this user's alone.
pub(super) fn write_workspace(
    work: &Path,
    prompt: &str,
    server: Map<String, Value>,
    exe: &Path,
) -> Result<(), String> {
    let agents = work.join(".agents");
    std::fs::create_dir_all(agents.join("agents")).map_err(|e| e.to_string())?;
    let files = [
        (
            agents.join("agents").join(format!("{AGENT}.md")),
            agent_file(prompt),
        ),
        (
            agents.join("mcp_config.json"),
            mcp_config(server).to_string(),
        ),
        (agents.join("hooks.json"), hooks().to_string()),
        (agents.join(LAUNCHER), launcher(exe)),
    ];
    for (path, text) in files {
        helio_transport::identity::write_private(&path, text.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = agents.join(LAUNCHER);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::antigravity::TOOL_PREFIX;

    #[test]
    fn the_agent_has_only_read_file_and_helios_prompt() {
        let text = agent_file("You operate a real computer.");
        let (front, body) = text
            .strip_prefix("---\n")
            .and_then(|t| t.split_once("\n---\n"))
            .unwrap();
        for line in [
            "name: helio",
            "excludeDefaultComponents: true",
            "mainAgent: true",
            "tools: [read_file]",
        ] {
            assert!(front.lines().any(|l| l == line), "{line}");
        }
        assert!(body.trim().starts_with("You operate a real computer."));
        assert!(body.contains(SCREENSHOT_NOTE));
    }

    #[test]
    fn every_tool_is_eager_on_a_server_of_its_own_name() {
        let mut server = Map::new();
        server.insert("command".into(), "helio".into());
        let config = mcp_config(server);
        let entry = &config["mcpServers"][SERVER];
        assert_eq!(entry["command"], "helio");
        let tools = entry["tools"].as_object().unwrap();
        let names = crate::mcp::tool_list();
        assert_eq!(tools.len(), names.as_array().unwrap().len());
        assert_eq!(tools["screenshot"], json!({"eager": true}));
        assert!(entry["timeoutSeconds"].as_u64().unwrap() > 180);
        assert_eq!(format!("mcp_{SERVER}_"), TOOL_PREFIX);
    }

    #[test]
    fn the_hook_covers_every_built_in_the_agent_has() {
        let hook = &hooks()["helio-only"]["PreToolUse"][0];
        assert_eq!(hook["matcher"], BUILT_INS);
        let command = hook["hooks"][0]["command"].as_str().unwrap();
        assert!(command.ends_with(LAUNCHER));
        for tool in [
            "read_file",
            "call_mcp_tool",
            "list_resources",
            "read_resource",
            "manage_task",
        ] {
            assert!(BUILT_INS.contains(tool), "{tool}");
        }
    }

    #[test]
    fn the_run_reads_only_in_agys_brain_folder() {
        let run = run_settings(Path::new("/home/me/.gemini/antigravity-cli/brain"));
        assert_eq!(
            run["permissions"]["allow"],
            json!([
                "mcp(helio_run/*)",
                "read_file(/home/me/.gemini/antigravity-cli/brain)"
            ])
        );
    }

    #[test]
    fn the_launcher_quotes_the_programs_path() {
        let text = launcher(Path::new(
            "/Users/o'neil/Apps/Helio.app/Contents/MacOS/Helio",
        ));
        if cfg!(windows) {
            assert!(text.contains("mcp agy-hook"));
        } else {
            assert_eq!(
                text,
                "#!/bin/sh\nexec '/Users/o'\\''neil/Apps/Helio.app/Contents/MacOS/Helio' mcp \
                    agy-hook\n"
            );
        }
    }

    /// A conversation's folder as agy makes it, with one screenshot.
    fn conversation() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("brain/c1");
        let steps = folder.join(".system_generated/steps/2");
        std::fs::create_dir_all(&steps).unwrap();
        std::fs::write(steps.join("media_0.png"), b"png").unwrap();
        std::fs::write(folder.join("notes.md"), b"notes").unwrap();
        let shot = steps.join("media_0.png");
        (dir, folder, shot)
    }

    fn asks(folder: &Path, tool: &str, path: &str) -> Value {
        hook_decision(
            &json!({"artifactDirectoryPath": folder.display().to_string(),
            "hookEventName": "PreToolUse", "toolCall": {"name": tool, "args": {"Path": path}}}),
        )
    }

    #[test]
    fn the_hook_opens_the_conversations_screenshots_and_nothing_else() {
        let (dir, folder, shot) = conversation();
        let shot = shot.display().to_string();
        assert_eq!(asks(&folder, "read_file", &shot)["decision"], "allow");
        let refused = |path: &str| asks(&folder, "read_file", path)["decision"] == "deny";
        // Elsewhere in agy's folder, or out of it by `..`.
        assert!(refused(&folder.join("notes.md").display().to_string()));
        assert!(refused(&format!(
            "{}/../../../notes.md",
            folder.join(".system_generated/steps/2").display()
        )));
        assert!(refused(&dir.path().display().to_string()));
        // As a URL, missing, relative.
        assert!(refused(&format!("file://{shot}")));
        assert!(refused(
            &folder
                .join(".system_generated/steps/2/media_9.png")
                .display()
                .to_string()
        ));
        assert!(refused("media_0.png"));
        // Another conversation's screenshot.
        let other = dir.path().join("brain/c2");
        std::fs::create_dir_all(other.join(".system_generated/steps")).unwrap();
        assert_eq!(asks(&other, "read_file", &shot)["decision"], "deny");
        // The other built-ins, and nonsense.
        assert_eq!(asks(&folder, "read_resource", &shot)["decision"], "deny");
        assert_eq!(hook_decision(&Value::Null)["decision"], "deny");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_file_is_not_a_screenshot() {
        let (dir, folder, _) = conversation();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, b"key").unwrap();
        let link = folder.join(".system_generated/steps/2/media_1.png");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert_eq!(
            asks(&folder, "read_file", &link.display().to_string())["decision"],
            "deny"
        );
    }

    #[test]
    fn the_workspace_files_are_the_users_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = Map::new();
        server.insert("serverUrl".into(), "http://127.0.0.1:1/mcp".into());
        server.insert("headers".into(), json!({"Authorization": "Bearer secret"}));
        write_workspace(dir.path(), "prompt", server, Path::new("/bin/helio")).unwrap();
        let config = dir.path().join(".agents/mcp_config.json");
        let read: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(
            read["mcpServers"][SERVER]["headers"]["Authorization"],
            "Bearer secret"
        );
        assert!(dir.path().join(".agents/agents/helio.md").is_file());
        assert!(dir.path().join(".agents/hooks.json").is_file());
        assert!(dir.path().join(".agents").join(LAUNCHER).is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&config).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
