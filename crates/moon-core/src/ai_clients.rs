//! AI applications on this computer: find them, and connect this terminal's local MCP server to
//! them under the name [`SERVER_NAME`].
//!
//! Every application is a [`Client`] and answers the same questions: what it has registered, connect,
//! disconnect, and what is left for the user to do ([`Next`]). How that is done differs, in this
//! order of preference: the application's own command, its own install link with its own
//! confirmation, its documented configuration file edited in place. An application that offers none
//! of these is served by [`AiApp::Other`], never by a guess.
//!
//! Every call that detects, connects, checks or disconnects BLOCKS on files or on a child process
//! (up to half a minute for each one that hangs, and moving a registration can run two): call it off
//! the UI thread.

mod apps;
mod code;
mod config_file;
mod desktop;
mod process;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::paths::instance_identity_key;
use apps::Configured;
use code::ClaudeCode;
use desktop::ClaudeDesktop;

pub use code::manual_command;
pub use desktop::write_bundle;

/// The name the server is registered under in every client. The station's own is "MoonStation", so
/// a client connected to both shows which is which.
pub const SERVER_NAME: &str = "MoonTerminal";

/// An AI application the terminal knows how to connect, one for each thing a user recognises.
///
/// Claude Desktop and Claude Code are two: either is installed without the other, each keeps a
/// registration of its own, and the user finishes in different places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AiApp {
    ClaudeDesktop,
    ClaudeCode,
    /// The ChatGPT desktop application, Codex CLI and the Codex IDE extension: one registration
    /// serves all three.
    ChatGpt,
    /// The Antigravity application, IDE and CLI, where Google moved Gemini's personal plans: one
    /// registration serves all three.
    Antigravity,
    GeminiCli,
    Grok,
    Cursor,
    VsCode,
    LmStudio,
    /// Any other application that speaks MCP: the user hands it the [`ServerCommand`] himself.
    Other,
}

impl AiApp {
    /// All of them, in the order to show.
    pub const ALL: [Self; 10] = [
        Self::ClaudeDesktop,
        Self::ClaudeCode,
        Self::ChatGpt,
        Self::Antigravity,
        Self::GeminiCli,
        Self::Grok,
        Self::Cursor,
        Self::VsCode,
        Self::LmStudio,
        Self::Other,
    ];

    /// A stable key, for a locale entry or a logo.
    pub fn id(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "claude_desktop",
            Self::ClaudeCode => "claude_code",
            Self::ChatGpt => "chatgpt",
            Self::Antigravity => "antigravity",
            Self::GeminiCli => "gemini_cli",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::LmStudio => "lm_studio",
            Self::Other => "other",
        }
    }

    /// The product's own name, the same in every language. [`Self::Other`] is not a product: the UI
    /// words that one itself, and the name here is for the log.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::ChatGpt => "ChatGPT / Codex",
            Self::Antigravity => "Gemini (Antigravity)",
            Self::GeminiCli => "Gemini CLI",
            Self::Grok => "Grok Build",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::LmStudio => "LM Studio",
            Self::Other => "another application",
        }
    }

    /// What the user should know about the application even when it is connected.
    pub fn caveat(self) -> Option<Caveat> {
        (self == Self::ChatGpt).then_some(Caveat::MissingInOrdinaryChats)
    }

    /// The application on this computer. [`Self::Other`] is always there.
    pub fn find(self) -> Option<Client> {
        let link = match self {
            Self::ClaudeDesktop => Link::ClaudeDesktop(ClaudeDesktop::detect()?),
            Self::ClaudeCode => Link::ClaudeCode(ClaudeCode::detect()?),
            Self::ChatGpt => Link::Configured(apps::chatgpt()?),
            Self::Antigravity => Link::Configured(apps::antigravity()?),
            Self::GeminiCli => Link::Configured(apps::gemini_cli()?),
            Self::Grok => Link::Configured(apps::grok()?),
            Self::Cursor => Link::Configured(apps::cursor()?),
            Self::VsCode => Link::Configured(apps::vscode()?),
            Self::LmStudio => Link::Configured(apps::lm_studio()?),
            Self::Other => Link::ByHand,
        };
        Some(Client { app: self, link })
    }
}

/// A shortcoming of an application itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caveat {
    /// Once connected, the tools may still be missing in ordinary chats of the ChatGPT desktop
    /// application; Codex and Work have them (openai/codex#38162).
    MissingInOrdinaryChats,
}

/// Everything found on this computer, in the order to show; [`AiApp::Other`] is always the last.
pub fn installed() -> Vec<Client> {
    AiApp::ALL.into_iter().filter_map(AiApp::find).collect()
}

/// What an application has registered under [`SERVER_NAME`] for this user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registration {
    /// Nothing.
    Absent,
    /// This very command. The application may still have it switched off in its own settings.
    Current,
    /// A registration of ours for a terminal in another place: the folder was moved, or a second
    /// copy made it. Holds that copy's path.
    Elsewhere(String),
    /// Something this terminal did not register, or the user has edited since.
    Foreign,
    /// The application has no way to tell, and nothing can be disconnected from here either.
    Unknown,
}

/// What is left for the user after a [`Client::connect`] or [`Client::disconnect`] that succeeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing.
    Nothing,
    /// Confirm in the application's window, which is opening. Nothing is registered until then;
    /// whether the user agreed shows in [`Client::registration`] where that can tell.
    Confirm,
    /// Restart the application, or open a new session of a command line one: what is already running
    /// does not see the change.
    Restart,
    /// Give the application the [`ServerCommand`], as fields, as JSON or as a text for the AI.
    Paste,
}

