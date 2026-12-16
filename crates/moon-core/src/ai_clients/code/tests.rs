use std::path::PathBuf;

use serde_json::{Value, json};

use super::{ClaudeCode, classify, command_line, powershell_quote, sh_quote};
use crate::ai_clients::{Error, Next, Registration, SERVER_NAME, ServerCommand};

/// A folder whose name needs every kind of quoting.
const AWKWARD: &str = "Мой O'Neil\u{2019}s & $HOME co";

/// An absolute path of a terminal in `folder`.
fn terminal(folder: &str) -> PathBuf {
    std::env::temp_dir().join(folder).join("MoonTerminal.exe")
}

/// The planned command of a terminal in `folder`.
fn server(folder: &str) -> ServerCommand {
    ServerCommand::new(&terminal(folder), &["mcp-stdio"]).unwrap()
}

/// The entry Claude Code 2.1.332 writes for a terminal in `folder`.
fn entry(folder: &str) -> Value {
    json!({ "type": "stdio", "command": terminal(folder), "args": ["mcp-stdio"], "env": {} })
}

#[test]
fn only_an_untouched_entry_of_ours_is_ours() {
    let server = server("here");
    let check = |entry: &Value| classify(entry, &server);
    assert_eq!(check(&Value::Null), Registration::Absent);
    assert_eq!(check(&entry("here")), Registration::Current);
    let moved = terminal("there").to_str().unwrap().to_owned();
    assert_eq!(check(&entry("there")), Registration::Elsewhere(moved));

    for (field, value) in [
        ("command", json!("npx")),
        ("command", Value::Null),
        ("args", json!(["mcp-stdio", "--verbose"])),
        ("env", json!({ "KEY": "1" })),
        ("type", json!("http")),
        ("timeout", json!(5)),
    ] {
        let mut edited = entry("here");
        edited[field] = value;
        assert_eq!(check(&edited), Registration::Foreign, "{field}");
    }
    let mut bare = entry("here");
    bare.as_object_mut().unwrap().remove("args");
    assert_eq!(check(&bare), Registration::Foreign);
}

#[cfg(windows)]
#[test]
fn a_path_in_another_case_is_the_same_terminal() {
    let mut lower = entry("here");
    lower["command"] = json!(terminal("here").to_str().unwrap().to_lowercase());
    assert_eq!(classify(&lower, &server("here")), Registration::Current);
}

#[test]
fn the_manual_command_keeps_the_separator_from_powershell() {
    let line = command_line(&server("plain"), powershell_quote);
    let path = terminal("plain");
    assert_eq!(
        line,
        format!(
            "claude mcp add --scope user --transport stdio MoonTerminal '--' '{}' mcp-stdio",
            path.display()
        )
    );
}

/// Run `line` in `shell` with `claude` replaced by a function printing its arguments, and compare
/// them with what is passed when the terminal runs the command itself.
fn assert_shell_passes(shell: &str, flags: &[&str], script: String) {
    let output = std::process::Command::new(shell)
        .args(flags)
        .arg(script)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let words: Vec<&str> = text.lines().collect();
    assert_eq!(words, super::add_args(&server(AWKWARD)));
}

#[cfg(windows)]
#[test]
fn powershell_passes_the_manual_command_whole() {
    let line = command_line(&server(AWKWARD), powershell_quote);
    let script = format!(
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); \
         function claude {{ $args }}; {line}"
    );
    assert_shell_passes("powershell.exe", &["-NoProfile", "-Command"], script);
}

#[cfg(unix)]
#[test]
fn sh_passes_the_manual_command_whole() {
    let line = command_line(&server(AWKWARD), sh_quote);
    let script = format!("claude() {{ printf '%s\\n' \"$@\"; }}; {line}");
    assert_shell_passes("sh", &["-c"], script);
}

#[test]
fn an_apostrophe_is_escaped_for_sh() {
    assert_eq!(sh_quote("O'Neil"), r"'O'\''Neil'");
}

#[cfg(windows)]
#[test]
fn the_search_skips_the_desktop_alias_and_npms_wrapper() {
    use super::program_in;

    let root = tempfile::tempdir().unwrap();
    let touch = |path: &std::path::Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    };
    let alias = root.path().join("WindowsApps");
    touch(&alias.join("Claude.exe"));
    assert_eq!(program_in(&alias), None);

    let npm = root.path().join("npm");
    touch(&npm.join("claude.cmd"));
    assert_eq!(program_in(&npm), Some(npm.join("claude.cmd")));
    let program = npm.join(r"node_modules\@anthropic-ai\claude-code\bin\claude.exe");
    touch(&program);
    assert_eq!(program_in(&npm), Some(program));
}

/// The whole life of a registration in the Claude Code installed here, in a profile of its own:
/// the developer's is never touched.
#[test]
#[ignore = "needs an installed Claude Code"]
fn live_claude_code_keeps_other_servers() {
    let profile = tempfile::tempdir().unwrap();
    let file = profile.path().join(".claude.json");
    let other =
        json!({ "type": "stdio", "command": "other", "args": ["--x"], "env": { "K": "V" } });
    let write = |servers: Value| {
        let config = json!({ "numStartups": 7, "mcpServers": servers });
        std::fs::write(&file, config.to_string()).unwrap();
    };
    let read = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let code = ClaudeCode {
        config_dir: Some(profile.path().to_path_buf()),
        ..ClaudeCode::detect().expect("Claude Code is not installed")
    };
    let here = server(AWKWARD);

    assert_eq!(code.registration(&here).unwrap(), Registration::Absent);
    write(json!({ "other": other }));
    assert_eq!(code.connect(&here).unwrap(), Next::Restart);
    assert_eq!(code.registration(&here).unwrap(), Registration::Current);
    assert_eq!(code.connect(&here).unwrap(), Next::Nothing);

    let moved = server("moved");
    assert!(matches!(
        code.registration(&moved).unwrap(),
        Registration::Elsewhere(_)
    ));
    assert_eq!(code.connect(&moved).unwrap(), Next::Restart);
    assert_eq!(code.registration(&moved).unwrap(), Registration::Current);

    code.disconnect(&moved).unwrap();
    code.disconnect(&moved).unwrap();
    assert_eq!(read()["mcpServers"], json!({ "other": other }));
    assert_eq!(read()["numStartups"], 7);

    let foreign = json!({ "other": other, SERVER_NAME: other });
    write(foreign.clone());
    assert!(matches!(code.connect(&here), Err(Error::NameTaken)));
    assert!(matches!(code.disconnect(&here), Err(Error::NameTaken)));
    assert_eq!(read()["mcpServers"], foreign);

    // A profile that still has the older file: Claude Code keeps to it, and so does the check.
    std::fs::write(profile.path().join(".config.json"), r#"{"numStartups":7}"#).unwrap();
    assert_eq!(code.connect(&here).unwrap(), Next::Restart);
    code.disconnect(&here).unwrap();
    assert_eq!(code.registration(&here).unwrap(), Registration::Absent);
    assert_eq!(read()["mcpServers"], foreign);
}
