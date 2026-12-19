//! Claude Code: registered through its own `claude mcp` command in the user's scope, so the server
//! is there in every folder.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use super::{Error, Next, Registration, ServerCommand, process, whose};

/// Moves Claude Code's whole profile, its user configuration included.
const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

/// An installed Claude Code.
#[derive(Clone, Debug)]
pub struct ClaudeCode {
    /// The program to run.
    program: PathBuf,
    /// The profile folder when the user moved it, else the default one is in use.
    config_dir: Option<PathBuf>,
}

impl ClaudeCode {
    /// The installed `claude` command.
    pub fn detect() -> Option<Self> {
        Some(Self {
            program: super::command_dirs()
                .iter()
                .find_map(|dir| program_in(dir))?,
            config_dir: super::moved_by(CONFIG_DIR_VAR),
        })
    }

    /// What is registered now, compared with `server`.
    ///
    /// Reads the user configuration Claude Code documents instead of asking `claude mcp get`, which
    /// STARTS the registered program to report its health.
    pub fn registration(&self, server: &ServerCommand) -> Result<Registration, Error> {
        let path = self.config_file()?;
        let local =
            |e: &dyn std::fmt::Display| Error::Local(format!("read {}: {e}", path.display()));
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Registration::Absent),
            Err(e) => return Err(local(&e)),
        };
        let config: Value = serde_json::from_slice(&bytes).map_err(|e| local(&e))?;
        Ok(classify(&config["mcpServers"][server.name], server))
    }

    /// Register `server`, moving a registration of ours that points at another copy. One that is
    /// not ours is left alone: [`Error::NameTaken`].
    pub fn connect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match self.registration(server)? {
            Registration::Current => return Ok(Next::Nothing),
            Registration::Foreign => return Err(Error::NameTaken),
            Registration::Elsewhere(_) => self.run(remove_args(server))?,
            Registration::Absent | Registration::Unknown => {}
        }
        self.run(add_args(server))?;
        match self.registration(server)? {
            Registration::Current => Ok(Next::Restart),
            other => Err(Error::Local(format!(
                "`claude mcp add` succeeded, but {} then held: {other:?}",
                self.config_file()?.display()
            ))),
        }
    }

    /// Remove the registration of this terminal or of another copy of it; nothing to remove is a
    /// success. One that is not ours is left alone: [`Error::NameTaken`].
    pub fn disconnect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match self.registration(server)? {
            Registration::Absent | Registration::Unknown => Ok(Next::Nothing),
            Registration::Foreign => Err(Error::NameTaken),
            Registration::Current | Registration::Elsewhere(_) => {
                self.run(remove_args(server))?;
                Ok(Next::Restart)
            }
        }
    }

    /// The user configuration Claude Code works with: a profile that still has the older
    /// `.config.json` keeps using that one, whatever is in the documented file.
    fn config_file(&self) -> Result<PathBuf, Error> {
        let (older, documented) = match &self.config_dir {
            Some(dir) => (dir.join(".config.json"), dir.join(".claude.json")),
            None => {
                let home = dirs::home_dir()
                    .ok_or_else(|| Error::Local("the home folder is unknown".to_owned()))?;
                let older = home.join(".claude").join(".config.json");
                (older, home.join(".claude.json"))
            }
        };
        let in_use = older
            .metadata()
            .is_ok_and(|file| file.is_file() && file.len() > 0);
        Ok(if in_use { older } else { documented })
    }

    /// Run `claude` with `args` against the profile this value was made for.
    fn run(&self, args: Vec<&str>) -> Result<(), Error> {
        let mut command = Command::new(&self.program);
        command.args(args);
        if let Some(dir) = &self.config_dir {
            command.env(CONFIG_DIR_VAR, dir);
        }
        process::run(command, process::TIMEOUT)
    }
}

/// The line a user pastes into a shell to register `server` by hand: PowerShell on Windows, `sh`
/// elsewhere.
pub fn manual_command(server: &ServerCommand) -> String {
    let quote = if cfg!(windows) {
        powershell_quote
    } else {
        sh_quote
    };
    command_line(server, quote)
}

/// `claude` and [`add_args`] with every word that needs it passed through `quote`.
fn command_line(server: &ServerCommand, quote: fn(&str) -> String) -> String {
    let words = add_args(server).into_iter().map(|word| {
        let plain = word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        // PowerShell takes a bare `--` for itself, and npm's `claude.ps1` never sees it.
        if plain && word != "--" {
            word.to_owned()
        } else {
            quote(word)
        }
    });
    std::iter::once("claude".to_owned())
        .chain(words)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A PowerShell literal. PowerShell ends one at a typographic single quote as well as at `'`;
/// either is written by doubling it.
fn powershell_quote(word: &str) -> String {
    let mut out = String::from("'");
    for c in word.chars() {
        out.push(c);
        if matches!(c, '\'' | '\u{2018}'..='\u{201B}') {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// A POSIX shell literal.
fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The arguments that register `server`, run here and printed for the manual way alike.
fn add_args(server: &ServerCommand) -> Vec<&str> {
    let mut args = vec!["mcp", "add", "--scope", "user", "--transport", "stdio"];
    args.extend([server.name, "--", &server.program]);
    args.extend(server.args.iter().map(String::as_str));
    args
}

/// The arguments that remove the registration.
fn remove_args(server: &ServerCommand) -> Vec<&'static str> {
    vec!["mcp", "remove", "--scope", "user", server.name]
}

/// Whose `entry` of the user configuration is. Ours holds nothing beyond what [`add_args`] makes
/// Claude Code write; the path alone may differ, as long as it still names the same program.
fn classify(entry: &Value, server: &ServerCommand) -> Registration {
    if entry.is_null() {
        return Registration::Absent;
    }
    let ours = entry.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "type" => value == "stdio",
            "args" => *value == json!(server.args),
            "env" => value.as_object().is_some_and(|env| env.is_empty()),
            "command" => value.is_string(),
            _ => false,
        }) && (fields.contains_key("args") || server.args.is_empty())
    });
    match entry["command"].as_str().filter(|_| ours) {
        Some(program) => whose(program, server),
        None => Registration::Foreign,
    }
}

/// The `claude` command in `dir`, if there is one.
fn program_in(dir: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return Some(dir.join("claude")).filter(|file| file.is_file());
    }
    // Claude DESKTOP has registered a `Claude.exe` alias here, ahead of the command line tool
    // (anthropics/claude-code#25075); Claude Code never installs into this folder.
    if dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new("WindowsApps")))
    {
        return None;
    }
    // npm's `claude.cmd` only starts this program; started directly, it is what a timeout stops.
    let npm = dir.join(r"node_modules\@anthropic-ai\claude-code\bin\claude.exe");
    [dir.join("claude.exe"), npm, dir.join("claude.cmd")]
        .into_iter()
        .find(|file| file.is_file())
}

#[cfg(test)]
mod tests;
