use std::path::PathBuf;

use serde_json::{Value, json};

use super::{ConfigFile, Format};
use crate::ai_clients::{Error, Registration, SERVER_NAME, ServerCommand};

/// An absolute path of a terminal in `folder`.
fn terminal(folder: &str) -> String {
    let path = std::env::temp_dir().join(folder).join("MoonTerminal.exe");
    path.to_str().unwrap().to_owned()
}

/// The command of a terminal in `folder`.
fn server(folder: &str) -> ServerCommand {
    ServerCommand::new(&PathBuf::from(terminal(folder)), &["mcp-stdio"]).unwrap()
}

/// A file of `format` holding `text`, in a folder of its own.
fn file(format: Format, text: &str) -> (tempfile::TempDir, ConfigFile) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    std::fs::write(&path, text).unwrap();
    (dir, ConfigFile { path, format })
}

/// Both the reader and the comment-preserving editor can echo a duplicate server name.
#[test]
fn private_toml_keys_stay_out_of_client_errors() {
    let (_dir, file) = file(Format::Toml, "[PRIVATE]\n[PRIVATE]");
    for refusal in [
        file.registration(&server("here")).map(drop),
        file.remove(SERVER_NAME),
    ] {
        let Err(Error::Local(why)) = refusal else {
            panic!("expected duplicate table");
        };
        assert!(
            why.contains("line 2, column ") && !why.contains("PRIVATE"),
            "{why}"
        );
    }
}

/// What `file` holds now.
fn text(file: &ConfigFile) -> String {
    std::fs::read_to_string(&file.path).unwrap()
}

const CODEX: &str = r#"# mine
model = "gpt"   # keep

[mcp_servers.other]
command = 'C:\other.exe'

[mcp_servers.other.env]
KEY = "secret"

[projects.'c:\work']
trust_level = "trusted"
"#;

#[test]
fn a_toml_file_gets_our_table_and_gets_back_to_what_it_was() {
    let (_dir, file) = file(Format::Toml, CODEX);
    let server = server("Мой O'Neil & co");
    assert_eq!(file.registration(&server).unwrap(), Registration::Absent);

    file.insert(&server).unwrap();
    assert_eq!(file.registration(&server).unwrap(), Registration::Current);
    let mut config: Value = toml::from_str(&text(&file)).unwrap();
    let ours = config["mcp_servers"]
        .as_object_mut()
        .unwrap()
        .remove(SERVER_NAME);
    assert_eq!(
        ours,
        Some(json!({ "command": terminal("Мой O'Neil & co"), "args": ["mcp-stdio"] }))
    );
    assert_eq!(config, toml::from_str::<Value>(CODEX).unwrap());

    file.remove(SERVER_NAME).unwrap();
    assert_eq!(text(&file), CODEX);
}

#[test]
fn a_moved_entry_keeps_what_the_application_added_to_it() {
    let allowed = "\n[mcp_servers.MoonTerminal.tools.market_read]\napproval_mode = \"approve\"\n";
    let (_dir, file) = file(Format::Toml, "");
    file.insert(&server("there")).unwrap();
    std::fs::write(&file.path, text(&file) + allowed).unwrap();

    assert_eq!(
        file.registration(&server("here")).unwrap(),
        Registration::Elsewhere(terminal("there"))
    );
    file.insert(&server("here")).unwrap();
    assert_eq!(
        file.registration(&server("here")).unwrap(),
        Registration::Current
    );
    assert!(text(&file).contains(allowed), "{}", text(&file));
    file.remove(SERVER_NAME).unwrap();
    assert!(!text(&file).contains(SERVER_NAME), "{}", text(&file));
}

#[test]
fn servers_in_one_toml_line_are_edited_too() {
    let (_dir, file) = file(
        Format::Toml,
        "mcp_servers = { other = { command = \"x\" } }\n[a]\nb = 1\n",
    );
    file.insert(&server("here")).unwrap();
    assert_eq!(
        file.registration(&server("here")).unwrap(),
        Registration::Current
    );
    let config: Value = toml::from_str(&text(&file)).unwrap();
    assert_eq!(config["mcp_servers"]["other"], json!({ "command": "x" }));
    assert_eq!(config["a"], json!({ "b": 1 }));
}

#[test]
fn a_json_file_keeps_everything_else() {
    let before = json!({
        "mcpServers": { "a": { "url": "https://x" }, "z": { "command": "y", "env": { "K": "V" } } },
        "other": [1, null],
    });
    let (_dir, file) = file(Format::Json("mcpServers"), &before.to_string());
    let server = server("here");
    file.insert(&server).unwrap();
    assert_eq!(file.registration(&server).unwrap(), Registration::Current);
    let after: Value = serde_json::from_str(&text(&file)).unwrap();
    assert_eq!(after["mcpServers"]["z"], before["mcpServers"]["z"]);
    file.remove(SERVER_NAME).unwrap();
    let after: Value = serde_json::from_str(&text(&file)).unwrap();
    assert_eq!(after, before);
}

