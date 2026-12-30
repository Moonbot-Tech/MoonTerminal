//! The connect wizard: one window for every way a core reaches this terminal — a core on this
//! computer (Windows and Linux), a new core on a Linux server, a core moved onto one, a core of the
//! user's Moonbot by its key, and (on Windows) Moonbot itself.
//!
//! It opens by itself while the terminal has no core, from the "Connect a core" button of
//! Settings → Cores, and on the move branch from a core card's "Move to VPS…". The window owns
//! only its forms. An install (`backend::core_new`) and a move (`backend::core_move`) belong to
//! the backend, so closing the window stops neither, and opening the wizard again shows where
//! they stand.

mod ai;
mod attach;
mod by_key;
mod done;
#[cfg(windows)]
mod download;
mod local;
mod login;
mod move_core;
mod new_core;
mod render;
mod server;
mod start;
#[cfg(test)]
mod tests;

use gpui::*;
use moon_core::applog::redact::file_failure;
use moon_core::config::eula::EulaAcceptance;
use moon_core::config::{Language, UiThemeMode};
use moon_remote::core_move::CoreVersion;
use moon_ui::{
    IndexPath, MoonBackgroundPolicy, MoonInputState, MoonSelectEvent, MoonSelectItem,
    MoonSelectState, MoonTextAreaState, Root,
};
use rust_i18n::t;

use crate::Backend;
use crate::backend::connect_ai::After;
use crate::backend::core_new::{NewCommand, NewForm, NewPhase};
use crate::controls::language_picker::{LanguageState, language_state};
use server::ServerFields;

/// Default and minimum window sizes in design pixels. The default height holds the start screen —
/// its cards, the demo tick with its description under the new-core card, and the note
/// shown while Settings is open — with room for a translation that wraps a line or two more.
/// Text scales with the window (the content zoom), so the fit is the same for every user.
const DEFAULT_SIZE: (f32, f32) = (900.0, 780.0);
const MIN_SIZE: (f32, f32) = (460.0, 420.0);
/// The instance folder offered for a new core.
const DEFAULT_DIR: &str = "mbcore";

/// The ways the wizard connects a core, picked on its start screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Branch {
    /// A new core on this computer.
    Local,
    /// A new core on a Linux server.
    NewCore,
    /// An already running Linux service, discovered through a confirmed SSH login.
    Attach,
    /// A core of the user's Moonbot, by the key it copies.
    ByKey,
    /// A connected core moved to a Linux server.
    Move,
    /// A provider login remembered for core server commands in this terminal session.
    Login,
}

/// Why the wizard window opened: what decides whether closing it starts the newcomer tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WizardOrigin {
    /// By itself at startup, for a profile that never had a core ([`Self::at_startup`]) — the
    /// newcomer's first look at the terminal.
    Startup,
    /// Any other opening: by the user from an established terminal (Settings' «Connect a core», a
    /// core card's move, a login for core server commands), or by itself at startup for a profile
    /// that had cores and removed them all.
    User,
}

impl WizardOrigin {
    /// The origin of the wizard that opens by itself at startup, because the core list is empty.
    ///
    /// Only a profile that never had a core is a newcomer: `AppConfig::newcomer_exit_pending`,
    /// set on a first-run profile and cleared by the first save that has a core. It is read when
    /// the wizard OPENS, not when it closes: a newcomer who adds a core in this very wizard clears
    /// it before the close (`AppConfig::persistence_snapshot`), and is the one the tour is for.
    ///
    /// Args:
    ///     newcomer_exit_pending: The live config's flag at the moment the wizard opens.
    pub(crate) fn at_startup(newcomer_exit_pending: bool) -> Self {
        if newcomer_exit_pending {
            WizardOrigin::Startup
        } else {
            WizardOrigin::User
        }
    }
}

