//! The applications that keep their servers in a configuration file we can read: where each one is,
//! and how it takes a new server.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use base64::Engine;

use super::config_file::{ConfigFile, Format};
use super::{Error, Next, Registration, ServerCommand, process};

/// An application found, with its configuration.
#[derive(Clone, Debug)]
pub(super) struct Configured {
    /// The user's own configuration, where the registration ends up whichever way it is made.
    pub(super) file: ConfigFile,
    /// How a registration is made.
    pub(super) how: How,
    /// What the user does once the file has changed.
    pub(super) changed: Next,
}

/// How an application takes a new server.
#[derive(Clone, Debug)]
pub(super) enum How {
    /// By its own command.
    Command {
        program: PathBuf,
        /// Puts the arguments that add the server on the command.
        add: fn(&mut Command, &ServerCommand),
        /// `None` where it has no command for that and the entry is taken out of the file.
        remove: Option<&'static [&'static str]>,
    },
    /// By its own link, which it asks the user to confirm.
    Link {
        app: PathBuf,
        /// What goes before the link on the executable's command line.
        flags: &'static [&'static str],
        /// The link up to its parameters.
        base: &'static str,
    },
    /// By its documented file, edited here.
    File,
}

/// ChatGPT and Codex: <https://learn.chatgpt.com/docs/extend/mcp.md>. `codex mcp add` is there only
/// where the CLI is installed, and all three read this one file.
pub(super) fn chatgpt() -> Option<Configured> {
    let alias = dirs::data_local_dir()
        .map(|local| local.join(r"Microsoft\WindowsApps\chatgpt-desktop.exe"))
        .filter(|alias| cfg!(windows) && alias.exists());
    alias
        .or_else(|| installed_app(&[], &["ChatGPT.app", "Codex.app"]))
        .or_else(|| command("codex"))?;
    Some(Configured {
        file: ConfigFile {
            path: folder("CODEX_HOME", ".codex")?.join("config.toml"),
            format: Format::Toml,
        },
        how: How::File,
        changed: Next::Restart,
    })
}

/// Antigravity: <https://antigravity.google/docs/mcp>. `agy mcp add` is there only where the CLI is
/// installed, and the application, the IDE and the CLI read this one file.
pub(super) fn antigravity() -> Option<Configured> {
    installed_app(
        &[
            r"Antigravity\Antigravity.exe",
            r"Antigravity IDE\Antigravity IDE.exe",
        ],
        &["Antigravity.app", "Antigravity IDE.app"],
    )
    .or_else(|| command("agy"))
    .or_else(|| command("antigravity"))?;
    Some(Configured {
        file: ConfigFile {
            path: dirs::home_dir()?
                .join(".gemini")
                .join("config")
                .join("mcp_config.json"),
            format: Format::Json("mcpServers"),
        },
        how: How::File,
        changed: Next::Restart,
    })
}

/// Gemini CLI:
/// <https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md>.
pub(super) fn gemini_cli() -> Option<Configured> {
    Some(Configured {
        file: ConfigFile {
            path: folder("GEMINI_CLI_HOME", "")?
                .join(".gemini")
                .join("settings.json"),
            format: Format::Jsonc("mcpServers"),
        },
        how: How::Command {
            program: command("gemini")?,
            add: gemini_add,
            remove: Some(&["mcp", "remove", "--scope", "user"]),
        },
        changed: Next::Restart,
    })
}

/// Grok Build: <https://docs.grok.com/build/features/mcp-servers>.
pub(super) fn grok() -> Option<Configured> {
    let home = folder("GROK_HOME", ".grok")?;
    // Where its installer puts it; `PATH` has that folder only for programs started later.
    let own = home
        .join("bin")
        .join(if cfg!(windows) { "grok.exe" } else { "grok" });
    Some(Configured {
        file: ConfigFile {
            path: home.join("config.toml"),
            format: Format::Toml,
        },
        how: How::Command {
            program: command("grok").or_else(|| Some(own).filter(|file| file.is_file()))?,
            add: grok_add,
            remove: Some(&["mcp", "remove", "--scope", "user"]),
        },
        changed: Next::Restart,
    })
}

