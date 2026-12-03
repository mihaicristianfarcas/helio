//! The install module's tests: each agent's file on a made-up computer.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::*;

fn computer() -> (tempfile::TempDir, Places) {
    let dir = tempfile::tempdir().unwrap();
    let places = Places {
        home: dir.path().to_path_buf(),
        env: HashMap::new(),
    };
    (dir, places)
}

fn helio() -> Server {
    Server {
        command: "/Applications/Helio.app/Contents/MacOS/Helio".into(),
        args: vec!["mcp".into()],
    }
}

fn read(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn an_agent_that_is_not_here_is_left_alone() {
    let (_d, places) = computer();
    for app in App::ALL {
        assert_eq!(state(app, &places, &helio()), State::Missing, "{app:?}");
        assert!(add(app, &places, &helio()).is_err());
    }
    assert!(std::fs::read_dir(&places.home).unwrap().next().is_none());
}

#[test]
fn claude_code_keeps_everything_else_in_its_file() {
    let (_d, places) = computer();
    let file = places.home.join(".claude.json");
    std::fs::write(
        &file,
        "{\n    \"numStartups\": 4,\n    \"mcpServers\": {\n        \"other\": {\"command\": \"x\"}\n    },\n    \"zeta\": true\n}\n",
    )
    .unwrap();
    assert_eq!(state(App::ClaudeCode, &places, &helio()), State::Absent);
    add(App::ClaudeCode, &places, &helio()).unwrap();
    assert_eq!(
        state(App::ClaudeCode, &places, &helio()),
        State::Added { current: true }
    );
    let text = std::fs::read_to_string(&file).unwrap();
    let keys: Vec<String> = read(&file).as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["numStartups", "mcpServers", "zeta"], "order kept");
    assert!(text.contains("\n    \"numStartups\""), "indentation kept");
    let doc = read(&file);
    assert_eq!(doc["mcpServers"]["other"]["command"], "x");
    assert_eq!(doc["mcpServers"]["helio"]["type"], "stdio");
    assert_eq!(doc["mcpServers"]["helio"]["args"][0], "mcp");

    remove(App::ClaudeCode, &places).unwrap();
    assert_eq!(state(App::ClaudeCode, &places, &helio()), State::Absent);
    assert_eq!(read(&file)["mcpServers"]["other"]["command"], "x");
}

#[test]
fn claude_config_dir_moves_claude_code_settings() {
    let (_d, mut places) = computer();
    let moved = places.home.join("profile");
    std::fs::create_dir_all(&moved).unwrap();
    places
        .env
        .insert("CLAUDE_CONFIG_DIR".into(), moved.display().to_string());
    add(App::ClaudeCode, &places, &helio()).unwrap_err();
    std::fs::write(moved.join(".claude.json"), "{}").unwrap();
    add(App::ClaudeCode, &places, &helio()).unwrap();
    assert!(read(&moved.join(".claude.json"))["mcpServers"]["helio"].is_object());
}

#[test]
fn another_copy_of_helio_is_seen_and_replaced() {
    let (_d, places) = computer();
    std::fs::create_dir_all(places.home.join(".cursor")).unwrap();
    let old = Server {
        command: "/old/helio".into(),
        args: vec!["mcp".into()],
    };
    add(App::Cursor, &places, &old).unwrap();
    assert_eq!(
        state(App::Cursor, &places, &helio()),
        State::Added { current: false }
    );
    add(App::Cursor, &places, &helio()).unwrap();
    assert_eq!(
        state(App::Cursor, &places, &helio()),
        State::Added { current: true }
    );
}

#[test]
fn codex_toml_keeps_its_comments_and_tables() {
    let (_d, places) = computer();
    let dir = places.home.join(".codex");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.toml");
    std::fs::write(
        &file,
        "# my settings\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n",
    )
    .unwrap();
    add(App::Codex, &places, &helio()).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("# my settings\nmodel = \"gpt-5\""),
        "{text}"
    );
    assert!(text.contains("[mcp_servers.helio]"), "{text}");
    assert!(text.contains("[mcp_servers.other]"), "{text}");
    assert_eq!(
        state(App::Codex, &places, &helio()),
        State::Added { current: true }
    );
    remove(App::Codex, &places).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("helio") && text.contains("[mcp_servers.other]"));
}

#[test]
fn a_new_codex_file_gets_one_table_for_the_server() {
    let (_d, places) = computer();
    std::fs::create_dir_all(places.home.join(".codex")).unwrap();
    add(App::Codex, &places, &helio()).unwrap();
    let text = std::fs::read_to_string(places.home.join(".codex/config.toml")).unwrap();
    assert_eq!(
        text,
        "[mcp_servers.helio]\ncommand = \"/Applications/Helio.app/Contents/MacOS/Helio\"\nargs = [\"mcp\"]\n"
    );
}

