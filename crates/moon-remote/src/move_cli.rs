//! The `core-move*` commands: move a MoonBot core onto a Linux server from the command line, the
//! same steps the terminal's window runs.
//!
//! ```text
//! moon-remote --data <dir> core-move --host <h> [--port 22] --login <user> --login-key <file>
//!             [--host-key <SHA256:...>] [--zip <settings snapshot>] [--exchange <name>]
//!             (--core <name|uid> [--no-report-db] [--no-strategy-sync | --strategies-off]
//!              [--from <host:port>]
//!              | --key-file <packet> | --new-key)
//!             --dir <instance dir> --proto-port <udp> [--public-ip <ipv4>]
//!             [--package <url>] [--key-out <file>] [--old-stopped] [--egress <ipv4>]
//! moon-remote --data <dir> core-move-start  --host <h> ... --dir <instance dir> --old-stopped
//! moon-remote --data <dir> core-move-finish --host <h> ... --dir <instance dir>
//! moon-remote --data <dir> core-move-remove --host <h> ... --dir <instance dir>
//! moon-remote --data <dir> core-close-password --host <h> [--port 22] --login <user>
//!             --login-key <file> [--host-key <SHA256:...>]
//! ```
//!
//! `core-close-password` turns password logins off on a core's server: the key given keeps
//! working, root's login is left as it is, and a check that fails puts sshd back.
//!
//! `--core` keeps that core's MoonProto key, rebuilds its report database from this terminal's
//! replica, takes the settings snapshot straight from the running core unless `--zip` is given
//! (at the key's address, or `--from`), and carries its strategy set over MoonProto. The settings
//! carry the bot's exchange API keys, so they leave this machine only on a typed "yes".
//!
//! The new core is installed, then the old one is asked to stop, and only once it is seen to be
//! down does the new one start — two cores on one account trade against each other. A core with
//! unfinished deals refuses to stop; the command then asks again every minute until its user
//! stops it. Ctrl+C leaves the new core installed. Check both services, latest trades and
//! strategy files before using `core-move-start --old-stopped`. It does not fetch a report or
//! strategies from the source. When the old core's address is not known (`--new-key`, a packet without one),
//! `--old-stopped` says it is down.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use moon_core::core_move::old_core::StopAnswer;
use moon_core::core_move::{archive, snapshot};
use moon_remote::core_move::plan::{KeySource, Plan, Request};
use moon_remote::core_move::{self, MoveStep};
use moon_remote::hosts;
use moon_remote::key_only::{self, Closed};
use moon_remote::script::Privilege;
use moon_remote::ssh::{Auth, Conn, Target};

use super::{Args, read_key};

/// How long the command waits between two stop requests to an old core that refuses.
const STOP_RETRY: Duration = Duration::from_secs(60);
/// What a failed snapshot transfer can fall back on: the snapshot MoonBot saves by hand works on
/// any build. Said here, not by the transfer, because only this command takes a ZIP.
const ZIP_HINT: &str = "save the snapshot in Moonbot Classic (VPS setup -> Get settings) and pass it with \
                        --zip";

/// What an exchange the snapshot cannot settle falls back on: the name given by hand. Said here,
/// not by `archive`, because only this command takes `--exchange` — the move window has no field
/// for it.
const EXCHANGE_HINT: &str = "pass the core's exchange with --exchange <name>";

/// `error` with [`ZIP_HINT`] after it when it is a failed snapshot transfer; any other error as is.
fn with_zip_hint(error: anyhow::Error) -> anyhow::Error {
    if snapshot::is_transfer_failure(&error) {
        anyhow::anyhow!("{error:#}; or {ZIP_HINT}")
    } else {
        error
    }
}

/// `error` with [`EXCHANGE_HINT`] after it when it is an exchange the move could not settle; any
/// other error as is.
fn with_exchange_hint(error: anyhow::Error) -> anyhow::Error {
    if archive::is_exchange_unsettled(&error) {
        anyhow::anyhow!("{error:#}: {EXCHANGE_HINT}")
    } else {
        error
    }
}

/// Whether `step` is worth a line of its own. The snapshot's count arrives once a second, which
/// over a slow link is hundreds of lines; one per whole MiB crossed still shows it moving.
/// `shown` is the MiB last printed.
fn worth_a_line(step: &MoveStep, shown: &mut u64) -> bool {
    let MoveStep::SnapshotReceiving { bytes } = step else {
        return true;
    };
    let mib = bytes / 1_048_576;
    if mib <= *shown {
        return false;
    }
    *shown = mib;
    true
}

