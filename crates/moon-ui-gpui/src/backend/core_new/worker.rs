//! The threads of a new core's install: the host-key probe, and the install itself, which waits
//! for the user between its steps.

use std::net::Ipv4Addr;
use std::sync::mpsc;

use moon_core::diagnostics::CORE_MOVE_TARGET;
use moon_remote::core_cmds::{self, RunningCore};
use moon_remote::core_move::{self, CoreVersion};
use moon_remote::core_new::{self, ApiKeys, Channel, CoreState, CoreStatus, Mb};
use moon_remote::key_only::{self, Closed};
use moon_remote::script::Privilege;
use moon_remote::setup::{self, FirstAccess};
use moon_remote::ssh::{Conn, Target};
use moon_remote::vultr_ipv4::{self, Trial};
use rust_i18n::t;
use zeroize::Zeroizing;

use super::{Event, NewPhase};

#[cfg(test)]
mod tests;

/// What the user's form gives an install.
pub(crate) struct NewForm {
    pub(crate) version: CoreVersion,
    pub(crate) target: Target,
    /// The host key the user confirmed.
    pub(crate) pin: String,
    /// The provider's login: held in memory while the install lives — every step logs in
    /// again — and never stored.
    pub(crate) first: FirstAccess,
    /// The server's public address, the one the core is reached at.
    pub(crate) public_ip: Ipv4Addr,
    /// The instance folder on the server.
    pub(crate) dir: String,
    /// The core's MoonProto UDP port.
    pub(crate) proto_port: u16,
    /// Start the core on MoonBot's demo settings: it logs in to MoonBot's demo exchange account by
    /// itself, in the emulator, so the install goes on to the connection without asking for keys.
    pub(crate) demo: bool,
    /// A settings archive saved in MoonBot ("Get settings"), read from this file: the core starts
    /// on that configuration and logs in with the keys it carries, so — as on a demo install — the
    /// install goes on to the connection without asking for keys. It is how a core comes back on
    /// a server whose system was reinstalled, at its old address and port. Never together with
    /// `demo`.
    pub(crate) archive: Option<std::path::PathBuf>,
    /// Turn the server's password logins off once the core is installed. Behind a password login
    /// the terminal's own key is authorized and proven first ([`key_only::close_after_password`]).
    pub(crate) close_password: bool,
}

/// The progress line about the swap an install gave a small server, `None` when it needed none.
/// Shared by the new-core and the move runs: both install through the same script step, and
/// neither fails on swap — the line is how the user learns their server runs without it.
pub(crate) fn swap_line(swap: &core_move::Swap) -> Option<String> {
    let line = match swap {
        core_move::Swap::NotNeeded => return None,
        core_move::Swap::Made { mb } => t!("connect_wizard.line.swap_made", mb = mb),
        core_move::Swap::NoRoom { free_mb } => {
            t!("connect_wizard.line.swap_no_room", free = free_mb)
        }
        core_move::Swap::Failed(reason) => {
            t!("connect_wizard.line.swap_failed", reason = reason)
        }
    };
    Some(line.to_string())
}

/// The progress line about keeping the server's DHCP address, `None` when there was nothing to
/// do. Shared by the new-core and the move runs like [`swap_line`]: the install never fails on it,
/// so the line is how the user learns their server would lose its network in a DHCP outage.
pub(crate) fn keep_ip_line(keep_ip: &core_move::KeepIp) -> Option<String> {
    let line = match keep_ip {
        core_move::KeepIp::NotNeeded => return None,
        core_move::KeepIp::Made => t!("connect_wizard.line.keep_ip_made"),
        core_move::KeepIp::Unmanaged => t!("connect_wizard.line.keep_ip_unmanaged"),
        core_move::KeepIp::Failed(reason) => {
            t!("connect_wizard.line.keep_ip_failed", reason = reason)
        }
    };
    Some(line.to_string())
}

/// What closing the password logins left a wizard run with.
pub(crate) struct PasswordClose {
    /// The outcome, worded as a progress line.
    pub(crate) line: String,
    /// The login every later step of this run uses instead of the provider's password, which the
    /// close made useless; `None` keeps the current one (a key login, or a key that never got in).
    pub(crate) relogin: Option<FirstAccess>,
}