#[test]
fn each_agent_gets_the_shape_it_reads() {
    let (_d, places) = computer();
    for dir in [".config/opencode", ".copilot", ".config/amp", ".factory"] {
        std::fs::create_dir_all(places.home.join(dir)).unwrap();
    }
    for app in [App::OpenCode, App::Copilot, App::Amp, App::Droid] {
        add(app, &places, &helio()).unwrap();
        assert_eq!(
            state(app, &places, &helio()),
            State::Added { current: true },
            "{app:?}"
        );
    }
    let open = read(&places.home.join(".config/opencode/opencode.json"));
    assert_eq!(
        open["mcp"]["helio"],
        json!({"type": "local", "command": ["/Applications/Helio.app/Contents/MacOS/Helio", "mcp"],
            "enabled": true, "timeout": 60000})
    );
    let copilot = read(&places.home.join(".copilot/mcp-config.json"));
    assert_eq!(copilot["mcpServers"]["helio"]["tools"], json!(["*"]));
    let amp = read(&places.home.join(".config/amp/settings.json"));
    assert!(amp["amp.mcpServers"]["helio"].is_object(), "a flat key");
    let droid = read(&places.home.join(".factory/mcp.json"));
    assert_eq!(droid["mcpServers"]["helio"]["type"], "stdio");
}

#[test]
fn the_newer_agents_get_their_files_and_shapes() {
    let (_d, places) = computer();
    // Crush is found by the data folder it makes on its first start.
    let crush_data = if cfg!(windows) {
        "AppData/Local/crush"
    } else {
        ".local/share/crush"
    };
    for dir in [
        ".gemini/antigravity-cli",
        ".qwen",
        crush_data,
        ".cline",
        ".config/kilo",
    ] {
        std::fs::create_dir_all(places.home.join(dir)).unwrap();
    }
    for app in [
        App::Antigravity,
        App::Qwen,
        App::Crush,
        App::Cline,
        App::Kilo,
    ] {
        assert_eq!(state(app, &places, &helio()), State::Absent, "{app:?}");
        add(app, &places, &helio()).unwrap();
        assert_eq!(
            state(app, &places, &helio()),
            State::Added { current: true },
            "{app:?}"
        );
    }
    let plain = json!({"command": "/Applications/Helio.app/Contents/MacOS/Helio", "args": ["mcp"]});
    let agy = read(&places.home.join(".gemini/config/mcp_config.json"));
    assert_eq!(agy["mcpServers"]["helio"], plain);
    let qwen = read(&places.home.join(".qwen/settings.json"));
    assert_eq!(qwen["mcpServers"]["helio"], plain);
    // Crush's settings folder is made, beside the data folder it had.
    let crush = read(&places.home.join(".config/crush/crush.json"));
    assert_eq!(crush["mcp"]["helio"]["type"], "stdio");
    let cline = read(
        &places
            .home
            .join(".cline/data/settings/cline_mcp_settings.json"),
    );
    assert_eq!(cline["mcpServers"]["helio"]["type"], "stdio");
    let kilo = read(&places.home.join(".config/kilo/kilo.json"));
    assert_eq!(kilo["mcp"]["helio"]["timeout"], 60000);
    for app in [
        App::Antigravity,
        App::Qwen,
        App::Crush,
        App::Cline,
        App::Kilo,
    ] {
        remove(app, &places).unwrap();
        assert_eq!(state(app, &places, &helio()), State::Absent, "{app:?}");
    }
}

#[test]
fn gemini_cli_alone_is_not_antigravity() {
    let (_d, places) = computer();
    std::fs::create_dir_all(places.home.join(".gemini")).unwrap();
    assert_eq!(state(App::Gemini, &places, &helio()), State::Absent);
    assert_eq!(state(App::Antigravity, &places, &helio()), State::Missing);
}