/// Run one `core-move*` command.
pub fn run(command: &str, target: Target, args: &mut Args) -> anyhow::Result<()> {
    let mut shown = 0;
    let mut say = |step: MoveStep| {
        if worth_a_line(&step, &mut shown) {
            println!("{step:?}");
        }
    };
    match command {
        "core-move" => move_core(target, args, &mut say),
        "core-move-start" => {
            let dir = required(args, "--dir")?;
            // Nothing here can see the old core: starting next to it is the user's call to make.
            anyhow::ensure!(
                args.flag("--old-stopped"),
                "core-move-start starts the new core next to whatever runs: stop the old core \
                 first, then pass --old-stopped"
            );
            let (conn, privilege) = connect(&target, args)?;
            args.done()?;
            let state = core_move::destination(&conn, &privilege, &dir, None)?;
            if state == core_move::Destination::ReportPending {
                confirm_report(
                    "The final report was not transferred. Keep both copies. Restore the matching stopped database in the new instance's data directory first, or explicitly accept starting without it. This command does not copy strategies either.",
                )?;
            }
            if state != core_move::Destination::Running {
                start(&conn, &privilege, &dir, &mut say)?;
            }
            core_move::finish(&conn, &privilege, &dir, &mut say)
                .context("check final cleanup on the new service")
        }
        "core-move-finish" => {
            let dir = required(args, "--dir")?;
            let (conn, privilege) = connect(&target, args)?;
            args.done()?;
            core_move::finish(&conn, &privilege, &dir, &mut say)
        }
        "core-move-remove" => {
            let dir = required(args, "--dir")?;
            let (conn, privilege) = connect(&target, args)?;
            args.done()?;
            core_move::remove(&conn, &privilege, &dir, &mut say)
        }
        "core-close-password" => close_password(&target, args),
        other => anyhow::bail!("unknown command {other:?}"),
    }
}