/// Turn the server's password logins off behind the provider login `first`, and word the outcome
/// as a progress line. It never fails its caller: a server left open is said so, and the core
/// stays.
///
/// A key login keeps its own key as the way in. A password login has none, so the terminal's
/// app key is authorized and proven first, and the caller switches to it through
/// [`PasswordClose::relogin`].
pub(crate) fn close_password(
    conn: &Conn,
    privilege: &Privilege,
    target: &Target,
    first: &FirstAccess,
    pin: &str,
) -> PasswordClose {
    let (closed, relogin) = match first {
        FirstAccess::Key { user, key, .. } => (
            key_only::close(conn, privilege, target, user, key, pin),
            None,
        ),
        FirstAccess::Password { user, .. } => {
            let done = key_only::close_after_password(conn, privilege, target, user, pin);
            (done.closed, done.relogin)
        }
    };
    let line = match closed {
        Ok(Closed::Now) => t!("connect_wizard.line.password_closed"),
        Ok(Closed::Already) => t!("connect_wizard.line.password_already_closed"),
        Err(e) => t!(
            "connect_wizard.line.password_not_closed",
            reason = format!("{e:#}")
        ),
    };
    PasswordClose {
        line: line.to_string(),
        relogin,
    }
}

/// The user's next step.
pub(crate) enum NewCommand {
    /// Resume the service on offer, or install the selected package on another port.
    #[cfg(windows)]
    LocalChoice { resume: bool },
    /// Install the core and turn on its MoonProto server; `egress` binds its outgoing
    /// connections to that server address before its first start (`None`: the primary one).
    /// `static_ipv4` pins a Vultr server's address statically first ([`vultr_ipv4`]).
    Install {
        egress: Option<std::net::Ipv4Addr>,
        static_ipv4: bool,
    },
    /// Select `exchange` and give it `keys`; the core logs in.
    SetKeys { exchange: String, keys: ApiKeys },
    /// Log in again with the stored keys.
    Retry,
    /// Take the install out of the server again.
    Remove,
}

/// Read the server's host key and report it; sends no credential.
pub(super) fn probe(target: Target, tx: &mpsc::Sender<Event>) {
    let event = match setup::probe_host_key(target) {
        Ok(key) => Event::Probed(key),
        Err(e) => Event::Failed(
            super::failure_kind(&e),
            t!("connect_wizard.probe_failed", reason = format!("{e:#}")).to_string(),
        ),
    };
    let _ = tx.send(event);
}

/// Check the server, then carry out the user's commands until the install is removed or the
/// backend drops it.
pub(super) fn run(
    mut form: NewForm,
    tx: &mpsc::Sender<Event>,
    commands: &mpsc::Receiver<NewCommand>,
) {
    let send = |event: Event| {
        let _ = tx.send(event);
    };
    match check(&form, &send) {
        Ok((found, running)) => send(Event::Checked(found, running)),
        Err(e) => {
            send(Event::Failed(
                super::failure_kind(&e),
                check_failure(&e, &form.first),
            ));
            return;
        }
    }
    let mut dir: Option<String> = None;
    // A dropped channel is the backend forgetting the install: the login goes with this thread.
    while let Ok(command) = commands.recv() {
        let result = match (&command, dir.as_deref()) {
            (
                NewCommand::Install {
                    egress,
                    static_ipv4,
                },
                None,
            ) => match install(&mut form, *egress, *static_ipv4, &send) {
                Ok(done) => {
                    // A core started on ready settings — the demo's or the user's archive — is
                    // on its way to its login already: nothing is asked of the user.
                    let connected = if form.demo || form.archive.is_some() {
                        connect_on_settings(&form, &done, &send)
                    } else {
                        Ok(())
                    };
                    dir = Some(done);
                    connected
                }
                Err(Installing::Nothing(e)) => {
                    send(Event::Failed(
                        super::failure_kind(&e),
                        t!("connect_wizard.install_failed", reason = format!("{e:#}")).to_string(),
                    ));
                    return;
                }
                Err(Installing::Left(left, e)) => {
                    dir = Some(left);
                    Err(e)
                }
            },
            (NewCommand::SetKeys { exchange, keys }, Some(at)) => {
                set_keys(&form, at, exchange, keys, &send)
            }
            (NewCommand::Retry, Some(at)) => retry(&form, at, &send),
            (NewCommand::Remove, Some(at)) => match remove(&form, at) {
                Ok(()) => {
                    send(Event::Removed);
                    return;
                }
                Err(e) => Err(e),
            },
            // A command for another stage: the backend never sends one.
            _ => Ok(()),
        };
        if let Err(e) = result {
            send(Event::StepFailed(super::failure_kind(&e), format!("{e:#}")));
        }
    }
    log::info!(target: CORE_MOVE_TARGET, "core install: the wizard let go of the login");
}