/// The wizard's view.
pub(crate) struct ConnectWizardView {
    backend: Entity<Backend>,
    /// Why this window opened; read when it closes (`tour::auto_start`).
    origin: WizardOrigin,
    /// The branch the user went into; `None` on the start screen.
    branch: Option<Branch>,
    /// The branch picked on the start screen.
    choice: Branch,
    /// Only the current install or move owns this choice. It never enters the settings.
    version: CoreVersion,
    /// The new-core card's demo tick: the core starts on MoonBot's demo settings and account, so
    /// the wizard asks for no exchange keys. An install takes it with its first step; from then
    /// on the install's own flag speaks ([`Self::demo_install`]).
    demo: bool,
    /// The new-core card's settings archive, saved in Moonbot: the core starts on it instead of
    /// its defaults or the demo's ([`NewForm::archive`]). Picking one clears the demo tick, and
    /// ticking the demo drops it.
    archive: Option<std::path::PathBuf>,
    /// The same tick of the card for a core on this computer.
    local_demo: bool,
    /// "Connect AI", and what is left of it once the core is connected.
    ai: ai::AiPart,
    /// The start screen's language picker.
    language: Entity<LanguageState>,
    /// The start screen's theme picker; like the language it is applied and saved at once.
    theme: Entity<MoonSelectState<UiThemeMode>>,
    /// The language the theme picker's names were built in.
    look_language: Language,
    server: ServerFields,
    /// The stored acceptance of Moonbot's agreement, read when the window opened.
    eula: Option<EulaAcceptance>,
    /// The agreement's checkbox, under the start screen's cards.
    eula_ticked: bool,
    /// The exchange picked on the keys step, by its `mb --exchange` id.
    exchange: Entity<MoonSelectState<String>>,
    /// The new core's outgoing address, picked on the check step from the server's addresses;
    /// `None` is the primary one.
    egress: Entity<MoonSelectState<Option<std::net::Ipv4Addr>>>,
    /// The check step's choice to pin a Vultr server's address statically; ticked from the start,
    /// since without it a reboot during a Vultr DHCP outage leaves the server with no network.
    /// Offered, and sent, only where the check found Vultr.
    static_ipv4: bool,
    api_key: Entity<MoonInputState>,
    api_secret: Entity<MoonInputState>,
    rsa_bundle: Entity<MoonTextAreaState>,
    /// Binance's RSA keys instead of a key pair.
    rsa: bool,
    /// The cores whose API key the user agreed to give the new core as well, as the keys step
    /// names them: another key, of another core, is asked about again.
    same_key_ok: Option<String>,
    /// The keys form is open again over a core that refused its keys.
    fixing_keys: bool,
    /// "Real trading" was clicked once and waits for its confirmation.
    real_confirm: bool,
    /// Instructions, inputs and the owned connection attempt of the by-key branch.
    by_key: by_key::ByKeyState,
    /// The move branch: the core picked to move, and whether the user went on to its server.
    move_uid: Option<u64>,
    move_at_server: bool,
    /// Whether the move's technical log is unfolded.
    move_log_open: bool,
    /// The moved core's outgoing address, typed on the move's server step; empty is the primary.
    /// The move checks and installs in one run, so there is no check screen to pick it on.
    move_egress: Entity<MoonInputState>,
    /// The session-only provider login branch and its injectable network call.
    login: login::LoginState,
    /// Authenticated server and its running instances while the owner chooses one.
    attach: Option<attach::Instances>,
    /// A folder name for the server step, set where no window is at hand to set it.
    pending_dir: Option<String>,
    #[cfg(windows)]
    download: download::Download,
    /// What is wrong with a form, already in the user's language.
    error: Option<String>,
    log_scroll: ScrollHandle,
    _observe: Subscription,
}

