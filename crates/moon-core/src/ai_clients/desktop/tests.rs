use std::io::{Cursor, Read};

use super::bundle;
use crate::ai_clients::ServerCommand;

#[test]
fn the_bundle_is_a_manifest_alone_that_starts_this_executable() {
    let program = std::env::temp_dir()
        .join("Мой O'Neil & co")
        .join("Moon.exe");
    let server = ServerCommand::new(&program, &["mcp-stdio"]).unwrap();
    let bytes = bundle(&server).unwrap();
    assert_eq!(bytes, bundle(&server).unwrap(), "rewritten on every call");

    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 1);
    let mut text = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
    let start = &manifest["server"]["mcp_config"];
    assert_eq!(start["command"], program.to_str().unwrap());
    assert_eq!(start["args"], serde_json::json!(["mcp-stdio"]));
    // What Claude Desktop's schema for manifest 0.3 requires to be a string.
    for field in [
        "/manifest_version",
        "/name",
        "/version",
        "/description",
        "/author/name",
        "/server/type",
        "/server/entry_point",
    ] {
        assert!(
            manifest.pointer(field).is_some_and(|v| v.is_string()),
            "{field}"
        );
    }
}