/// Explain a refused password with the attempted login, retaining the existing check error path.
fn check_failure(error: &anyhow::Error, first: &FirstAccess) -> String {
    let reason = super::login_failure_text(error, first);
    t!("connect_wizard.check_failed", reason = reason).to_string()
}

/// What an install failure leaves behind.
enum Installing {
    /// Nothing on the server.
    Nothing(anyhow::Error),
    /// The core runs in this folder without its MoonProto key.
    Left(String, anyhow::Error),
}

/// Log in with the provider's login against the confirmed host key.
fn login(form: &NewForm) -> anyhow::Result<(Conn, Privilege)> {
    setup::provider_login(&form.target, &form.first, &form.pin)
}

/// Pin the server's address statically, and return the login the install goes on with: a new one
/// once the trial is confirmed, since confirming it takes a login that the new settings let in.
/// A server the script declines keeps its network, and the install its login; the install
/// script's own keep-the-lease setting covers it then. An error stops the install: a trial that
/// went live and was not confirmed is undone by the server within [`vultr_ipv4::ROLLBACK`].
fn pin_address(
    form: &NewForm,
    conn: Conn,
    privilege: Privilege,
    send: &dyn Fn(Event),
) -> anyhow::Result<(Conn, Privilege)> {
    send(Event::Line(
        t!("connect_wizard.line.static_ipv4_trying").to_string(),
    ));
    let unconfirmed = |e: anyhow::Error| {
        send(Event::Line(
            t!(
                "connect_wizard.line.static_ipv4_unconfirmed",
                secs = vultr_ipv4::ROLLBACK.as_secs()
            )
            .to_string(),
        ));
        e
    };
    let attempt = vultr_ipv4::attempt_id()?;
    match vultr_ipv4::start(&conn, &privilege, form.public_ip, &attempt).map_err(unconfirmed)? {
        Trial::Skipped(reason) => {
            send(Event::Line(
                t!("connect_wizard.line.static_ipv4_skipped", reason = reason).to_string(),
            ));
            return Ok((conn, privilege));
        }
        Trial::Pending => {}
    }
    // The old session may outlive a network no new login gets through: it proves nothing.
    drop((conn, privilege));
    let (conn, privilege) = login(form).map_err(unconfirmed)?;
    vultr_ipv4::confirm(&conn, &privilege, form.public_ip, &attempt).map_err(unconfirmed)?;
    send(Event::Line(
        t!("connect_wizard.line.static_ipv4_made").to_string(),
    ));
    Ok((conn, privilege))
}

/// Log in, check that the server can run the core on its port and list the cores already running
/// there.
fn check(
    form: &NewForm,
    send: &dyn Fn(Event),
) -> anyhow::Result<(core_move::ServerCheck, Vec<RunningCore>)> {
    let (conn, privilege) = login(form)?;
    send(Event::Line(
        t!("connect_wizard.line.logged_in", user = conn.user()).to_string(),
    ));
    let found = core_move::check(&conn, &privilege, form.proto_port, &mut |_| {})?;
    Ok((found, core_cmds::running_cores(&conn, &privilege)?))
}

/// Pair the selected Linux build with its startup settings. An archive takes the place of demo data.
fn install_package(
    version: CoreVersion,
    demo: bool,
    archive: Option<&[u8]>,
) -> (&'static str, Option<&[u8]>) {
    (
        version.linux_package(),
        archive.or(demo.then_some(core_new::DEMO_SETTINGS)),
    )
}

/// Keep settings details on the download line, even when installing the latest test build.
pub(in crate::backend) fn download_line(version: CoreVersion, demo: bool, archive: bool) -> String {
    match (version, demo, archive) {
        (CoreVersion::Test, _, true) => t!("connect_wizard.line.downloading_test_archive"),
        (CoreVersion::Test, true, _) => t!("connect_wizard.line.downloading_test_demo"),
        (CoreVersion::Test, false, _) => t!("connect_wizard.line.downloading_test"),
        (CoreVersion::Stable, _, true) => t!("connect_wizard.line.downloading_archive"),
        (CoreVersion::Stable, true, _) => t!("connect_wizard.line.downloading_demo"),
        (CoreVersion::Stable, false, _) => t!("connect_wizard.line.downloading"),
    }
    .to_string()
}