impl ConnectWizardView {
    /// Open with stable selected unless this window resumes an existing install.
    fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&backend, |_, _, cx| cx.notify());
        let input = |masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| MoonInputState::new(window, cx).masked(masked))
        };
        let exchange = cx.new(|cx| MoonSelectState::new(Vec::new(), None, window, cx));
        let egress = cx.new(|cx| MoonSelectState::new(Vec::new(), None, window, cx));
        let theme = theme_picker(&backend, window, cx);
        let look_language = backend.read(cx).config.language;
        let picked = |this: &mut Self, language, cx: &mut Context<Self>| {
            this.set_look(Some(language), None, cx);
        };
        let language = language_state(look_language, picked, window, cx);
        // A running install continues where it stands.
        let (branch, choice) = match backend.read(cx).core_new.as_ref() {
            Some(job) if job.local => (Some(Branch::Local), Branch::Local),
            Some(_) => (Some(Branch::NewCore), Branch::NewCore),
            None if backend.read(cx).local_core_offered()
                && backend.read(cx).local_core_unfit().is_none() =>
            {
                (None, Branch::Local)
            }
            None => (None, Branch::NewCore),
        };
        let by_key = by_key::ByKeyState::new(window, cx);
        let ai = ai::AiPart::new(&backend, window, cx);
        by_key.observe_inputs(cx);
        Self {
            version: backend
                .read(cx)
                .core_new
                .as_ref()
                .map(|job| job.version)
                .unwrap_or_default(),
            server: ServerFields::new(DEFAULT_DIR, window, cx),
            eula: EulaAcceptance::load().filter(EulaAcceptance::covers_current),
            eula_ticked: false,
            exchange,
            egress,
            static_ipv4: true,
            api_key: input(false, window, cx),
            api_secret: input(true, window, cx),
            rsa_bundle: cx.new(|cx| MoonTextAreaState::new(window, cx).multi_line(true).rows(4)),
            rsa: false,
            same_key_ok: None,
            fixing_keys: false,
            real_confirm: false,
            by_key,
            move_uid: None,
            move_at_server: false,
            move_log_open: false,
            move_egress: input(false, window, cx),
            login: login::LoginState::default(),
            attach: None,
            pending_dir: None,
            #[cfg(windows)]
            download: download::Download::default(),
            error: None,
            log_scroll: ScrollHandle::new(),
            backend,
            origin: WizardOrigin::User,
            branch,
            choice,
            demo: false,
            archive: None,
            local_demo: true,
            ai,
            look_language,
            language,
            theme,
            _observe: observe,
        }
    }

    /// The new core's install, if one is running or over.
    fn job_phase(&self, cx: &App) -> Option<NewPhase> {
        self.backend
            .read(cx)
            .core_new
            .as_ref()
            .map(|job| job.phase.clone())
    }

    /// Whether the install the backend holds runs on MoonBot's demo settings — the install's own
    /// word, which outlives this window and ends when the user gives the core keys of their own.
    fn job_demo(&self, cx: &App) -> bool {
        self.backend
            .read(cx)
            .core_new
            .as_ref()
            .is_some_and(|job| job.demo)
    }

    /// Whether the new-core branch is, or is about to be, a demo install: the install's own word
    /// while the backend holds one — it took the tick with its first step and outlives this
    /// window — and the start screen's tick before that.
    fn demo_install(&self, cx: &App) -> bool {
        match self.backend.read(cx).core_new.as_ref() {
            Some(job) => job.demo,
            None => self.demo,
        }
    }

    /// A pending host-key review belongs to its original job, even after visiting a move.
    fn install_version(&self, cx: &App) -> CoreVersion {
        self.backend
            .read(cx)
            .core_new
            .as_ref()
            .map_or(self.version, |job| job.version)
    }

    /// Whether the new-core install starts on ready settings — the demo's or a settings archive's —
    /// so its login is part of the install and no keys step comes: the install's own word while
    /// the backend holds one, the start screen's choice before that.
    fn ready_settings_install(&self, cx: &App) -> bool {
        match self.backend.read(cx).core_new.as_ref() {
            Some(job) => job.demo || job.archive,
            None => self.demo || self.archive.is_some(),
        }
    }

    /// Show in the theme picker what the terminal runs with: a pick that was refused or not saved, or
    /// a Settings save made meanwhile, must not leave a value on screen that is not in effect.
    /// The theme names follow the language they are shown in.
    fn sync_look(&mut self, cx: &mut Context<Self>) {
        let (language, theme) = {
            let config = &self.backend.read(cx).config;
            (config.language, config.ui_theme_mode)
        };
        if self.look_language != language {
            self.look_language = language;
            self.theme
                .update(cx, |state, cx| state.set_items(theme_items(), cx));
        }
        if self.theme.read(cx).selected_value() != Some(&theme) {
            self.theme
                .update(cx, |state, _| state.set_selected_value(&theme));
        }
    }

    /// Apply and save the language or theme picked on the start screen.
    fn set_look(
        &mut self,
        language: Option<Language>,
        theme: Option<UiThemeMode>,
        cx: &mut Context<Self>,
    ) {
        if self.backend.read(cx).preview.is_some() {
            self.error = Some(t!("connect_wizard.start.look_in_settings").to_string());
            cx.notify();
            return;
        }
        match self
            .backend
            .update(cx, |b, bcx| b.wizard_set_look(language, theme, bcx))
        {
            Ok(()) => self.error = None,
            Err(e) => {
                log::warn!(
                    "connect wizard: language/theme not saved: {}",
                    moon_core::config::save_error_for_log(&e)
                );
                self.error = Some(
                    t!(
                        "connect_wizard.start.look_failed",
                        reason = format!("{e:#}")
                    )
                    .to_string(),
                );
            }
        }
        cx.notify();
    }

    /// Changing cards abandons the previous form. Clicking its own card keeps the current pick.
    fn choose(&mut self, branch: Branch) {
        if self.choice != branch {
            self.version = CoreVersion::default();
            self.move_uid = None;
            self.choice = branch;
        }
    }

    /// A Windows recovery prompt left behind by a detour belongs to the old card settings.
    /// Close its worker before another attempt, even if the new worker cannot start.
    fn begin_install(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.accept_eula(cx) {
            return false;
        }
        #[cfg(windows)]
        if matches!(self.job_phase(cx), Some(NewPhase::ExistingLocal { .. })) {
            self.backend.update(cx, |b, cx| b.core_new_forget(cx));
        }
        true
    }

    /// Go into the branch picked on the start screen.
    fn next_from_start(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if self.choice == Branch::Local {
            self.install_here(Backend::local_install, cx);
            return;
        }
        // The steps after this one ask for it no more.
        if self.choice == Branch::NewCore && !self.begin_install(cx) {
            return;
        }
        if self.choice == Branch::ByKey && self.by_key.uid.is_none() {
            self.by_key.step = by_key::logic::Step::Port;
            self.by_key.accepted_mismatch = None;
        }
        // A new core's install under way is shown as what it is, whichever of its two cards was picked.
        let local = self.backend.read(cx).core_new.as_ref();
        let local = local.is_some_and(|job| job.local && !job.phase.ended());
        self.branch = Some(match self.choice {
            Branch::NewCore if local => Branch::Local,
            choice => choice,
        });
        self.leave_login();
        cx.notify();
    }

    /// Take a card's "Move to VPS…" request: the move branch, on that core's server step — or on
    /// its move, when one runs.
    fn take_move_request(&mut self, cx: &mut Context<Self>) {
        let Some(uid) = self.backend.update(cx, |b, _| b.wizard_move_request.take()) else {
            return;
        };
        self.error = None;
        self.branch = Some(Branch::Move);
        self.choose(Branch::Move);
        self.leave_login();
        self.move_at_server = true;
        // A host key ticked for another flow is never this core's confirmation.
        self.server.fingerprint_ok = false;
        self.version = self.move_version(uid, cx);
        if self.move_uid != Some(uid) {
            self.move_uid = Some(uid);
            let name = self
                .backend
                .read(cx)
                .config
                .servers
                .iter()
                .find(|s| s.uid == uid)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            self.pending_dir = Some(move_core::default_dir(&name));
        }
        cx.notify();
    }

    /// Take a core command's login request and prefill its reduced server form.
    fn take_login_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ip) = self
            .backend
            .update(cx, |b, _| b.connect_login_request.take())
        else {
            return;
        };
        self.error = None;
        self.branch = Some(Branch::Login);
        self.version = CoreVersion::default();
        // A host key ticked for another flow is never this login's confirmation.
        self.server.fingerprint_ok = false;
        self.server.login_only = true;
        self.server.set_host(&ip, window, cx);
        self.login.restart_flow();
        cx.notify();
    }

    /// Back to the start screen, dropping an install that is over or not begun. From the move
    /// branch it is always the start screen: a running install is one choice away there.
    fn back_to_start(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.ai_forget(cx);
        self.move_at_server = false;
        if self.branch == Some(Branch::Attach) {
            self.by_key.forget_attempt();
            self.branch = None;
            self.leave_login();
            cx.notify();
            return;
        }
        if matches!(self.branch, Some(Branch::Move | Branch::Login)) {
            // Going back through the core picker is still the same draft until another card
            // or core is selected.
            self.branch = None;
            self.leave_login();
            cx.notify();
            return;
        }
        let ended = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            // A checked server has nothing on it yet: turning back there drops the job as well.
            .filter(|job| job.phase.ended() || matches!(job.phase, NewPhase::Checked { .. }))
            .map(|job| {
                let draft = !matches!(job.phase, NewPhase::Done | NewPhase::Removed);
                // A background job can finish its check after the user chose another card.
                // Back from failure or recovery edits that job. A pending server review
                // must still never transfer its version to the local card.
                let owner = if job.local {
                    Branch::Local
                } else {
                    Branch::NewCore
                };
                let restore = self.choice == owner
                    || job.local
                    || matches!(job.phase, NewPhase::Failed { .. });
                (
                    matches!(job.phase, NewPhase::Done) && !job.local,
                    job.demo,
                    (draft && restore).then_some((owner, job.version)),
                )
            });
        if let Some((done_on_server, demo, draft)) = ended {
            if let Some((owner, version)) = draft {
                self.choose(owner);
                self.version = version;
                if owner == Branch::Local {
                    self.local_demo = demo;
                }
            } else {
                self.version = CoreVersion::default();
            }
            // The tick follows what a finished install ended as: one that went on to the user's
            // own keys is no demo to offer again by default.
            if done_on_server {
                self.demo = demo;
                // A restored core is restored: the next install starts from no archive.
                self.archive = None;
            }
            self.backend.update(cx, |b, bcx| b.core_new_forget(bcx));
        }
        if self.backend.read(cx).core_new.is_none() {
            self.branch = None;
        }
        self.leave_login();
        cx.notify();
    }

    /// Attach the draft to the new probe before the review can outlive this window.
    fn probe(
        &mut self,
        start: impl FnOnce(&mut Backend, moon_remote::ssh::Target, bool, &mut Context<Backend>),
        cx: &mut Context<Self>,
    ) {
        match self.server.target(cx) {
            Ok(target) => {
                self.error = None;
                self.server.fingerprint_ok = false;
                self.same_key_ok = None;
                if matches!(self.branch, Some(Branch::Login | Branch::Attach)) {
                    self.probe_login(target, cx);
                    return;
                }
                let demo = self.demo && self.branch == Some(Branch::NewCore);
                // The job speaks for the install from here on, the rail included: it carries the
                // archive pick as it carries the demo tick.
                let archive =
                    !demo && self.archive.is_some() && self.branch == Some(Branch::NewCore);
                self.backend.update(cx, |b, bcx| {
                    start(b, target, demo, bcx);
                    // Only the probe just made: an install under way keeps its own word.
                    if let Some(job) = b
                        .core_new
                        .as_mut()
                        .filter(|job| matches!(job.phase, NewPhase::Probing))
                    {
                        job.archive = archive;
                        job.version = if self.branch == Some(Branch::NewCore) {
                            self.version
                        } else {
                            CoreVersion::default()
                        };
                    }
                });
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    /// Route login-only requests or return the install form for the confirmed host key.
    fn check_server(
        &mut self,
        target: moon_remote::ssh::Target,
        pin: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NewForm> {
        if matches!(self.branch, Some(Branch::Login | Branch::Attach)) {
            if self.login.task.is_some() {
                return None;
            }
            match self.server.login_credentials(target, cx) {
                Ok((target, first)) if self.branch == Some(Branch::Attach) => {
                    self.discover_instances(target, first, pin, cx);
                }
                Ok((target, first)) => self.login_server(target, first, pin, cx),
                Err(error) => {
                    self.error = Some(error);
                    cx.notify();
                }
            }
            return None;
        }
        let access = match self.server.access(target, cx) {
            Ok(access) => access,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return None;
            }
        };
        self.error = None;
        // The login is in the install's hands now; the fields forget it.
        self.server.forget_secrets(window, cx);
        let demo = self.demo_install(cx);
        Some(NewForm {
            version: self.install_version(cx),
            target: access.target,
            pin,
            first: access.first,
            public_ip: access.public_ip,
            dir: access.dir,
            proto_port: access.proto_port,
            demo,
            // The two never go together: the demo's settings would be replaced by the archive's.
            archive: self.archive.clone().filter(|_| !demo),
            close_password: access.close_password,
        })
    }

    /// Whether Moonbot's agreement is accepted, recording it first when it was ticked now. Says
    /// what is missing when it is not.
    fn accept_eula(&mut self, cx: &mut Context<Self>) -> bool {
        if self.eula.is_none() {
            if !self.eula_ticked {
                self.error = Some(t!("connect_wizard.eula.need").to_string());
                cx.notify();
                return false;
            }
            match EulaAcceptance::accept_current(moon_core::util::time::unix_ms_i64_of(
                std::time::SystemTime::now(),
            )) {
                Ok(accepted) => self.eula = Some(accepted),
                Err(e) => {
                    self.error = Some(
                        t!("connect_wizard.eula.save_failed", reason = format!("{e:#}"))
                            .to_string(),
                    );
                    cx.notify();
                    return false;
                }
            }
        }
        self.error = None;
        true
    }

    /// Install the core on the checked server.
    fn install(&mut self, cx: &mut Context<Self>) {
        if !self.accept_eula(cx) {
            return;
        }
        let egress = self.egress.read(cx).selected_value().copied().flatten();
        // Only where the check screen offered the tick: elsewhere the user never saw it.
        let vultr =
            self.backend.read(cx).core_new.as_ref().is_some_and(
                |job| matches!(&job.phase, NewPhase::Checked { check } if check.vultr),
            );
        let static_ipv4 = vultr && self.static_ipv4;
        self.command(
            NewCommand::Install {
                egress,
                static_ipv4,
            },
            cx,
        );
        self.ai_go(Some(After::Install), cx);
    }

    /// Pass a command to the install.
    fn command(&mut self, command: NewCommand, cx: &mut Context<Self>) {
        self.backend
            .update(cx, |b, bcx| b.core_new_command(command, bcx));
        cx.notify();
    }

    /// Pick a Moonbot settings archive through the system dialog for the new-core card; a cancel
    /// keeps what was picked before.
    fn browse_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("connect_wizard.start.archive").to_string().into()),
        });
        cx.spawn_in(window, async move |view, cx| match selection.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = view.update(cx, |this, cx| {
                        this.archive = Some(path);
                        this.demo = false;
                        this.choose(Branch::NewCore);
                        cx.notify();
                    });
                }
            }
            Ok(Err(error)) => log::warn!(
                "settings archive dialog failed: {}",
                file_failure(&error, "selection")
            ),
            _ => {}
        })
        .detach();
    }

    /// Pick the key file through the system dialog, keeping a typed path on cancel.
    fn browse_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("connect_wizard.server.key_path").to_string().into()),
        });
        cx.spawn_in(window, async move |view, cx| match selection.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.server
                            .set_key_path(path.to_string_lossy().into_owned(), window, cx);
                        cx.notify();
                    });
                }
            }
            Ok(Err(error)) => log::warn!(
                "key file dialog failed: {}",
                file_failure(&error, "selection")
            ),
            _ => {}
        })
        .detach();
    }

    /// Close the wizard; an install that is over is forgotten with it.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_forget(cx);
        if !matches!(self.branch, Some(Branch::Login | Branch::Attach))
            && self
                .backend
                .read(cx)
                .core_new
                .as_ref()
                .is_some_and(|job| job.phase.ended())
        {
            self.backend.update(cx, |b, bcx| b.core_new_forget(bcx));
        }
        window.remove_window();
    }
}

