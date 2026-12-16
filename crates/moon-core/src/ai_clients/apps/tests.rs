use std::path::Path;

use base64::Engine;
use serde_json::{Value, json};

use super::{Configured, How, chatgpt, command, install_link, vscode};
use crate::ai_clients::config_file::{ConfigFile, Format};
use crate::ai_clients::{Error, Next, Registration, SERVER_NAME, ServerCommand};

/// The command of a terminal in `folder`.
fn server(folder: &str) -> ServerCommand {
    let program = std::env::temp_dir().join(folder).join("MoonTerminal.exe");
    ServerCommand::new(&program, &["mcp-stdio"]).unwrap()
}

#[test]
fn an_install_link_survives_every_way_it_is_decoded() {
    for folder in ["a", "ab", "abc", "Мой O'Neil & 100% + co", "USER~1 ??>> 🌙"] {
        let server = server(folder);
        let link = install_link("x://add", &server);
        let config = link
            .strip_prefix("x://add?name=MoonTerminal&config=")
            .unwrap();
        // Nothing a second percent-decoding or a form decoding could change.
        assert!(
            config.bytes().all(|b| b.is_ascii_alphanumeric()),
            "{config}"
        );
        let json = base64::engine::general_purpose::STANDARD
            .decode(config)
            .unwrap();
        // The same text whether it is read as UTF-8 or byte by byte.
        assert!(json.is_ascii());
        let entry: Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(
            entry,
            json!({ "command": server.program(), "args": ["mcp-stdio"] })
        );
    }
}

#[test]
fn a_link_is_never_opened_over_a_server_of_the_users_or_a_broken_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    let client = Configured {
        file: ConfigFile {
            path: path.clone(),
            format: Format::Json("mcpServers"),
        },
        how: How::Link {
            app: dir.path().join("no-such-program"),
            flags: &[],
            base: "x://add",
        },
        changed: Next::Nothing,
    };
    std::fs::write(
        &path,
        r#"{"mcpServers":{"MoonTerminal":{"command":"npx"}}}"#,
    )
    .unwrap();
    assert!(matches!(
        client.connect(&server("here")),
        Err(Error::NameTaken)
    ));
    assert!(matches!(
        client.disconnect(&server("here")),
        Err(Error::NameTaken)
    ));
    std::fs::write(&path, "{ // mine\n}").unwrap();
    let refused = client.connect(&server("here"));
    assert!(
        matches!(&refused, Err(Error::Local(why)) if why.starts_with("read ")),
        "{refused:?}"
    );
}

/// Connect, move and disconnect `client`, whose file is `path`, next to another server.
fn assert_whole_life(client: &Configured, path: &Path) {
    let here = server("Мой O'Neil & 100% co");
    let moved = server("moved");
    assert_eq!(client.connect(&here).unwrap(), client.changed);
    assert_eq!(client.connect(&here).unwrap(), Next::Nothing);
    assert!(matches!(
        client.registration(&moved).unwrap(),
        Registration::Elsewhere(_)
    ));
    assert_eq!(client.connect(&moved).unwrap(), client.changed);
    assert_eq!(client.disconnect(&moved).unwrap(), client.changed);
    assert_eq!(client.disconnect(&moved).unwrap(), Next::Nothing);
    assert_eq!(client.registration(&here).unwrap(), Registration::Absent);
    let text = std::fs::read_to_string(path).unwrap();
    assert!(
        text.contains("other") && !text.contains(SERVER_NAME),
        "{text}"
    );
}

#[test]
fn a_file_of_ours_to_edit_goes_through_the_whole_life() {
    for (format, text) in [
        (Format::Toml, "[mcp_servers.other]\ncommand = \"x\"\n"),
        (
            Format::Json("mcpServers"),
            r#"{"mcpServers":{"other":{"command":"x"}}}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        std::fs::write(&path, text).unwrap();
        let client = Configured {
            file: ConfigFile {
                path: path.clone(),
                format,
            },
            how: How::File,
            changed: Next::Restart,
        };
        assert_whole_life(&client, &path);
    }
}

/// The file we write, read by Codex itself in a home of its own.
#[test]
#[ignore = "needs `codex` in PATH"]
fn live_codex_reads_the_server_we_write() {
    let home = tempfile::tempdir().unwrap();
    let mut client = chatgpt().expect("Codex is not installed");
    client.file.path = home.path().join("config.toml");
    let server = server("Мой O'Neil & 100% co");
    assert_eq!(client.connect(&server).unwrap(), Next::Restart);
    let output = std::process::Command::new(command("codex").unwrap())
        .args(["mcp", "get", SERVER_NAME, "--json"])
        .env("CODEX_HOME", home.path())
        .output()
        .unwrap();
    let seen: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(seen["enabled"], true);
    assert_eq!(seen["transport"]["command"], server.program());
    assert_eq!(seen["transport"]["args"], json!(["mcp-stdio"]));
}

/// In a profile of its own: the developer's is never touched, and no window is opened.
#[test]
#[ignore = "needs an installed VS Code"]
fn live_vscode_takes_the_server_by_its_command() {
    let profile = tempfile::tempdir().unwrap();
    let mut code = vscode().expect("VS Code is not installed");
    let path = profile.path().join("Code").join("User").join("mcp.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"servers":{"other":{"command":"x"}}}"#).unwrap();
    code.file.path = path.clone();
    // Where it looks for the folder `Code`; the files it starts inherit it.
    std::env::set_var("VSCODE_APPDATA", profile.path());
    assert_whole_life(&code, &path);
}