/// Install the package and the service, start the core, wait out its initialization and read its
/// exchanges. MoonProto waits for the exchange: MoonBot keeps its settings per exchange, so the key
/// handed out now would belong to the default exchange rather than the user's. A demo core starts
/// on MoonBot's demo settings, so its initialization is its login to the demo account as well.
///
/// Closing the password logins may swap `form`'s provider login for the terminal's key: every
/// later step logs in again, and the password no longer would.
///
/// `static_ipv4` pins the address before anything else changes on the server, while no core of
/// this install runs that the brief network switch could cut off.
fn install(
    form: &mut NewForm,
    egress: Option<std::net::Ipv4Addr>,
    static_ipv4: bool,
    send: &dyn Fn(Event),
) -> Result<String, Installing> {
    // Read before the login: a file that cannot be read leaves the server untouched. It carries
    // the exchange API keys, so the buffer is wiped once the install has it.
    let archive = match &form.archive {
        Some(path) => Some(Zeroizing::new(std::fs::read(path).map_err(|e| {
            Installing::Nothing(anyhow::Error::new(e).context(format!("read {}", path.display())))
        })?)),
        None => None,
    };
    let (mut conn, mut privilege) = login(form).map_err(Installing::Nothing)?;
    if static_ipv4 {
        (conn, privilege) =
            pin_address(form, conn, privilege, send).map_err(Installing::Nothing)?;
    }
    send(Event::Line(download_line(
        form.version,
        form.demo,
        archive.is_some(),
    )));
    let (package_url, settings) = install_package(
        form.version,
        form.demo,
        archive.as_deref().map(Vec::as_slice),
    );
    let installed = core_new::install(
        &conn,
        &privilege,
        &form.dir,
        form.proto_port,
        package_url,
        settings,
        egress,
    )
    .map_err(Installing::Nothing)?;
    drop(archive);
    // Before the install line: the swap came first, before the core's first start.
    if let Some(line) = swap_line(&installed.swap) {
        send(Event::Line(line));
    }
    if let Some(line) = keep_ip_line(&installed.keep_ip) {
        send(Event::Line(line));
    }
    let dir = installed.dir;
    send(Event::Line(
        t!("connect_wizard.line.installed", dir = &dir).to_string(),
    ));
    // After the install, so a server the core never got onto is left exactly as it was found.
    if form.close_password {
        let done = close_password(&conn, &privilege, &form.target, &form.first, &form.pin);
        send(Event::Line(done.line));
        if let Some(relogin) = done.relogin {
            form.first = relogin;
        }
    }
    let after = || -> anyhow::Result<_> {
        core_new::wait_initialized(&conn, &privilege, &dir, None, core_new::SETTLE_TIMEOUT)?;
        core_new::exchanges(&conn, &privilege, &dir)
    };
    match after() {
        Ok(exchanges) => {
            send(Event::Installed {
                dir: dir.clone(),
                exchanges,
            });
            Ok(dir)
        }
        Err(e) => {
            // The core is on the server all the same: the backend learns its folder, so the
            // stuck screen can retry it and name its row; the list stays empty until a retry
            // reads it.
            send(Event::Installed {
                dir: dir.clone(),
                exchanges: Vec::new(),
            });
            Err(Installing::Left(dir, e))
        }
    }
}

/// Connect a core started on ready settings over SSH: [`connect_on_settings_on`] through `mb`.
fn connect_on_settings(form: &NewForm, dir: &str, send: &dyn Fn(Event)) -> anyhow::Result<()> {
    let (conn, privilege) = login(form)?;
    let mb = Mb {
        conn: &conn,
        privilege: &privilege,
        dir,
    };
    connect_on_settings_on(&mb, form.public_ip, form.proto_port, send)
}

/// Connect a core started on ready settings — the demo's or the user's archive: turn on MoonProto
/// for the exchange the settings selected at `host:port`, hand the key to the backend and wait for
/// the login those settings started to settle. The exchange is left as the settings have it — the
/// keys they carry belong to it. An exchange whose MoonProto the archive already had set up for
/// this address keeps its key (`--setup-moonproto` without `--rotate-key`), so a row that holds
/// that key finds its core again. Over any channel: a server's `mb`, or the pipe of a core on this
/// computer (`backend::local_core`).
pub(in crate::backend) fn connect_on_settings_on(
    ch: &dyn Channel,
    host: Ipv4Addr,
    port: u16,
    send: &dyn Fn(Event),
) -> anyhow::Result<()> {
    let key = core_new::setup_moonproto_on(ch, host, port)?;
    send(Event::Line(
        t!(
            "connect_wizard.line.key",
            address = format!("{host}:{port}")
        )
        .to_string(),
    ));
    send(Event::Key(key));
    settle(ch, send)
}

