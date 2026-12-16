use std::path::Path;

use serde_json::{Value, json};

use super::{AiApp, Next, Registration, ServerCommand, installed};

#[test]
fn another_application_is_always_there_and_is_connected_by_hand() {
    let program = std::env::temp_dir().join("Мой").join("MoonTerminal.exe");
    let server = ServerCommand::new(&program, &["mcp-stdio"]).unwrap();
    let other = installed().pop().unwrap();
    assert_eq!(other.app(), AiApp::Other);
    assert_eq!(other.registration(&server).unwrap(), Registration::Unknown);
    assert_eq!(other.connect(&server).unwrap(), Next::Paste);

    let text: Value = serde_json::from_str(&server.mcp_servers_json()).unwrap();
    assert_eq!(
        text,
        json!({ "mcpServers": { "MoonTerminal": { "command": program, "args": ["mcp-stdio"] } } })
    );
    assert_eq!(Path::new(server.program()), program);
    assert_eq!(server.args(), ["mcp-stdio"]);
}

#[test]
fn every_application_has_a_key_of_its_own() {
    let mut ids: Vec<_> = AiApp::ALL.iter().map(|app| app.id()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), AiApp::ALL.len());
}

/// Read-only: what is found on the machine it runs on, and what is registered there.
#[test]
#[ignore = "prints what is installed"]
fn live_list() {
    let server = ServerCommand::new(&std::env::current_exe().unwrap(), &["mcp-stdio"]).unwrap();
    for client in installed() {
        println!("{:?}: {:?}", client.app(), client.registration(&server));
    }
}