/// `core-move`: gather the move, install the new core, stop the old one, start the new one.
fn move_core(target: Target, args: &mut Args, say: &mut dyn FnMut(MoveStep)) -> anyhow::Result<()> {
    let zip = args.value("--zip")?.map(PathBuf::from);
    let exchange = args.value("--exchange")?;
    let core = args.value("--core")?;
    let key_file = args.value("--key-file")?;
    let new_key = args.flag("--new-key");
    let no_db = args.flag("--no-report-db");
    let no_strategy_sync = args.flag("--no-strategy-sync");
    let strategies_off = args.flag("--strategies-off");
    let old_stopped = args.flag("--old-stopped");
    let from = args.value("--from")?;
    let dir = required(args, "--dir")?;
    let proto_port: u16 = required(args, "--proto-port")?
        .parse()
        .context("--proto-port")?;
    let package = args
        .value("--package")?
        .unwrap_or_else(|| core_move::RELEASE_PACKAGE.to_owned());
    let key_out = args.value("--key-out")?;
    let egress = match args.value("--egress")? {
        Some(address) => Some(address.parse::<Ipv4Addr>().context("--egress")?),
        None => None,
    };
    let public_ip = match args.value("--public-ip")? {
        Some(ip) => ip.parse::<Ipv4Addr>().context("--public-ip")?,
        None => target.host.parse::<Ipv4Addr>().map_err(|_| {
            anyhow::anyhow!("--host is not an IPv4 address: give the server's --public-ip")
        })?,
    };
    let key = match (core, key_file, new_key) {
        (Some(pick), None, false) => KeySource::Core(pick),
        (None, Some(path), false) => KeySource::PacketFile(path.into()),
        (None, None, true) => {
            anyhow::ensure!(
                key_out.is_some(),
                "--new-key needs --key-out <file> to keep it"
            );
            println!(
                "A NEW MoonProto key: every terminal of this core will need the new packet. The \
                 core keeps the transport mode its settings name; the packet says V0."
            );
            KeySource::NewKey
        }
        _ => {
            anyhow::bail!("give exactly one of --core <name|uid>, --key-file <packet> or --new-key")
        }
    };
    let request = Request {
        key,
        zip,
        exchange,
        from,
        report_db: !no_db,
        strategy_sync: !no_strategy_sync,
        strategies_off,
        public_ip,
        proto_port,
    };
    let (conn, privilege) = connect(&target, args)?;
    args.done()?;

    let mut plan = Plan::build(&request, say, &|| false)
        .map_err(with_zip_hint)
        .map_err(with_exchange_hint)?;
    // `--old-stopped` stands in for the stop only where the move cannot stop the old core itself.
    anyhow::ensure!(
        plan.has_old_core() != old_stopped,
        "{}",
        if old_stopped {
            "--old-stopped is for an old core whose address is not known; this one is stopped by \
             the move itself"
        } else {
            "the old core's address is not known, so it cannot be stopped from here: stop it, then \
             pass --old-stopped"
        }
    );
    confirm_secrets(&target)?;

    // Written before the install: the core consumes its key file on the first start, so a
    // packet that could not be saved afterwards would leave a core nobody can reach.
    if let Some(path) = &key_out {
        std::fs::write(path, &plan.packet_text).with_context(|| format!("write {path}"))?;
        println!("connection packet written to {path} (valid once the move succeeds)");
    }
    core_move::check(&conn, &privilege, proto_port, say)?;
    let installed = core_move::install(
        &conn,
        &privilege,
        &core_move::Install {
            dir: &dir,
            proto_port,
            package_url: &package,
            archive: &plan.archive.bytes,
            key_packet: &plan.packet_text,
            ini_flag_added: plan.archive.ini_flag_added,
            report_pending: plan.report_uid.is_some(),
            egress,
        },
        say,
        &|| false,
    )?;
    println!(
        "MOVE_DIRECTORY={}\nMOVE_SERVICE={}\nswap: {:?}\nkeep ip: {:?}",
        installed.dir, installed.unit, installed.swap, installed.keep_ip
    );
    let dir = installed.dir.as_str();
    let pending = || {
        format!(
            "new installation kept in {dir}. Check both services, auto-start, report and strategies. No start was requested"
        )
    };
    if plan.report_uid.is_some() {
        println!(
            "The report is not in the ZIP. It will be sent separately after shutdown. An interrupted move needs the stopped database restored and checked before starting."
        );
    }
    if plan.carry_required && plan.strategies.is_some() {
        println!(
            "This move requires the strategy carry. Do not use core-move-start unless the strategy set has been restored and checked."
        );
    }
    if plan.has_old_core() {
        loop {
            // Read again before every request: the old core kept trading meanwhile.
            plan.refresh_strategies(say);
            let open_deals = match plan
                .stop_old(say, &|| false, &mut || {}, None)
                .with_context(pending)?
            {
                StopAnswer::Stopped => break,
                StopAnswer::Refused { open_deals } => open_deals,
                StopAnswer::NotReached => anyhow::bail!(
                    "no shutdown request reached the source. Check the source service and its auto-start before continuing. The new installation is kept at {dir}"
                ),
            };
            println!(
                "The old core keeps running ({} unfinished deals). Stop it in Moonbot Classic; asking \
                 again in {} s. Ctrl+C leaves the new core installed, not started.",
                open_deals.map_or("?".to_owned(), |n| n.to_string()),
                STOP_RETRY.as_secs()
            );
            std::thread::sleep(STOP_RETRY);
        }
    }
    if plan.report_uid.is_some() {
        let report = plan.copy_report(&conn, &privilege, dir, say, &|| false).with_context(|| {
            format!("report not transferred. The installation is kept in {dir}. Check the old database before starting")
        })?;
        anyhow::ensure!(
            report.is_some_and(|db| db.open_rows == 0
                && db.epoch.is_some()
                && !plan.report_conflicts(&db)),
            "incomplete local report at {dir}. Keep both copies and restore the final report from the stopped source before starting"
        );
        // This CLI has no live report subscription. Even a matching row count
        // cannot establish that the terminal saw the last trade close.
        confirm_report(
            "Copied the terminal replica. Verify the last trades against the stopped source and check that its auto-start is off.",
        )?;
    }
    if plan.has_old_core() {
        plan.source_still_stopped()?;
    }
    start(&conn, &privilege, dir, say)?;
    let strategies = plan.carry_strategies(say, &|| false).with_context(|| {
        format!("the new core started at {dir}. Keep both copies. Check the strategies before switching terminals")
    })?;
    core_move::finish(&conn, &privilege, dir, say)
        .context("the new core started. Check final cleanup separately")?;
    if key_out.is_none() {
        println!("connection packet:\n{}", plan.packet_text);
    }
    if !strategies {
        let reason = if request.strategy_sync {
            "The strategy set was not confirmed."
        } else {
            "Strategy transfer was disabled by --no-strategy-sync."
        };
        println!(
            "The new core started. {reason} Verify its strategies and the old service's auto-start before switching terminals. Keep both copies."
        );
        return Ok(());
    }
    println!(
        "Done. Switch the terminals to the new packet. Keep both copies and check the old service's auto-start."
    );
    Ok(())
}

