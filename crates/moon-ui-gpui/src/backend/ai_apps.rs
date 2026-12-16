//! The AI applications on this computer: which are installed, whether each is connected to this
//! terminal, connecting one, and what is then left for the user to do.
//!
//! [`AiApps`] is an entity any window can own: it knows nothing of the page that draws it. Every look
//! at an application reads files or starts a process, so all of it runs off the UI thread, one job
//! at a time, and only when asked: on [`AiApps::scan`], on an action, and on [`AiApps::recheck`].

use gpui::{Context, Task};
use moon_ai::mcp::local::ClientSeen;
use moon_core::ai_clients::{self, AiApp, Client, Error, Next, Registration, ServerCommand};
use moon_core::util::time::now_unix_ms_i64;

pub(crate) mod words;

/// What the user does to one application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Connect,
    Disconnect,
}

/// What the last action on an application left behind.
#[derive(Debug)]
enum Left {
    /// The user's own step, owed since the moment the action ended (Unix milliseconds).
    Todo { next: Next, since_ms: i64 },
    /// It did not work.
    Failed(Act, Error),
}

/// An application found here, as it was last read.
#[derive(Debug)]
struct Found {
    client: Client,
    registration: Result<Registration, Error>,
    left: Option<Left>,
}

/// How one application stands. It is called connected only on proof: its own configuration names
/// this terminal, or it has called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AppState {
    /// An action on it runs.
    Busy,
    Absent,
    /// It cannot tell what it has installed, and has not called yet.
    Unknown,
    /// The user still has to agree in the application's own window.
    Confirm,
    /// Registered, and what already runs does not see it until restarted.
    Restart,
    /// Removed, and what already runs keeps it until restarted.
    RestartToLeave,
    Connected,
    /// Connected, and last read the cores at this Unix second, whole minutes: what is shown.
    Read(i64),
    /// Connected to another copy of MoonTerminal, at this path.
    Elsewhere(String),
    /// Something the user made holds our name there, and it is left alone.
    Foreign,
    /// The last action or look failed: the reason, worded for the user.
    Failed(String),
}

impl AppState {
    /// Whether the application reaches this terminal, or will after its restart.
    pub(crate) fn is_connected(&self) -> bool {
        matches!(self, Self::Restart | Self::Connected | Self::Read(_))
    }
}

/// One application, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppRow {
    pub(crate) app: AiApp,
    pub(crate) state: AppState,
    /// Whether [`AiApps::act`] can connect it.
    pub(crate) connect: bool,
    /// Whether [`AiApps::act`] can disconnect it. Where the application cannot tell what it has
    /// installed, only its own settings can.
    pub(crate) disconnect: bool,
}

/// A client that has called past the applications found: set up by hand, also in a place this
/// terminal does not read, or calling itself by a name not known here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caller {
    /// As it calls itself.
    pub(crate) name: String,
    /// When it last read the cores, as in [`AppState::Read`].
    pub(crate) read: Option<i64>,
    /// `false` beside a row of the same application that says "not connected": what it read is known,
    /// whether it still can is not.
    pub(crate) connected: bool,
}

/// The applications found on this computer. See the module docs.
pub(crate) struct AiApps {
    server: Result<ServerCommand, Error>,
    /// `None` until the first look has ended.
    found: Option<Vec<Found>>,
    busy: Option<AiApp>,
    job: Option<Task<()>>,
}

impl AiApps {
    /// Nothing is read yet: call [`Self::scan`] when the list is first shown.
    ///
    /// Args:
    ///     server: What the applications start to reach this terminal (`ai_access::server_command`).
    pub(crate) fn new(server: Result<ServerCommand, Error>) -> Self {
        if let Err(error) = &server {
            log::warn!("AI applications have nothing to start: {error}");
        }
        Self {
            server,
            found: None,
            busy: None,
            job: None,
        }
    }

    /// What an application starts, for the one the user sets up by hand; the error says why this
    /// copy cannot be registered anywhere.
    pub(crate) fn server(&self) -> Result<&ServerCommand, &Error> {
        self.server.as_ref()
    }

    /// Look again at what is installed and registered, forgetting failures already shown.
    pub(crate) fn scan(&mut self, cx: &mut Context<Self>) {
        for found in self.found.iter_mut().flatten() {
            if matches!(found.left, Some(Left::Failed(..))) {
                found.left = None;
            }
        }
        self.run(None, cx);
    }

    /// Look again only when the user was sent to confirm somewhere that can tell whether he did:
    /// call it when the window is active again.
    pub(crate) fn recheck(&mut self, cx: &mut Context<Self>) {
        let owed = |found: &Found| {
            found.owes(Next::Confirm).is_some()
                && !matches!(found.registration, Ok(Registration::Unknown))
        };
        if self.found.iter().flatten().any(owed) {
            self.run(None, cx);
        }
    }