#[test]
fn a_file_with_comments_is_read_but_never_rewritten() {
    let commented = format!(
        r#"{{ // a "note"
            "servers": {{ /* }} , */
                "a": {{ "url": "https://x//y", "t": "\\\"// no", }},
                "MoonTerminal": {{ "command": {}, "args": ["mcp-stdio",], }}, // mine
            }},
        }}"#,
        json!(terminal("here"))
    );
    let (_dir, file) = file(Format::Jsonc("servers"), &commented);
    assert_eq!(
        file.registration(&server("here")).unwrap(),
        Registration::Current
    );
    assert!(file.remove(SERVER_NAME).is_err());
    assert_eq!(text(&file), commented);
}

#[test]
fn a_file_that_is_missing_or_empty_has_no_servers() {
    for format in [Format::Json("mcpServers"), Format::Toml] {
        let (dir, empty) = file(format, "");
        let missing = ConfigFile {
            path: dir.path().join("no").join("such"),
            format,
        };
        for file in [empty, missing] {
            let server = server("here");
            assert_eq!(file.registration(&server).unwrap(), Registration::Absent);
            file.insert(&server).unwrap();
            assert_eq!(file.registration(&server).unwrap(), Registration::Current);
        }
    }
}

#[test]
fn a_file_we_do_not_understand_is_refused_untouched_and_never_quoted() {
    for (format, text_before) in [
        (Format::Toml, "key = \"secret\" \"secret\"\n"),
        (Format::Toml, "mcp_servers = \"secret\"\n"),
        (
            Format::Json("mcpServers"),
            "{ \"k\": \"secret\", // secret\n }",
        ),
        (
            Format::Json("mcpServers"),
            "{ \"mcpServers\": [\"secret\"] }",
        ),
        (Format::Json("mcpServers"), "\"secret\""),
    ] {
        let (_dir, file) = file(format, text_before);
        let refusals = [
            file.registration(&server("here")).map(drop),
            file.insert(&server("here")),
            file.remove(SERVER_NAME),
        ];
        for refusal in refusals {
            let Err(Error::Local(why)) = refusal else {
                panic!("accepted: {text_before}");
            };
            assert!(!why.contains("secret"), "{why}");
        }
        assert_eq!(text(&file), text_before);
    }
}

#[test]
fn only_an_entry_that_starts_a_terminal_our_way_is_ours() {
    for entry in [
        json!({ "command": "npx", "args": ["mcp-stdio"] }),
        json!({ "command": terminal("here"), "args": ["mcp-stdio", "--verbose"] }),
        json!({ "command": terminal("here") }),
        json!({ "url": "https://x" }),
        json!("text"),
    ] {
        let config = json!({ "mcpServers": { SERVER_NAME: entry } });
        let (_dir, file) = file(Format::Json("mcpServers"), &config.to_string());
        assert_eq!(
            file.registration(&server("here")).unwrap(),
            Registration::Foreign,
            "{entry}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_private_file_behind_a_link_stays_private_and_linked() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (dir, real) = file(Format::Toml, "");
    std::fs::set_permissions(&real.path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("link");
    symlink(&real.path, &link).unwrap();
    let linked = ConfigFile {
        path: link.clone(),
        format: Format::Toml,
    };
    linked.insert(&server("here")).unwrap();
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert!(text(&real).contains(SERVER_NAME));
    let mode = real.path.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn classic_registers_beside_terminal_and_removes_only_itself() {
    let (_dir, file) = file(Format::Toml, "");
    let mt = server("terminal");
    let bot = ServerCommand::classic(&PathBuf::from(terminal("classic"))).unwrap();
    file.insert(&mt).unwrap();
    assert_eq!(file.registration(&bot).unwrap(), Registration::Absent);
    file.insert(&bot).unwrap();
    assert_eq!(file.registration(&bot).unwrap(), Registration::Current);
    assert_eq!(file.registration(&mt).unwrap(), Registration::Current);
    let other = ServerCommand::classic(&PathBuf::from(terminal("other"))).unwrap();
    assert_eq!(file.registration(&other).unwrap(), Registration::Foreign);
    file.remove(bot.name).unwrap();
    assert_eq!(file.registration(&mt).unwrap(), Registration::Current);
    assert_eq!(file.registration(&bot).unwrap(), Registration::Absent);
}
