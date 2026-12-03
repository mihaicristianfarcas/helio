//! The agents' settings files: reading the server's entry, and writing it in
//! or taking it out, leaving the rest of each file as it was.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::agents::{Shape, Target};
use super::{Server, NAME, TOOL_TIMEOUT_MS};

/// The server's entry in `t`, if there is one.
pub(super) fn read_entry(t: &Target) -> Result<Option<Server>, String> {
    match t {
        Target::Json { path, key, shape } => {
            let Some(doc) = read_json(path)? else {
                return Ok(None);
            };
            Ok(doc
                .get(*key)
                .and_then(|servers| servers.get(NAME))
                .map(|e| entry_server(e, *shape)))
        }
        Target::CodexToml { path } => {
            let Some(doc) = read_toml(path)? else {
                return Ok(None);
            };
            let Some(entry) = doc
                .get("mcp_servers")
                .and_then(|s| s.get(NAME))
                .and_then(|e| e.as_table_like())
            else {
                return Ok(None);
            };
            let command = entry
                .get("command")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string();
            let args = entry
                .get("args")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Ok(Some(Server { command, args }))
        }
    }
}

/// What an entry starts, whatever its shape.
fn entry_server(entry: &Value, shape: Shape) -> Server {
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    if shape == Shape::OpenCode {
        let mut argv = strings(entry.get("command")).into_iter();
        return Server {
            command: argv.next().unwrap_or_default(),
            args: argv.collect(),
        };
    }
    Server {
        command: entry
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        args: strings(entry.get("args")),
    }
}

fn new_entry(server: &Server, shape: Shape) -> Value {
    match shape {
        Shape::Plain => json!({"command": server.command, "args": server.args}),
        Shape::Stdio => {
            json!({"type": "stdio", "command": server.command, "args": server.args})
        }
        Shape::OpenCode => json!({"type": "local", "command": server.argv(), "enabled": true,
            "timeout": TOOL_TIMEOUT_MS}),
        Shape::Copilot => json!({"type": "local", "command": server.command,
            "args": server.args, "tools": ["*"]}),
    }
}

/// Put the server's entry in `t` (`Some`), or take it out (`None`).
pub(super) fn edit(t: &Target, server: Option<&Server>) -> Result<(), String> {
    match t {
        Target::Json { path, key, shape } => {
            let existing = std::fs::read_to_string(path).ok();
            let mut doc = match read_json(path)? {
                Some(doc) => doc,
                None if server.is_none() => return Ok(()),
                None => Value::Object(Map::new()),
            };
            let Some(root) = doc.as_object_mut() else {
                return Err(format!("{} is not a JSON object.", path.display()));
            };
            match server {
                Some(server) => {
                    let servers = root
                        .entry(key.to_string())
                        .or_insert_with(|| Value::Object(Map::new()));
                    let Some(servers) = servers.as_object_mut() else {
                        return Err(format!("\"{key}\" in {} is not an object.", path.display()));
                    };
                    servers.insert(NAME.into(), new_entry(server, *shape));
                }
                None => {
                    let gone = root
                        .get_mut(*key)
                        .and_then(Value::as_object_mut)
                        .and_then(|s| s.shift_remove(NAME));
                    if gone.is_none() {
                        return Ok(());
                    }
                }
            }
            let indent = existing.as_deref().map(indent_of).unwrap_or(2);
            write(path, &pretty(&doc, indent))
        }
        Target::CodexToml { path } => {
            let mut doc = match read_toml(path)? {
                Some(doc) => doc,
                None if server.is_none() => return Ok(()),
                None => toml_edit::DocumentMut::new(),
            };
            match server {
                Some(server) => {
                    let servers = doc
                        .entry("mcp_servers")
                        .or_insert_with(|| {
                            let mut t = toml_edit::Table::new();
                            // `[mcp_servers.helio]`, not an empty
                            // `[mcp_servers]` above it.
                            t.set_implicit(true);
                            toml_edit::Item::Table(t)
                        })
                        .as_table_like_mut()
                        .ok_or_else(|| {
                            format!("mcp_servers in {} is not a table.", path.display())
                        })?;
                    let mut entry = toml_edit::Table::new();
                    entry["command"] = toml_edit::value(server.command.as_str());
                    let mut args = toml_edit::Array::new();
                    for a in &server.args {
                        args.push(a.as_str());
                    }
                    entry["args"] = toml_edit::value(args);
                    servers.insert(NAME, toml_edit::Item::Table(entry));
                }
                None => {
                    let gone = doc
                        .get_mut("mcp_servers")
                        .and_then(|s| s.as_table_like_mut())
                        .and_then(|s| s.remove(NAME));
                    if gone.is_none() {
                        return Ok(());
                    }
                }
            }
            write(path, &doc.to_string())
        }
    }
}

/// The file's JSON; `None` if there is no file (or it is empty).
fn read_json(path: &Path) -> Result<Option<Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&text).map(Some).map_err(|e| {
        format!(
            "{} is not plain JSON (comments?), so it is left as it is: {e}. Add the \
                server there by hand.",
            path.display()
        )
    })
}

fn read_toml(path: &Path) -> Result<Option<toml_edit::DocumentMut>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.parse::<toml_edit::DocumentMut>()
        .map(Some)
        .map_err(|e| {
            format!(
                "{} could not be read, so it is left as it is: {e}",
                path.display()
            )
        })
}

/// The indentation the file uses (spaces before its first indented line).
fn indent_of(text: &str) -> usize {
    text.lines()
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .find(|&n| n > 0)
        .unwrap_or(2)
}

fn pretty(doc: &Value, indent: usize) -> String {
    use serde::Serialize;
    let spaces = " ".repeat(indent);
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(spaces.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    // Serializing a Value into a Vec cannot fail.
    let _ = doc.serialize(&mut ser);
    let mut text = String::from_utf8(out).unwrap_or_default();
    text.push('\n');
    text
}

/// Replace `path` with `text`: a temporary file beside it, renamed over it,
/// with the old file's permissions (a new one is the owner's alone: it
/// names a program to run). The temporary file is made new, with those
/// permissions, before any text is in it: the text, which can hold the
/// other agent's tokens, is never in a file others may read, nor written
/// through a file or link already at that name.
fn write(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let temp = path.with_extension(format!("helio-{}.tmp", std::process::id()));
    // A stale one (a crash, a link) goes: the link, not what it names.
    let _ = std::fs::remove_file(&temp);
    let permissions = std::fs::metadata(path).map(|m| m.permissions());
    #[cfg(unix)]
    let permissions = permissions.or_else(|_| {
        use std::os::unix::fs::PermissionsExt;
        Ok::<_, std::io::Error>(std::fs::Permissions::from_mode(0o600))
    });
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Ok(p) = &permissions {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Narrowed by the umask: never wider than the old file.
        options.mode(p.mode() & 0o777);
    }
    let mut file = options.open(&temp).map_err(fail)?;
    let written = (|| {
        // Exactly the old file's (the umask may have narrowed it), before
        // the text on Unix; on Windows after, as a read-only flag would
        // refuse the write.
        #[cfg(unix)]
        if let Ok(p) = &permissions {
            file.set_permissions(p.clone())?;
        }
        file.write_all(text.as_bytes())?;
        #[cfg(not(unix))]
        if let Ok(p) = &permissions {
            file.set_permissions(p.clone())?;
        }
        Ok(())
    })();
    drop(file);
    written
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            fail(e)
        })
}