    /// Connect or disconnect `app`, then look at all of them again. Does nothing while
    /// [`Self::working`].
    pub(crate) fn act(&mut self, app: AiApp, act: Act, cx: &mut Context<Self>) {
        let client = self
            .found
            .iter()
            .flatten()
            .find(|found| found.client.app() == app)
            .map(|found| found.client.clone());
        if let Some(client) = client {
            self.run(Some((client, act)), cx);
        }
    }

    /// Whether an action runs, which every other one waits for.
    pub(crate) fn working(&self) -> bool {
        self.busy.is_some()
    }

    /// Whether the first look has ended.
    pub(crate) fn looked(&self) -> bool {
        self.found.is_some()
    }

    /// The applications found, in the order to show; `seen` is who has called
    /// (`Backend::ai_clients_seen`).
    pub(crate) fn rows(&self, seen: &[ClientSeen]) -> Vec<AppRow> {
        let found = self.found.iter().flatten();
        found.map(|found| found.row(self.busy, seen)).collect()
    }

    /// Who has called past the applications found.
    pub(crate) fn others(&self, seen: &[ClientSeen]) -> Vec<Caller> {
        let found = |app: AiApp| {
            let mut found = self.found.iter().flatten();
            found.find(|found| found.client.app() == app)
        };
        seen.iter()
            .filter_map(|client| {
                let row = named(&client.name).and_then(found);
                let caller = Caller {
                    name: client.name.clone(),
                    read: client.read_ms.map(whole_minute),
                    connected: row.is_none(),
                };
                let told = row.is_some_and(Found::speaks_for_callers);
                (!told && (caller.connected || caller.read.is_some())).then_some(caller)
            })
            .collect()
    }

