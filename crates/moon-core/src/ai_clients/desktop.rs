//! Claude Desktop: handed an `.mcpb` bundle it asks the user to install.
//!
//! The bundle is a ZIP with a single `manifest.json` (manifest version 0.3) that names this
//! terminal's executable where it is, so there is no folder to pick and nothing is copied. Desktop
//! has no interface to ask what it has installed, and removing the extension is done in its own
//! settings: only the server itself sees that the client came.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use serde_json::json;
use zip::write::SimpleFileOptions;

use super::{Error, Next, SERVER_NAME, ServerCommand, process};
use crate::config::{paths, toml_io};

/// Version of the manifest below, not of the terminal: the bundle carries no program to update.
const EXTENSION_VERSION: &str = "1.0.0";

/// An installed Claude Desktop.
#[derive(Clone, Debug)]
pub struct ClaudeDesktop {
    /// The executable on Windows, the application bundle on macOS.
    app: PathBuf,
}

impl ClaudeDesktop {
    /// The installed application; on Linux it is not looked for.
    ///
    /// On Windows that is the execution alias its package registers, since the package's own folder
    /// changes with every update, or the executable of the older installer.
    pub fn detect() -> Option<Self> {
        let places: Vec<PathBuf> = if cfg!(windows) {
            let local = dirs::data_local_dir()?;
            vec![
                local.join(r"Microsoft\WindowsApps\claude-desktop.exe"),
                local.join(r"AnthropicClaude\claude.exe"),
            ]
        } else if cfg!(target_os = "macos") {
            let mut places = vec![PathBuf::from("/Applications/Claude.app")];
            places.extend(dirs::home_dir().map(|home| home.join("Applications/Claude.app")));
            places
        } else {
            Vec::new()
        };
        let app = places.into_iter().find(|place| place.exists())?;
        Some(Self { app })
    }

    /// Write the bundle for `server` and start Claude Desktop with it, which shows its install
    /// dialog.
    ///
    /// Success means HANDED OVER and nothing more: whether the user confirmed is not knowable here.
    /// Windows has no file type for `.mcpb` to open by, so the application itself is given the path.
    pub fn connect(&self, server: &ServerCommand) -> Result<Next, Error> {
        let bundle = write_bundle(server)?;
        process::open(&self.app, &[], bundle.as_os_str())?;
        Ok(Next::Confirm)
    }
}

/// Write the bundle for `server` and return its path: the manual way, where the user picks this
/// file in Claude Desktop's extension settings.
pub fn write_bundle(server: &ServerCommand) -> Result<PathBuf, Error> {
    let mut path = paths::claude_desktop_bundle();
    if server.name != SERVER_NAME {
        path.set_file_name(format!("{}.mcpb", server.name));
    }
    bundle(server)
        .and_then(|bytes| toml_io::write_atomic(&path, &bytes, "Claude Desktop bundle"))
        .map_err(|e| Error::Local(format!("write {}: {e:#}", path.display())))?;
    Ok(path)
}

/// The bundle's bytes: the same for the same command, so an unchanged file is not rewritten.
fn bundle(server: &ServerCommand) -> anyhow::Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("manifest.json", options)?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest(server))?)?;
    Ok(zip.finish()?.into_inner())
}

/// The manifest, in the fields MCPB 0.3 defines.
///
/// `entry_point` is required by the schema and names a file the bundle does not carry: Claude
/// Desktop (19.28495) starts `mcp_config.command` and reads `entry_point` nowhere.
fn manifest(server: &ServerCommand) -> serde_json::Value {
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    json!({
        "manifest_version": "0.3",
        "name": server.name.to_ascii_lowercase(),
        "display_name": server.name,
        "version": EXTENSION_VERSION,
        "description": if server.name == SERVER_NAME { "Access to MoonBot cores through MoonTerminal on this computer. MoonTerminal must be open." } else { "Connect to the running MoonBot Classic on this computer." },
        "author": { "name": SERVER_NAME },
        "server": {
            "type": "binary",
            "entry_point": Path::new(&server.program).file_name().map(|name| name.to_string_lossy()),
            "mcp_config": { "command": server.program, "args": server.args },
        },
        "compatibility": { "platforms": [platform] },
    })
}

#[cfg(test)]
mod tests;