/// Cursor: <https://cursor.com/docs/context/mcp/install-links>. It watches its file.
pub(super) fn cursor() -> Option<Configured> {
    Some(Configured {
        file: ConfigFile {
            path: dirs::home_dir()?.join(".cursor").join("mcp.json"),
            format: Format::Json("mcpServers"),
        },
        how: How::Link {
            app: installed_app(&[r"cursor\Cursor.exe"], &["Cursor.app"])
                .or_else(|| linux_command("cursor"))?,
            // As its installer registers the scheme.
            flags: &["--open-url", "--"],
            base: "cursor://anysphere.cursor-deeplink/mcp/install",
        },
        changed: Next::Nothing,
    })
}

/// VS Code: `code --add-mcp`, which `code --help` describes as adding to the user profile. It starts
/// no window, replaces a server of the same name, and a window already open watches the file.
pub(super) fn vscode() -> Option<Configured> {
    Some(Configured {
        file: ConfigFile {
            path: dirs::config_dir()?
                .join("Code")
                .join("User")
                .join("mcp.json"),
            format: Format::Jsonc("servers"),
        },
        how: How::Command {
            // Where the place is known, not whatever `code` is in `PATH`: Cursor brings its own.
            program: installed_app(
                &[r"Microsoft VS Code\bin\code.cmd"],
                &["Visual Studio Code.app/Contents/Resources/app/bin/code"],
            )
            .or_else(|| linux_command("code"))?,
            add: vscode_add,
            remove: None,
        },
        changed: Next::Nothing,
    })
}

/// LM Studio: <https://lmstudio.ai/docs/app/mcp/deeplink>, and the place of its file in
/// <https://lmstudio.ai/blog/lmstudio-v0.3.17>. On Linux it is a single file kept anywhere, so it is
/// not found there.
pub(super) fn lm_studio() -> Option<Configured> {
    Some(Configured {
        file: ConfigFile {
            path: dirs::home_dir()?.join(".lmstudio").join("mcp.json"),
            format: Format::Json("mcpServers"),
        },
        how: How::Link {
            app: installed_app(&[r"LM Studio\LM Studio.exe"], &["LM Studio.app"])?,
            flags: &[],
            base: "lmstudio://add_mcp",
        },
        changed: Next::Restart,
    })
}

impl Configured {
    /// See [`super::Client::registration`].
    pub(super) fn registration(&self, server: &ServerCommand) -> Result<Registration, Error> {
        self.file.registration(server)
    }

    /// See [`super::Client::connect`].
    pub(super) fn connect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match self.registration(server)? {
            Registration::Current => return Ok(Next::Nothing),
            Registration::Foreign => return Err(Error::NameTaken),
            Registration::Absent | Registration::Elsewhere(_) | Registration::Unknown => {}
        }
        match &self.how {
            How::Command { program, add, .. } => {
                let mut command = Command::new(program);
                add(&mut command, server);
                process::run(command, process::TIMEOUT)?;
            }
            How::File => self.file.insert(server)?,
            How::Link { app, flags, base } => {
                process::open(app, flags, OsStr::new(&install_link(base, server)))?;
                return Ok(Next::Confirm);
            }
        }
        match self.registration(server)? {
            Registration::Current => Ok(self.changed),
            other => Err(Error::Local(format!(
                "the server was added, but {} then held: {other:?}",
                self.file.path.display()
            ))),
        }
    }

    /// See [`super::Client::disconnect`].
    pub(super) fn disconnect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match self.registration(server)? {
            Registration::Absent | Registration::Unknown => return Ok(Next::Nothing),
            Registration::Foreign => return Err(Error::NameTaken),
            Registration::Current | Registration::Elsewhere(_) => {}
        }
        match &self.how {
            How::Command {
                program,
                remove: Some(args),
                ..
            } => {
                let mut command = Command::new(program);
                command.args(*args).arg(server.name);
                process::run(command, process::TIMEOUT)?;
            }
            _ => self.file.remove(server.name)?,
        }
        Ok(self.changed)
    }
}