fn confirm_report(warning: &str) -> anyhow::Result<()> {
    print!("{warning} Type yes to start: ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    anyhow::ensure!(answer.trim() == "yes", "not started. Both copies are kept");
    Ok(())
}

fn start(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<()> {
    core_move::start(conn, privilege, dir, say).with_context(|| {
        let status = match core_move::destination(conn, privilege, dir, None) {
            Ok(core_move::Destination::Running) => "the new service is running",
            Ok(_) => "the new service is currently stopped",
            Err(_) => "the new service may already be trading",
        };
        format!("start not confirmed for {dir}. {status}. Keep both copies. Check both services, strategies and auto-start before further actions")
    })
}

/// A required option's value.
pub(super) fn required(args: &mut Args, name: &str) -> anyhow::Result<String> {
    args.value(name)?
        .ok_or_else(|| anyhow::anyhow!("{name} is required"))
}

/// What `--login`, `--login-key` and `--host-key` name.
struct Login {
    user: String,
    key: russh::keys::PrivateKey,
    /// The host key to trust: the pinned one, or `--host-key`.
    pin: String,
}

/// `core-close-password`: turn password logins off on the server, for the key login given.
fn close_password(target: &Target, args: &mut Args) -> anyhow::Result<()> {
    let login = login(target, args)?;
    args.done()?;
    let (conn, privilege) = open(target, &login)?;
    let closed = key_only::close(
        &conn,
        &privilege,
        target,
        &login.user,
        &login.key,
        &login.pin,
    )?;
    match closed {
        Closed::Now => println!(
            "password logins are closed: {} takes key logins only",
            target.addr()
        ),
        Closed::Already => println!("{} took no password login already", target.addr()),
    }
    Ok(())
}

/// Log in with `--login`/`--login-key` against the pinned or `--host-key` fingerprint, and find
/// how that login reaches root.
pub(super) fn connect(target: &Target, args: &mut Args) -> anyhow::Result<(Conn, Privilege)> {
    open(target, &login(target, args)?)
}

/// Read the login's arguments and settle the host key it is checked against.
fn login(target: &Target, args: &mut Args) -> anyhow::Result<Login> {
    let user = required(args, "--login")?;
    let key = read_key(&required(args, "--login-key")?)?;
    let pin = match args.value("--host-key")? {
        Some(pin) => pin,
        None => match hosts::Hosts::load(&hosts::Hosts::path())?.get(&target.addr()) {
            Some(host) => host.fingerprint.clone(),
            None => {
                let seen = moon_remote::ssh::presented_key(target)?;
                anyhow::bail!(
                    "host key of {}: {seen}; re-run with --host-key {seen} after checking it",
                    target.addr()
                );
            }
        },
    };
    Ok(Login { user, key, pin })
}

/// Open the login and find how it reaches root.
fn open(target: &Target, login: &Login) -> anyhow::Result<(Conn, Privilege)> {
    let conn = Conn::open(
        target,
        &Auth::Key {
            user: &login.user,
            key: &login.key,
        },
        &login.pin,
    )?;
    let password = std::env::var("MOON_REMOTE_LOGIN_PASSWORD")
        .ok()
        .map(zeroize::Zeroizing::new);
    let privilege = Privilege::detect(&conn, password.as_ref())?;
    Ok((conn, privilege))
}

/// The settings archive carries the bot's exchange API keys: they leave only on a typed "yes".
fn confirm_secrets(target: &Target) -> anyhow::Result<()> {
    print!(
        "The settings archive carries the bot's EXCHANGE API KEYS and goes to {}. Type yes: ",
        target.addr()
    );
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    anyhow::ensure!(answer.trim() == "yes", "not sent");
    Ok(())
}

#[cfg(test)]
mod tests;