/// The keys step over SSH: [`set_keys_on`] through `mb`.
fn set_keys(
    form: &NewForm,
    dir: &str,
    exchange: &str,
    keys: &ApiKeys,
    send: &dyn Fn(Event),
) -> anyhow::Result<()> {
    let (conn, privilege) = login(form)?;
    let mb = Mb {
        conn: &conn,
        privilege: &privilege,
        dir,
    };
    set_keys_on(&mb, form.public_ip, form.proto_port, exchange, keys, send)
}

/// Switch to the exchange and take its connection key for `host:port`, give it the keys and wait
/// for the login to settle. Every pick of an exchange — the first, or another one after a failed
/// login — asks the core for that exchange's own key: the row follows it rather than keeping the
/// previous one.
pub(in crate::backend) fn set_keys_on(
    ch: &dyn Channel,
    host: Ipv4Addr,
    port: u16,
    exchange: &str,
    keys: &ApiKeys,
    send: &dyn Fn(Event),
) -> anyhow::Result<()> {
    let key = core_new::switch_exchange_on(ch, exchange, host, port)?;
    send(Event::Line(
        t!(
            "connect_wizard.line.key",
            address = format!("{host}:{port}")
        )
        .to_string(),
    ));
    send(Event::Key(key));
    core_new::set_api_keys_on(ch, keys)?;
    // Only now does a demo core hold keys of the user's own. Until then whatever it can log in
    // with — on the exchange it started on or the one just switched to — came with the demo
    // settings, so a step that failed above leaves the install a demo one.
    send(Event::OwnKeys);
    send(Event::Line(
        t!("connect_wizard.line.keys_sent", exchange = exchange).to_string(),
    ));
    settle(ch, send)
}

/// The retry over SSH: [`retry_on`] through `mb`.
fn retry(form: &NewForm, dir: &str, send: &dyn Fn(Event)) -> anyhow::Result<()> {
    let (conn, privilege) = login(form)?;
    let mb = Mb {
        conn: &conn,
        privilege: &privilege,
        dir,
    };
    retry_on(&mb, form.public_ip, form.proto_port, send)
}

/// Log in again with the stored keys and wait for it to settle.
///
/// Once the login has settled, the exchange list and the selected exchange's key are read again
/// before the result is reported: the step that failed may have switched the exchange without
/// handing out its key, or an install may have stopped before the list came, and a row left with
/// another exchange's key would never connect. Read after the login, not before it, so a core
/// stuck initializing is still sent its new login at once; it is left as it is while it still
/// initializes, since it would refuse the setup.
pub(in crate::backend) fn retry_on(
    ch: &dyn Channel,
    host: Ipv4Addr,
    port: u16,
    send: &dyn Fn(Event),
) -> anyhow::Result<()> {
    core_new::retry_login_on(ch)?;
    send(Event::Line(t!("connect_wizard.line.retry").to_string()));
    let end = wait_login(ch, send)?;
    if end.state != CoreState::Initializing {
        send(Event::Exchanges(core_new::exchanges_on(ch)?));
        let key = core_new::setup_moonproto_on(ch, host, port)?;
        send(Event::Key(key));
    }
    send(Event::Settled(end));
    Ok(())
}

/// Report every status while the login settles, then the one it settled on.
fn settle(ch: &dyn Channel, send: &dyn Fn(Event)) -> anyhow::Result<()> {
    let end = wait_login(ch, send)?;
    send(Event::Settled(end));
    Ok(())
}

/// Report every status while the login settles and return the one it settled on, unreported.
fn wait_login(ch: &dyn Channel, send: &dyn Fn(Event)) -> anyhow::Result<CoreStatus> {
    send(Event::Busy(NewPhase::LoggingIn));
    let mut last: Option<CoreStatus> = None;
    core_new::wait_settled_on(ch, core_new::SETTLE_TIMEOUT, &mut |status| {
        if last.as_ref() != Some(status) {
            send(Event::Status(status.clone()));
            last = Some(status.clone());
        }
    })
}

/// Take the instance out of the server, with the firewall rule its install opened.
fn remove(form: &NewForm, dir: &str) -> anyhow::Result<()> {
    let (conn, privilege) = login(form)?;
    core_move::remove(&conn, &privilege, dir, &mut |_| {})
}