/// `gemini mcp add`, which takes every word after the program for the server's argument.
fn gemini_add(command: &mut Command, server: &ServerCommand) {
    command
        .args(["mcp", "add", "--scope", "user", server.name])
        .arg(&server.program)
        .args(&server.args);
}

/// `grok mcp add`.
fn grok_add(command: &mut Command, server: &ServerCommand) {
    command
        .args(["mcp", "add", "--scope", "user", server.name, "--"])
        .arg(&server.program)
        .args(&server.args);
}

/// `code --add-mcp`.
fn vscode_add(command: &mut Command, server: &ServerCommand) {
    let definition = format!(
        r#"{{"name":"{}","type":"stdio",{}}}"#,
        server.name,
        plain_fields(server)
    );
    command.arg("--add-mcp");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `code.cmd` hands its line on to a program that takes `\"` for a quote, and not the `""`
        // the standard library writes for a batch file. Nothing else here means anything to `cmd`.
        command.raw_arg(format!("\"{}\"", definition.replace('"', "\\\"")));
    }
    #[cfg(not(windows))]
    command.arg(definition);
}

/// The link that offers `server` for installation: the entry as Base64 of its JSON.
///
/// Cursor 3.2 decodes the parameter twice, so a `+` arrives as a space, and one of its two windows
/// reads the result byte by byte, so anything but ASCII arrives garbled. [`plain_fields`] give a
/// Base64 of letters and digits only: in ASCII text `+` and `/` come from nothing but `>`, `~`, `?`
/// and DEL. Spaces at the end leave nothing to pad.
fn install_link(base: &str, server: &ServerCommand) -> String {
    let mut json = format!("{{{}}}", plain_fields(server));
    while json.len() % 3 != 0 {
        json.push(' ');
    }
    let config = base64::engine::general_purpose::STANDARD.encode(json);
    format!("{base}?name={}&config={config}", server.name)
}

/// The two fields of [`ServerCommand::entry`] as JSON text in which every character that a shell, a
/// link or a decoder could read its own way is written as `\uXXXX`.
fn plain_fields(server: &ServerCommand) -> String {
    let quoted = |text: &str| {
        let mut out = String::from("\"");
        for c in text.chars() {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | ':' | '/') {
                out.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
        out.push('"');
        out
    };
    let args: Vec<String> = server.args.iter().map(|arg| quoted(arg)).collect();
    format!(
        r#""command":{},"args":[{}]"#,
        quoted(&server.program),
        args.join(",")
    )
}

/// The first of these applications that is installed, for this user or for everyone. Linux has no
/// such folder, and nothing is found there.
fn installed_app(windows: &[&str], macos: &[&str]) -> Option<PathBuf> {
    let (roots, names) = if cfg!(windows) {
        let own = dirs::data_local_dir().map(|local| local.join("Programs"));
        let shared = std::env::var_os("ProgramFiles").map(PathBuf::from);
        ([own, shared], windows)
    } else if cfg!(target_os = "macos") {
        let own = dirs::home_dir().map(|home| home.join("Applications"));
        ([Some(PathBuf::from("/Applications")), own], macos)
    } else {
        return None;
    };
    roots
        .iter()
        .flatten()
        .flat_map(|root| names.iter().map(move |name| root.join(name)))
        .find(|place| place.exists())
}

/// The command line tool `name`.
fn command(name: &str) -> Option<PathBuf> {
    let files = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_owned()]
    };
    super::command_dirs()
        .iter()
        .flat_map(|dir| files.iter().map(move |file| dir.join(file)))
        .find(|file| file.is_file())
}

/// The command that starts the application `name` on Linux.
fn linux_command(name: &str) -> Option<PathBuf> {
    cfg!(target_os = "linux").then(|| command(name)).flatten()
}

/// The folder `variable` names, or `usual` in the user's home.
fn folder(variable: &str, usual: &str) -> Option<PathBuf> {
    super::moved_by(variable).or_else(|| Some(dirs::home_dir()?.join(usual)))
}

#[cfg(test)]
mod tests;