    /// Run `act`, if any, and then read every application, off the UI thread. Every job ends with
    /// that reading, so a plain one is not started beside another, and gives way to an action.
    fn run(&mut self, act: Option<(Client, Act)>, cx: &mut Context<Self>) {
        let Ok(server) = &self.server else {
            return;
        };
        if self.busy.is_some() || (self.job.is_some() && act.is_none()) {
            return;
        }
        self.busy = act.as_ref().map(|(client, _)| client.app());
        let server = server.clone();
        let work = cx.background_executor().spawn(async move {
            let done = act.map(|(client, act)| {
                let end = match act {
                    Act::Connect => client.connect(&server),
                    Act::Disconnect => client.disconnect(&server),
                };
                (client.app(), act, end)
            });
            let read = ai_clients::installed()
                .into_iter()
                .filter(|client| client.app() != AiApp::Other)
                .map(|client| {
                    let registration = client.registration(&server);
                    (client, registration)
                })
                .collect();
            (done, read)
        });
        self.job = Some(cx.spawn(async move |this, cx| {
            let (done, read) = work.await;
            // The window that owned the list may be gone.
            let _ = this.update(cx, |this, cx| {
                this.take(done, read, now_unix_ms_i64());
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Take a finished job: the end of its action, if it had one, and the fresh reading.
    fn take(
        &mut self,
        done: Option<(AiApp, Act, Result<Next, Error>)>,
        read: Vec<(Client, Result<Registration, Error>)>,
        now_ms: i64,
    ) {
        let mut before = self.found.take().unwrap_or_default();
        let mut left_of = |app: AiApp| match &done {
            Some((acted, ..)) if *acted == app => None,
            _ => before
                .iter_mut()
                .find(|found| found.client.app() == app)
                .and_then(|found| found.left.take()),
        };
        let mut found: Vec<Found> = read
            .into_iter()
            .map(|(client, registration)| {
                let app = client.app();
                if let Err(error) = &registration {
                    let reason = for_log(error);
                    log::warn!("AI application {}: not read: {reason}", app.name());
                }
                Found {
                    left: left_of(app),
                    client,
                    registration,
                }
            })
            .collect();
        if let Some((app, act, end)) = done
            && let Some(found) = found.iter_mut().find(|found| found.client.app() == app)
        {
            found.left = match end {
                // Kept even with nothing to do: a call from before the action is explained by it.
                Ok(next) => Some(Left::Todo {
                    next,
                    since_ms: now_ms,
                }),
                // The registration just read says the same, and stays true.
                Err(Error::NameTaken) => None,
                Err(error) => {
                    let reason = for_log(&error);
                    log::warn!("AI application {}: {act:?} failed: {reason}", app.name());
                    Some(Left::Failed(act, error))
                }
            };
        }
        for found in &mut found {
            // The user agreed: nothing is owed any more.
            if found.owes(Next::Confirm).is_some()
                && matches!(found.registration, Ok(Registration::Current))
            {
                found.left = None;
            }
        }
        self.found = Some(found);
        self.busy = None;
        self.job = None;
    }
}

impl Found {
    /// Since when the user owes `step`, if he does.
    fn owes(&self, step: Next) -> Option<i64> {
        match &self.left {
            Some(Left::Todo { next, since_ms }) if *next == step => Some(*since_ms),
            _ => None,
        }
    }

    /// Whether its row accounts for a call under its name. One with nothing registered says "not
    /// connected", and a call then came by a registration this terminal does not read.
    fn speaks_for_callers(&self) -> bool {
        self.left.is_some() || !matches!(self.registration, Ok(Registration::Absent))
    }

    /// See [`AppRow`].
    ///
    /// Args:
    ///     busy: The application an action runs on.
    ///     seen: Who has called.
    fn row(&self, busy: Option<AiApp>, seen: &[ClientSeen]) -> AppRow {
        let app = self.client.app();
        let state = if busy == Some(app) {
            AppState::Busy
        } else {
            let own = |client: &&ClientSeen| named(&client.name) == Some(app);
            self.state(seen.iter().find(own))
        };
        let ours = matches!(
            self.registration,
            Ok(Registration::Current | Registration::Elsewhere(_))
        );
        let taken = matches!(
            self.registration,
            Ok(Registration::Current | Registration::Foreign)
        );
        AppRow {
            app,
            state,
            connect: !taken,
            disconnect: ours,
        }
    }

    /// How it stands, given its own last call.
    fn state(&self, caller: Option<&ClientSeen>) -> AppState {
        let app = self.client.app();
        if let Some(Left::Failed(act, error)) = &self.left {
            return AppState::Failed(words::error(app, Some(*act), error));
        }
        // A call made before the user's step proves nothing about it.
        let called_since = |since: i64| caller.is_some_and(|client| client.seen_ms > since);
        let confirm = self.owes(Next::Confirm);
        match &self.registration {
            Err(error) => AppState::Failed(words::error(app, None, error)),
            Ok(Registration::Current) => match self.owes(Next::Restart) {
                Some(since) if !called_since(since) => AppState::Restart,
                _ => caller.map_or(AppState::Connected, live),
            },
            Ok(Registration::Unknown) => match (confirm, caller) {
                (Some(since), _) if !called_since(since) => AppState::Confirm,
                (_, Some(client)) => live(client),
                (_, None) => AppState::Unknown,
            },
            Ok(_) if confirm.is_some() => AppState::Confirm,
            Ok(Registration::Elsewhere(path)) => AppState::Elsewhere(path.clone()),
            Ok(Registration::Foreign) => AppState::Foreign,
            Ok(Registration::Absent) if self.owes(Next::Restart).is_some() => {
                AppState::RestartToLeave
            }
            Ok(Registration::Absent) => AppState::Absent,
        }
    }
}

/// `error` as a line of the log. What an application's own command printed is left out: it may quote
/// the user's configuration, the keys in it included.
fn for_log(error: &Error) -> String {
    match error {
        Error::Refused(_) => "its command refused; what it printed is not logged".to_owned(),
        _ => error.to_string(),
    }
}

/// The state of a connected application that has called.
fn live(client: &ClientSeen) -> AppState {
    client
        .read_ms
        .map_or(AppState::Connected, |at| AppState::Read(whole_minute(at)))
}

/// Unix milliseconds as the Unix second of their minute.
fn whole_minute(ms: i64) -> i64 {
    ms.div_euclid(60_000) * 60
}

/// The application that calls itself `name` (`clientInfo.name`). No application documents its name,
/// and it may change with any release, so the product's word anywhere in it is enough; a name not
/// recognised here is shown as it came ([`AiApps::others`]).
///
/// Read in the programs themselves on 16.12.2026: `claude-code`, `codex-mcp-client`,
/// `cursor-vscode`, `Visual Studio Code`, `antigravity-client`.
fn named(name: &str) -> Option<AiApp> {
    let name = name.to_lowercase();
    // The narrower word first: `claude-code` holds `claude`, `cursor-vscode` holds `vscode`.
    [
        ("claude-code", AiApp::ClaudeCode),
        ("claude", AiApp::ClaudeDesktop),
        ("codex", AiApp::ChatGpt),
        ("chatgpt", AiApp::ChatGpt),
        ("antigravity", AiApp::Antigravity),
        ("gemini", AiApp::GeminiCli),
        ("grok", AiApp::Grok),
        ("cursor", AiApp::Cursor),
        ("visual studio code", AiApp::VsCode),
        ("vscode", AiApp::VsCode),
        ("lmstudio", AiApp::LmStudio),
        ("lm studio", AiApp::LmStudio),
        ("lm-studio", AiApp::LmStudio),
    ]
    .into_iter()
    .find(|(word, _)| name.contains(word))
    .map(|(_, app)| app)
}

#[cfg(test)]
mod tests;