/// An application found on this computer.
#[derive(Clone, Debug)]
pub struct Client {
    /// Which one it is.
    app: AiApp,
    /// How it is reached.
    link: Link,
}

/// How an application is reached.
#[derive(Clone, Debug)]
enum Link {
    ClaudeDesktop(ClaudeDesktop),
    ClaudeCode(ClaudeCode),
    Configured(Configured),
    ByHand,
}

impl Client {
    /// Which application this is.
    pub fn app(&self) -> AiApp {
        self.app
    }

    /// What is registered now, compared with `server`.
    pub fn registration(&self, server: &ServerCommand) -> Result<Registration, Error> {
        match &self.link {
            Link::ClaudeCode(code) => code.registration(server),
            Link::Configured(app) => app.registration(server),
            Link::ClaudeDesktop(_) | Link::ByHand => Ok(Registration::Unknown),
        }
    }

    /// Register `server`, moving a registration of ours that points at another copy. One that is
    /// not ours is left alone: [`Error::NameTaken`].
    pub fn connect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match &self.link {
            Link::ClaudeDesktop(desktop) => desktop.connect(server),
            Link::ClaudeCode(code) => code.connect(server),
            Link::Configured(app) => app.connect(server),
            Link::ByHand => Ok(Next::Paste),
        }
    }

    /// Remove the registration of this terminal or of another copy of it; nothing to remove is a
    /// success. One that is not ours is left alone: [`Error::NameTaken`]. Where the registration is
    /// [`Registration::Unknown`] this always fails: only the application's own settings remove it.
    pub fn disconnect(&self, server: &ServerCommand) -> Result<Next, Error> {
        match &self.link {
            Link::ClaudeCode(code) => code.disconnect(server),
            Link::Configured(app) => app.disconnect(server),
            Link::ClaudeDesktop(_) | Link::ByHand => Err(Error::Local(format!(
                "{} is removed in the settings of {}",
                server.name,
                self.app.name()
            ))),
        }
    }
}

/// The program a client starts to reach the MCP server over stdio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommand {
    /// Each host owns its own client registration, even if both are installed.
    name: &'static str,
    /// Absolute path of the executable.
    program: String,
    /// Its arguments.
    args: Vec<String>,
}

impl ServerCommand {
    /// A command for `program` started with `args`.
    ///
    /// Fails for a relative path, which each client would resolve against a folder of its own, and
    /// for one that is not valid Unicode, which no client's configuration can hold.
    pub fn new(program: &Path, args: &[&str]) -> Result<Self, Error> {
        let text = program
            .to_str()
            .filter(|_| program.is_absolute())
            .ok_or_else(|| Error::UnusablePath(program.to_path_buf()))?;
        Ok(Self {
            name: SERVER_NAME,
            program: text.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        })
    }

    /// Register Classic alongside MoonTerminal without taking over the terminal's entry.
    pub fn classic(program: &Path) -> Result<Self, Error> {
        let mut server = Self::new(program, &["classic-stdio"])?;
        server.name = "MoonBotClassic";
        Ok(server)
    }

    /// The executable, for an application that asks for it in a field of its own.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The arguments, for the same.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// The `mcpServers` text most applications take in their settings or configuration file.
    pub fn mcp_servers_json(&self) -> String {
        format!(
            "{:#}",
            json!({ "mcpServers": { (self.name): self.entry() } })
        )
    }

    /// What an application keeps under the server's name.
    fn entry(&self) -> Value {
        json!({ "command": self.program, "args": self.args })
    }
}

/// Whose server it is that an application starts as `program` with our arguments.
fn whose(program: &str, server: &ServerCommand) -> Registration {
    let (theirs, own) = (Path::new(program), Path::new(&server.program));
    if instance_identity_key(theirs) == instance_identity_key(own) {
        return Registration::Current;
    }
    let same_name = match (theirs.file_name(), own.file_name()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    // A second Classic folder cannot redirect an existing client's trading access.
    if same_name && server.name == SERVER_NAME {
        Registration::Elsewhere(program.to_owned())
    } else {
        Registration::Foreign
    }
}

/// The folders a command line tool is looked for in: `PATH`, then those the installers use, for a
/// terminal started before the install or, on macOS, without the shell's `PATH`.
fn command_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    dirs.extend(dirs::home_dir().map(|home| home.join(".local").join("bin")));
    if cfg!(windows) {
        dirs.extend(dirs::config_dir().map(|roaming| roaming.join("npm")));
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs
}

/// The folder `variable` moves a configuration to, when the user has set it.
fn moved_by(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// Why a client could not be connected, checked or disconnected. The variant is what a caller
/// words for the user; the text inside is detail in the language of whoever produced it.
#[derive(Debug)]
pub enum Error {
    /// The server's executable path is relative or not valid Unicode.
    UnusablePath(PathBuf),
    /// The client already has a server named [`SERVER_NAME`] that this terminal did not register,
    /// or one the user has edited since. It is left alone.
    NameTaken,
    /// The client's command did not finish in time and was stopped.
    TimedOut,
    /// The client refused, in its own words.
    Refused(String),
    /// A file could not be read or written, or the client could not be started.
    Local(String),
}

impl std::fmt::Display for Error {
    /// One English line for the log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnusablePath(path) => {
                write!(
                    f,
                    "the server path cannot be registered: {}",
                    path.display()
                )
            }
            Self::NameTaken => write!(f, "another server is already registered under this name"),
            Self::TimedOut => f.write_str("the client did not answer in time"),
            Self::Refused(text) => write!(f, "the client refused: {text}"),
            Self::Local(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests;