#[test]
fn kilo_code_gets_the_file_it_writes_itself() {
    let (_d, places) = computer();
    let dir = places.home.join(".config/kilo");
    std::fs::create_dir_all(&dir).unwrap();
    // Kept from OpenCode: Kilo Code reads and writes it while no kilo.json
    // or kilo.jsonc is there.
    std::fs::write(dir.join("opencode.json"), r#"{"theme": "dark"}"#).unwrap();
    add(App::Kilo, &places, &helio()).unwrap();
    let doc = read(&dir.join("opencode.json"));
    assert_eq!(doc["theme"], "dark");
    assert!(doc["mcp"]["helio"].is_object());
    assert!(!dir.join("kilo.json").exists());
}

#[test]
fn the_newer_agents_follow_their_variables() {
    let (d, mut places) = computer();
    let elsewhere = d.path().join("elsewhere");
    let set = |places: &mut Places, key: &str, dir: &str| {
        places
            .env
            .insert(key.into(), elsewhere.join(dir).display().to_string());
    };
    set(&mut places, "QWEN_HOME", "qwen");
    set(&mut places, "CRUSH_GLOBAL_CONFIG", "crush");
    set(&mut places, "CLINE_MCP_SETTINGS_PATH", "cline/mcp.json");
    set(&mut places, "KILO_CONFIG_DIR", "kilo");
    for dir in ["qwen", "crush", "cline", "kilo"] {
        std::fs::create_dir_all(elsewhere.join(dir)).unwrap();
    }
    for app in [App::Qwen, App::Crush, App::Cline, App::Kilo] {
        add(app, &places, &helio()).unwrap();
    }
    assert!(read(&elsewhere.join("qwen/settings.json"))["mcpServers"]["helio"].is_object());
    assert!(read(&elsewhere.join("crush/crush.json"))["mcp"]["helio"].is_object());
    assert!(read(&elsewhere.join("cline/mcp.json"))["mcpServers"]["helio"].is_object());
    assert!(read(&elsewhere.join("kilo/kilo.json"))["mcp"]["helio"].is_object());
    // Nothing in the home folder's defaults.
    assert!(std::fs::read_dir(&places.home)
        .unwrap()
        .all(|e| e.unwrap().file_name() == "elsewhere"));
}

#[test]
fn a_file_with_comments_is_not_rewritten() {
    let (_d, places) = computer();
    let dir = places.home.join(".config/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    let jsonc = "{\n  // mine\n  \"theme\": \"dark\"\n}\n";
    std::fs::write(dir.join("opencode.jsonc"), jsonc).unwrap();
    assert!(matches!(
        state(App::OpenCode, &places, &helio()),
        State::Unreadable(_)
    ));
    assert!(add(App::OpenCode, &places, &helio()).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap(),
        jsonc
    );
}

#[test]
fn diri_accounts_with_homes_of_their_own_get_it() {
    let (_d, mut places) = computer();
    let diri = places.home.join("diri");
    std::fs::create_dir_all(&diri).unwrap();
    places
        .env
        .insert("DIRI_APP_SUPPORT".into(), diri.display().to_string());
    assert!(matches!(
        state(App::Diri, &places, &helio()),
        State::Shared(_)
    ));
    let codex = places.home.join("accounts/work-codex");
    let claude = places.home.join("accounts/work-claude");
    let accounts = json!({"profiles": [
        {"id": "a", "label": "Work", "agent": "codex", "config_home": codex},
        {"id": "b", "label": "Work", "agent": "claude-code", "config_home": claude},
        {"id": "c", "label": "Shared", "agent": "claude-code",
            "config_home": places.home.join(".claude"), "login_store": "/x"},
        {"id": "d", "label": "Remote", "agent": "codex", "config_home": "/r", "host": "box"},
    ]});
    std::fs::write(diri.join("accounts.json"), accounts.to_string()).unwrap();
    assert_eq!(state(App::Diri, &places, &helio()), State::Absent);
    add(App::Diri, &places, &helio()).unwrap();
    assert!(std::fs::read_to_string(codex.join("config.toml"))
        .unwrap()
        .contains("[mcp_servers.helio]"));
    assert!(read(&claude.join(".claude.json"))["mcpServers"]["helio"].is_object());
    assert!(!Path::new("/r/config.toml").exists());
    assert_eq!(
        state(App::Diri, &places, &helio()),
        State::Added { current: true }
    );
    remove(App::Diri, &places).unwrap();
    assert_eq!(state(App::Diri, &places, &helio()), State::Absent);
}

#[cfg(unix)]
#[test]
fn a_new_settings_file_is_the_owners_alone_and_an_old_one_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, places) = computer();
    std::fs::create_dir_all(places.home.join(".gemini")).unwrap();
    add(App::Gemini, &places, &helio()).unwrap();
    let file = places.home.join(".gemini/settings.json");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    remove(App::Gemini, &places).unwrap();
    assert_eq!(mode(&file), 0o644);
}

#[cfg(unix)]
#[test]
fn the_text_never_lands_in_a_file_wider_than_its_own() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, places) = computer();
    let dir = places.home.join(".gemini");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.json");
    std::fs::write(&file, r#"{"token": "DUMMY-SECRET"}"#).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    // Where the temporary file goes, a link to a file others may read
    // (a stale one, or another's): it is not written through.
    let open = dir.join("open.txt");
    std::fs::write(&open, "").unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o644)).unwrap();
    let temp = file.with_extension(format!("helio-{}.tmp", std::process::id()));
    std::os::unix::fs::symlink(&open, &temp).unwrap();
    add(App::Gemini, &places, &helio()).unwrap();
    assert_eq!(std::fs::read_to_string(&open).unwrap(), "");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&open), 0o644);
    assert_eq!(mode(&file), 0o600);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("DUMMY-SECRET") && text.contains("mcp"),
        "{text}"
    );
    assert!(!temp.exists());
}

#[test]
fn apps_are_named_as_people_type_them() {
    assert_eq!(App::parse("claude"), Some(App::ClaudeCode));
    assert_eq!(App::parse("Claude Code"), Some(App::ClaudeCode));
    assert_eq!(App::parse("opencode"), Some(App::OpenCode));
    assert_eq!(App::parse("agy"), Some(App::Antigravity));
    assert_eq!(App::parse("Antigravity CLI"), Some(App::Antigravity));
    assert_eq!(App::parse("kilocode"), Some(App::Kilo));
    assert_eq!(App::parse("qwen"), Some(App::Qwen));
    assert_eq!(App::parse("vim"), None);
    // Every agent by its own id and name.
    for app in App::ALL {
        assert_eq!(App::parse(app.id()), Some(app));
        assert_eq!(App::parse(app.name()), Some(app));
    }
}