/// The theme picker, set to what the terminal shows now; a pick is applied to every window and saved
/// at once.
fn theme_picker(
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut Context<ConnectWizardView>,
) -> Entity<MoonSelectState<UiThemeMode>> {
    let theme_now = backend.read(cx).config.ui_theme_mode;
    let labels = crate::settings::THEME_MODE_LABELS;
    let theme = cx.new(|cx| {
        MoonSelectState::new(
            theme_items(),
            labels
                .iter()
                .position(|(_, mode)| *mode == theme_now)
                .map(IndexPath::new),
            window,
            cx,
        )
    });
    cx.subscribe(&theme, |this, _, ev: &MoonSelectEvent<UiThemeMode>, cx| {
        if let MoonSelectEvent::Confirm(Some(mode)) = ev {
            this.set_look(None, Some(*mode), cx);
        }
    })
    .detach();
    theme
}

/// The theme picker's items, named in the current language.
fn theme_items() -> Vec<MoonSelectItem<UiThemeMode>> {
    crate::settings::THEME_MODE_LABELS
        .iter()
        .map(|(key, mode)| MoonSelectItem::new(*mode, t!(*key).to_string()))
        .collect()
}

/// Open the wizard on the move of core `uid` — a core card's "Move to VPS…" — or bring up the
/// one that is open and switch it there.
pub(crate) fn open_move(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    uid: u64,
    cx: &mut App,
) {
    backend.update(cx, |b, bcx| {
        b.wizard_move_request = Some(uid);
        bcx.notify();
    });
    open(backend.clone(), owner, owner_display, cx);
    // No window took the request: it must not surface in a later, unrelated opening.
    if backend.read(cx).connect_wizard_window.is_none() {
        backend.update(cx, |b, _| b.wizard_move_request = None);
    }
}

