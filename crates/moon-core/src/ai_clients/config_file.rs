//! An application's own configuration file: what it has under the server name, and, where the
//! application offers no command for it, our entry put in or taken out with the rest left alone.

use std::io::Write;
use std::path::PathBuf;

use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike};

use super::{Error, Registration, ServerCommand, whose};

/// Where the servers are in a TOML file (Codex, Grok).
const TOML_SERVERS: &str = "mcp_servers";

/// A configuration file listing MCP servers by name. It need not exist yet.
#[derive(Clone, Debug)]
pub(super) struct ConfigFile {
    pub(super) path: PathBuf,
    pub(super) format: Format,
}

/// How the file lists them.
#[derive(Clone, Copy, Debug)]
pub(super) enum Format {
    /// JSON, with the servers in this object.
    Json(&'static str),
    /// The same where the application also takes comments and a comma after the last item. A file
    /// that has them is read here but not edited, which would lose them.
    Jsonc(&'static str),
    /// TOML, with the servers in [`TOML_SERVERS`].
    Toml,
}

impl ConfigFile {
    /// What is registered now, compared with `server`.
    pub(super) fn registration(&self, server: &ServerCommand) -> Result<Registration, Error> {
        let mut text = self.read()?;
        if let Format::Jsonc(_) = self.format {
            text = plain_json(&text);
        }
        let config = self.parse(&text)?;
        Ok(classify(&config[self.servers_key()][server.name], server))
    }

    /// Put `server` in under the server name. An entry that is there keeps whatever the application
    /// or the user has added to it.
    pub(super) fn insert(&self, server: &ServerCommand) -> Result<(), Error> {
        let text = self.read()?;
        self.write(&match self.format {
            Format::Json(_) | Format::Jsonc(_) => self.edit_json(&text, |servers| {
                let entry = &mut servers[server.name];
                if !entry.is_object() {
                    *entry = json!({});
                }
                entry["command"] = json!(server.program);
                entry["args"] = json!(server.args);
            })?,
            Format::Toml => self.edit_toml(&text, |servers| {
                if servers.get(server.name).is_none() {
                    servers.insert(server.name, Item::Table(Table::new()));
                }
                let entry = servers
                    .get_mut(server.name)
                    .and_then(Item::as_table_like_mut)?;
                entry.insert("command", toml_edit::value(server.program.as_str()));
                let args: Array = server.args.iter().map(String::as_str).collect();
                entry.insert("args", toml_edit::value(args));
                Some(())
            })?,
        })
    }

    /// Take out what is under [`server.name`].
    pub(super) fn remove(&self, name: &str) -> Result<(), Error> {
        let text = self.read()?;
        self.write(&match self.format {
            Format::Json(_) | Format::Jsonc(_) => self.edit_json(&text, |servers| {
                if let Some(servers) = servers.as_object_mut() {
                    // `remove` would move the last server into the gap.
                    servers.retain(|key, _| key != name);
                }
            })?,
            Format::Toml => self.edit_toml(&text, |servers| {
                servers.remove(name);
                Some(())
            })?,
        })
    }

    /// The name of the object or table that holds the servers.
    fn servers_key(&self) -> &'static str {
        match self.format {
            Format::Json(key) | Format::Jsonc(key) => key,
            Format::Toml => TOML_SERVERS,
        }
    }

    /// The file's text; one that does not exist is empty.
    fn read(&self) -> Result<String, Error> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(self.unusable(&e)),
        }
    }

    /// The whole configuration. One we do not understand is refused rather than taken for empty: it
    /// is the user's, and both we and the application (Cursor 3.2 does) would write over it.
    fn parse(&self, text: &str) -> Result<Value, Error> {
        let config: Value = match self.format {
            // Antigravity creates its file empty.
            Format::Json(_) | Format::Jsonc(_) if text.trim().is_empty() => json!({}),
            Format::Json(_) | Format::Jsonc(_) => {
                serde_json::from_str(text).map_err(|e| self.unusable(&e))?
            }
            Format::Toml => crate::config::parse_toml(text).map_err(|e| self.unusable(&e))?,
        };
        let key = self.servers_key();
        let servers = &config[key];
        if config.is_object() && (servers.is_null() || servers.is_object()) {
            Ok(config)
        } else {
            Err(self.unusable(&format_args!("`{key}` is not a list of servers by name")))
        }
    }

    /// `text` with `edit` applied to the object of servers.
    fn edit_json(&self, text: &str, edit: impl FnOnce(&mut Value)) -> Result<String, Error> {
        let mut config = self.parse(text)?;
        let servers = &mut config[self.servers_key()];
        if servers.is_null() {
            *servers = json!({});
        }
        edit(servers);
        Ok(format!("{config:#}\n"))
    }

    /// `text` with `edit` applied to the table of servers, comments and layout kept. `edit` gives
    /// `None` when our entry is not a table.
    fn edit_toml(
        &self,
        text: &str,
        edit: impl FnOnce(&mut dyn TableLike) -> Option<()>,
    ) -> Result<String, Error> {
        let mut config: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
            self.unusable(&crate::config::toml_io::diagnostic(
                e.message(),
                e.span(),
                text,
            ))
        })?;
        let servers = config.entry(TOML_SERVERS).or_insert_with(|| {
            let mut servers = Table::new();
            // No `[mcp_servers]` line of its own above ours.
            servers.set_implicit(true);
            Item::Table(servers)
        });
        servers
            .as_table_like_mut()
            .and_then(edit)
            .ok_or_else(|| self.unusable(&format_args!("`{TOML_SERVERS}` is not a table")))?;
        Ok(config.to_string())
    }

    /// Replace the file in one step.
    fn write(&self, text: &str) -> Result<(), Error> {
        // A user may keep the real file elsewhere and a link here.
        let path = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let mut name = path.file_name().unwrap_or_default().to_owned();
        // One of its own for every call under way: two sharing it could put half a file in place.
        let (process, thread) = (std::process::id(), std::thread::current().id());
        name.push(format!(".{process}.{thread:?}.tmp"));
        let new = path.with_file_name(name);
        let result = (|| {
            if path.exists() {
                // For its permissions: these files can hold keys and be readable by the owner only.
                std::fs::copy(&path, &new)?;
            } else if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut file = std::fs::File::create(&new)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&new, &path)
        })();
        result.map_err(|e| {
            let _ = std::fs::remove_file(&new);
            Error::Local(format!("write {}: {e}", path.display()))
        })
    }

    /// The file could not be read or understood. `why` must not quote its text, which can hold keys.
    fn unusable(&self, why: &dyn std::fmt::Display) -> Error {
        Error::Local(format!("read {}: {why}", self.path.display()))
    }
}

/// `text` without its comments and without a comma before a closing bracket.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let taken = if c == '"' {
            // To the closing quote, over the escaped ones.
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let closing = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                closing
            });
            end.map_or(rest.len(), |end| end + 2)
        } else if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        } else if rest.starts_with("/*") {
            rest = rest[2..].split_once("*/").map_or("", |(_, after)| after);
            continue;
        } else {
            if matches!(c, '}' | ']') && out.trim_end().ends_with(',') {
                out.truncate(out.trim_end().len() - 1);
            }
            c.len_utf8()
        };
        out.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    out
}

/// Whose `entry` is. Only what it starts is looked at: applications keep their own settings beside
/// it, such as which tools the user has allowed.
fn classify(entry: &Value, server: &ServerCommand) -> Registration {
    if entry.is_null() {
        return Registration::Absent;
    }
    let same_args = match entry["args"].as_array() {
        Some(args) => args.iter().eq(server.args.iter()),
        None => server.args.is_empty(),
    };
    match entry["command"].as_str().filter(|_| same_args) {
        Some(program) => whose(program, server),
        None => Registration::Foreign,
    }
}

#[cfg(test)]
mod tests;