/// Open the login-only wizard for core server commands with `ip` already filled in.
pub(crate) fn open_login(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    ip: String,
    cx: &mut App,
) {
    backend.update(cx, |b, bcx| {
        b.connect_login_request = Some(ip);
        bcx.notify();
    });
    open(backend.clone(), owner, owner_display, cx);
    // No window took the request: it must not surface in a later, unrelated opening.
    if backend.read(cx).connect_wizard_window.is_none() {
        backend.update(cx, |b, _| b.connect_login_request = None);
    }
}

/// Reserve enough space for the translated start screen on first open. The user can still
/// resize down to the smaller native minimum, and a smaller work area wins over both.
fn opening_bounds(work: Option<Bounds<Pixels>>, zoom: f32) -> Bounds<Pixels> {
    let start = size(px(DEFAULT_SIZE.0 * zoom), px(DEFAULT_SIZE.1 * zoom));
    let Some(work) = work else {
        return Bounds {
            origin: Point::default(),
            size: start,
        };
    };
    let wizard = crate::window::windowing::ToolWindow::ConnectWizard { zoom };
    wizard.bounds(None, Some(work), || None, start)
}

/// Open the wizard, or bring up the one that is open.
///
/// `owner_display` is the owner's display, read by the caller with `window.display(cx)`: called
/// from the owner's own click handler, the owner window cannot be reached from here to ask.
pub(crate) fn open(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) {
    open_from(backend, owner, owner_display, WizardOrigin::User, cx);
}

/// Open the wizard by itself at startup, for a profile with no core: for a profile that never had
/// one, the one opening whose close starts the newcomer tour ([`WizardOrigin::at_startup`]).
pub(crate) fn open_at_startup(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    cx: &mut App,
) {
    let origin = WizardOrigin::at_startup(backend.read(cx).config.newcomer_exit_pending);
    open_from(backend, owner, None, origin, cx);
}

/// [`open`] for an opening of the given origin. A wizard already open is brought up and keeps the
/// origin it opened with.
fn open_from(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    origin: WizardOrigin,
    cx: &mut App,
) {
    if let Some(handle) = backend.read(cx).connect_wizard_window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let zoom = crate::design::window_look::common_zoom(cx);
    // Centred on the display of the window it was opened from: a one-off dialog keeps no
    // position.
    let display_id =
        owner_display.or_else(|| crate::window::windowing::owner_display_id(owner, cx));
    let work = display_id
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display())
        .map(|display| display.visible_bounds());
    let bounds = opening_bounds(work, zoom);
    let title = |_: &App| t!("connect_wizard.window_title").to_string();
    let mut opts = crate::window::windowing::tool_window_options(
        title(cx),
        WindowBounds::Windowed(bounds),
        Some(size(px(MIN_SIZE.0 * zoom), px(MIN_SIZE.1 * zoom))),
        owner,
    );
    opts.display_id = display_id;
    let b = backend.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "connect-wizard");
    let created = cx.open_window(opts, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let view = cx.new(|cx| ConnectWizardView::new(b.clone(), window, cx));
        // The handle goes when the window does; an install it shows goes on in the backend. The
        // newcomer tour may start once the wizard is gone, whatever it ended with; its origin,
        // read here at the close, is what `tour::auto_start` decides on.
        let release = b.clone();
        view.update(cx, |view, cx| {
            view.origin = origin;
            cx.on_release(move |view: &mut ConnectWizardView, app| {
                release.update(app, |backend, _| backend.connect_wizard_window = None);
                let origin = view.origin;
                app.defer(move |cx| crate::tour::auto_start(release, owner, origin, cx));
            })
            .detach();
        });
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(open_span);
    match created {
        Ok(handle) => {
            backend.update(cx, |bk, _| bk.connect_wizard_window = Some(handle));
            crate::window::titles::track(handle.into(), owner.is_some(), title, cx);
            crate::window::windowing::activate_new_window(handle.into(), cx);
        }
        Err(error) => log::warn!("connect wizard could not be opened: {error:#}"),
    }
}
