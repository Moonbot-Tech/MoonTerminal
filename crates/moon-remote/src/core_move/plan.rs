//! A move takes the settings and strategies from the running core. Its
//! report is rebuilt separately after the stop so a trade can close during
//! installation without leaving the new core on an older snapshot.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use moon_core::config::TransportVersion;
use moon_core::core_move::archive::{self, MoveArchive};
use moon_core::core_move::key_packet::ConnectionPacket;
use moon_core::core_move::old_core::{self, StopAnswer};
use moon_core::core_move::report_db;
use moon_core::core_move::snapshot;
use moon_core::core_move::strategies::{self, StrategySet};

use super::{MoveStep, MoveWarning};

/// How long a call to a core waits for it: connect, log in to the exchange, answer.
const CORE_TIMEOUT: Duration = Duration::from_secs(180);

/// Which MoonProto key the moved core runs on.
pub enum KeySource {
    /// A core of this terminal, by uid or name: it keeps its key, its report history and its
    /// strategies.
    Core(String),
    /// A connection packet file: the key of a core this terminal does not hold.
    PacketFile(PathBuf),
    /// A new key: every terminal of the core will need the new packet.
    NewKey,
}

/// What a move is asked to do.
pub struct Request {
    pub key: KeySource,
    /// A settings snapshot saved in MoonBot; `None` takes it from the running core (needs
    /// [`KeySource::Core`]).
    pub zip: Option<PathBuf>,
    /// The core's exchange as the user names it; otherwise the core's own report, or the
    /// strategy files.
    pub exchange: Option<String>,
    /// Where the old core answers, `host:port`, when not at its packet's address.
    pub from: Option<String>,
    /// Rebuild the report database from the replica (with [`KeySource::Core`]).
    pub report_db: bool,
    /// Carry the old core's strategy set over MoonProto (with [`KeySource::Core`]).
    pub strategy_sync: bool,
    /// Carry the strategies switched off.
    pub strategies_off: bool,
    /// The server's public address and the new core's UDP port.
    pub public_ip: Ipv4Addr,
    pub proto_port: u16,
}

/// A move ready to install.
pub struct Plan {
    /// The connection packet at the new address — the one the new core starts from.
    pub packet: ConnectionPacket,
    /// [`Plan::packet`] exported, for the install and for whoever keeps it.
    pub packet_text: String,
    /// The settings archive.
    pub archive: MoveArchive,
    /// The report to rebuild after the source stops, unless explicitly omitted.
    pub report_uid: Option<u64>,
    /// The old core's strategy set, to write to the new core.
    pub strategies: Option<StrategySet>,
    /// Whether the strategy carry must succeed: the snapshot has no strategy file of its own, or
    /// the strategies are to arrive switched off.
    pub carry_required: bool,
    /// Whether the strategies arrive switched off, for a set read again later.
    strategies_off: bool,
    /// The old core's key and address, when it is known.
    old: Option<(ConnectionPacket, String, u16)>,
    service: Option<SourceService>,
    /// Additional evidence of a stale replica, never a substitute for live sync.
    final_report: Option<report_db::CoreDbSummary>,
}

impl Plan {
    /// Gather everything the move takes; see the module docs. `say` hears the progress.
    pub fn build(
        request: &Request,
        say: &mut dyn FnMut(MoveStep),
        cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<Plan> {
        let core = matches!(request.key, KeySource::Core(_));
        anyhow::ensure!(
            request.zip.is_some() || core,
            "give a settings snapshot ZIP: only a move of a terminal core can take the snapshot \
             from the running core instead"
        );
        anyhow::ensure!(
            !request.strategies_off || (core && request.strategy_sync),
            "carrying the strategies switched off needs a terminal core and the strategy carry"
        );
        anyhow::ensure!(
            request.from.is_none() || core,
            "the old core's address belongs to a move of a terminal core"
        );
        let (old_packet, uid) = match &request.key {
            KeySource::Core(pick) => {
                let (uid, packet) = core_packet(pick)?;
                (packet, Some(uid))
            }
            KeySource::PacketFile(path) => {
                let text = std::fs::read_to_string(path)
                    .with_context(|| format!("read {}", path.display()))?;
                let packet = ConnectionPacket::parse(&text).ok_or_else(|| {
                    anyhow::anyhow!("{} is not a Moonbot core connection packet", path.display())
                })?;
                (packet, None)
            }
            KeySource::NewKey => (
                ConnectionPacket::generate(
                    request.public_ip,
                    request.proto_port,
                    TransportVersion::V0,
                )?,
                None,
            ),
        };
        // A generated key belongs to no running core; any other core is reached at the address
        // given for it, else the one its packet names — and is unknown only when there is neither.
        let old = match &request.key {
            KeySource::NewKey => None,
            _ if request.from.is_none() && old_packet.ipv4.is_none() => None,
            _ => {
                let (host, port) = old_core_endpoint(&old_packet, request.from.as_deref())?;
                Some((old_packet.clone(), host, port))
            }
        };
        let packet = old_packet.with_endpoint(request.public_ip, request.proto_port);

        // The exchange is the user's, else the one the old core reports for itself (a terminal
        // core); without either, `archive::compose` reads it off the strategy files. `asked` is
        // whether the old core answered the question, so a refusal can say it named none.
        let (settings, reported, asked) = match &request.zip {
            Some(path) => {
                let bytes = zeroize::Zeroizing::new(
                    std::fs::read(path).with_context(|| format!("read {}", path.display()))?,
                );
                // Asked only when the strategy files cannot settle it: a ZIP of one exchange
                // never needs the old core.
                let ambiguous = archive::strategy_exchanges(&bytes)?.len() > 1;
                let mut asked = false;
                let reported = if request.exchange.is_none() && core && ambiguous {
                    let ask = || -> anyhow::Result<Option<String>> {
                        let (packet, host, port) = old.as_ref().ok_or_else(|| {
                            anyhow::anyhow!("the core's key names no address: give its address")
                        })?;
                        snapshot::exchange_of(config(packet, host, *port)?, CORE_TIMEOUT)
                    };
                    match ask() {
                        Ok(name) => {
                            asked = true;
                            name
                        }
                        Err(e) => {
                            say(MoveStep::Warning(
                                MoveWarning::ExchangeNotAsked,
                                format!("{e:#}"),
                            ));
                            None
                        }
                    }
                } else {
                    None
                };
                (bytes, reported, asked)
            }
            None => {
                let (packet, host, port) = old.as_ref().ok_or_else(|| {
                    anyhow::anyhow!("the core's key names no address: give its address")
                })?;
                let taken = snapshot::download(
                    config(packet, host, *port)?,
                    CORE_TIMEOUT,
                    &mut |bytes| say(MoveStep::SnapshotReceiving { bytes }),
                    cancelled,
                )
                .with_context(|| format!("take the settings snapshot from {host}:{port}"))?;
                say(MoveStep::SnapshotTaken {
                    bytes: taken.bytes.len(),
                    exchange: taken.exchange.clone(),
                });
                (taken.bytes, taken.exchange, true)
            }
        };
        let core_named_none = asked && reported.is_none();
        let exchange = settle_exchange(request.exchange.as_deref(), reported, &settings)?;
        let archive = archive::compose(&settings, exchange.as_deref())
            .map_err(|e| with_core_silence(e, core_named_none))?;
        drop(settings);
        let report_uid = uid.filter(|_| request.report_db);
        anyhow::ensure!(
            report_uid.is_none() || archive.report_db.is_none(),
            "the ZIP already carries the report. Remove it or pass --no-report-db to keep that copy"
        );
        say(MoveStep::Composed {
            exchange: archive.exchange.clone(),
            report_db: archive.report_db.clone(),
            ini_flag_added: archive.ini_flag_added,
        });
        // The carry may fall back to the snapshot's own strategy file only when there is one and
        // the strategies are not to arrive switched off — that file keeps them as they were.
        let carry_required = !archive.has_strategies || request.strategies_off;
        let strategies = match uid {
            Some(_) if request.strategy_sync => {
                let mut set = read_old_strategies(old.as_ref(), carry_required, say)?;
                // Switched off, the new core holds the strategies but trades none until someone
                // checks them — a move that wants the new core verified before it trades.
                if request.strategies_off {
                    for strategy in set.iter_mut().flat_map(|s| s.strategies.iter_mut()) {
                        strategy.checked = false;
                    }
                }
                set
            }
            _ => {
                anyhow::ensure!(
                    archive.has_strategies || !request.strategy_sync,
                    "the snapshot carries no strategy file: the new core would start with a \
                     default set, and terminals would read the real strategies as deleted. Move a \
                     terminal core, add the strategy file to the ZIP, or skip the strategy carry \
                     knowingly"
                );
                None
            }
        };
        Ok(Plan {
            report_uid,
            packet_text: packet.export()?,
            packet,
            archive,
            strategies,
            carry_required,
            strategies_off: request.strategies_off,
            old,
            service: None,
            final_report: None,
        })
    }

    /// Read the old core's strategy set again, just before it is stopped: it kept trading — and
    /// its user editing — while the move was confirmed and installed. A failed read keeps the set
    /// [`Plan::build`] read, with a warning.
    pub fn refresh_strategies(&mut self, say: &mut dyn FnMut(MoveStep)) {
        if self.strategies.is_none() {
            return;
        }
        match read_old_strategies(self.old.as_ref(), true, &mut |_| {}) {
            Ok(Some(mut set)) => {
                if self.strategies_off {
                    for strategy in &mut set.strategies {
                        strategy.checked = false;
                    }
                }
                say(MoveStep::OldStrategies {
                    strategies: set.strategies.len(),
                    folders: set.folders.len(),
                });
                self.strategies = Some(set);
            }
            Ok(None) => {}
            Err(e) => say(MoveStep::Warning(
                MoveWarning::StrategiesNotRefreshed,
                format!("{e:#}"),
            )),
        }
    }

    /// Whether the old core is known, and so can be stopped and watched.
    pub fn has_old_core(&self) -> bool {
        self.old.is_some()
    }

    /// An earlier snapshot is never evidence that this request reached
    /// the source. Without contact, defer to a service check or the owner.
    pub fn stop_old(
        &mut self,
        say: &mut dyn FnMut(MoveStep),
        cancelled: &dyn Fn() -> bool,
        before_request: &mut dyn FnMut(),
        local: Option<&moon_core::local_core::LocalCore>,
    ) -> anyhow::Result<StopAnswer> {
        let (packet, host, port) = self.old.as_ref().context("unknown source address")?;
        if local.is_none() && self.service.is_none() {
            self.service = SourceService::identify(host, *port, packet);
            if self.service.is_none() {
                say(MoveStep::Warning(
                    MoveWarning::CheckStartup,
                    format!("{host}:{port}"),
                ));
            }
        }
        let mut answer = old_core::request_stop(
            config(packet, host, *port)?,
            CORE_TIMEOUT,
            local.is_some() || self.service.is_some(),
            cancelled,
            &mut || {
                before_request();
                say(MoveStep::StopRequested);
            },
        )
        .with_context(|| format!("stop the old core at {host}:{port}"))?;
        if answer == StopAnswer::NotReached {
            anyhow::ensure!(!cancelled(), "move cancelled");
            if let Some(local) = local {
                local.wait_stopped_for_move(old_core::GRACE)?;
                answer = StopAnswer::Stopped;
            } else if let Some(service) = &self.service {
                self.final_report =
                    service.check_stopped(packet, *port, Some(&self.archive.exchange))?;
                say(MoveStep::AutoStartOff);
                answer = StopAnswer::Stopped;
            }
        }
        match answer {
            StopAnswer::Refused { open_deals } => say(MoveStep::OldRefused { open_deals }),
            StopAnswer::Stopped => say(MoveStep::OldStopped),
            StopAnswer::NotReached => {}
        }
        Ok(answer)
    }

    /// Whether the old core answers no connection — stopped by its user after a refusal.
    pub fn old_is_silent(&self) -> anyhow::Result<bool> {
        let (packet, host, port) = self
            .old
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("the old core's address is not known"))?;
        Ok(old_core::is_silent(config(packet, host, *port)?))
    }

    /// Recheck a previously identified source without stopping or disabling it again.
    /// False means only the owner can establish the state of the old service.
    pub fn source_still_stopped(&self) -> anyhow::Result<bool> {
        let (packet, host, port) = self.old.as_ref().context("unknown source address")?;
        let Some(service) = &self.service else {
            anyhow::ensure!(
                !old_core::answers(config(packet, host, *port)?),
                "the source is answering again at {host}:{port}"
            );
            return Ok(false);
        };
        service.check_stopped(packet, *port, None)?;
        Ok(true)
    }

    /// A disagreement with the stopped source always needs a human check.
    pub fn report_conflicts(&self, replica: &report_db::CoreDbSummary) -> bool {
        self.final_report
            .as_ref()
            .is_some_and(|source| source != replica)
    }

    /// Upload a fresh report only while the new installation is still
    /// untouched. An open row might have closed during a disconnect.
    pub fn copy_report(
        &self,
        conn: &crate::ssh::Conn,
        privilege: &crate::script::Privilege,
        dir: &str,
        say: &mut dyn FnMut(MoveStep),
        cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<Option<report_db::CoreDbSummary>> {
        let Some(uid) = self.report_uid else {
            return Ok(None);
        };
        let replica = moon_core::config::paths::reports_db_path_no_create();
        let Some((file, summary)) = rebuild_db(&replica, uid)? else {
            say(MoveStep::ReportDbSkipped);
            return Ok(None);
        };
        let mut source = std::fs::File::open(&file.path)?;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let size = std::io::copy(&mut source, &mut gz)?;
        let command = super::command("report", &[dir, &self.archive.exchange, &size.to_string()]);
        let bytes = gz.finish()?;
        anyhow::ensure!(!cancelled(), "move cancelled");
        let out = privilege.run(conn, &command, &bytes, super::UPLOAD_TIMEOUT)?;
        anyhow::ensure!(
            out.stdout_text().lines().any(|line| line == "REPORT_OK"),
            "the new server did not confirm the report"
        );
        say(MoveStep::ReportDb {
            rows: summary.rows,
            open_rows: summary.open_rows,
            epoch: summary.epoch,
        });
        Ok(Some(summary))
    }

    /// True only when the new core confirmed the carried strategies.
    /// No source set or an optional write failure requires manual verification.
    pub fn carry_strategies(
        &self,
        say: &mut dyn FnMut(MoveStep),
        cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<bool> {
        let Some(set) = &self.strategies else {
            return Ok(false);
        };
        let host = self
            .packet
            .ipv4
            .map(|ip| ip.to_string())
            .ok_or_else(|| anyhow::anyhow!("the new packet names no address"))?;
        let cfg = config(&self.packet, &host, self.packet.port)?;
        match strategies::write_set(cfg, set, CORE_TIMEOUT, cancelled) {
            Ok(carried) => {
                say(MoveStep::StrategiesWritten {
                    written: carried.written,
                    deleted: carried.deleted,
                });
                Ok(true)
            }
            Err(e) if !self.carry_required && !cancelled() => {
                say(MoveStep::Warning(
                    MoveWarning::StrategiesNotConfirmed,
                    format!("{e:#}"),
                ));
                Ok(false)
            }
            Err(e) => Err(e.context(
                "the new core's strategies are NOT confirmed as the old core's (they may be \
                 partly written): do not switch terminals to it",
            )),
        }
    }
}

/// A MoonProto client configuration for the core holding `packet`'s key at `host:port`.
fn config(
    packet: &ConnectionPacket,
    host: &str,
    port: u16,
) -> anyhow::Result<moon_core::core_move::strategies::ClientConfig> {
    strategies::client_config(&packet.export()?, host, port, Some(packet.mode.into()))
}

/// Where the old core answers: `from` when given, else the address its packet names.
pub fn old_core_endpoint(
    packet: &ConnectionPacket,
    from: Option<&str>,
) -> anyhow::Result<(String, u16)> {
    match from {
        Some(endpoint) => {
            let (host, port) = endpoint
                .rsplit_once(':')
                .ok_or_else(|| anyhow::anyhow!("the old core's address wants <host:port>"))?;
            Ok((
                host.to_owned(),
                port.parse::<u16>().context("the old core's port")?,
            ))
        }
        None => {
            let ip = packet.ipv4.ok_or_else(|| {
                anyhow::anyhow!("the core's key names no address: give the old core's address")
            })?;
            Ok((ip.to_string(), packet.port))
        }
    }
}

/// The old core's strategy set. When it cannot be read: an error if the carry is `required`,
/// else `None` with a warning — the snapshot's own file then stands in.
fn read_old_strategies(
    old: Option<&(ConnectionPacket, String, u16)>,
    required: bool,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<Option<StrategySet>> {
    let read = || -> anyhow::Result<StrategySet> {
        let (packet, host, port) =
            old.ok_or_else(|| anyhow::anyhow!("the old core's address is not known"))?;
        strategies::read_set(config(packet, host, *port)?, CORE_TIMEOUT)
            .with_context(|| format!("read the old core's strategies at {host}:{port}"))
    };
    match read() {
        Ok(set) => {
            say(MoveStep::OldStrategies {
                strategies: set.strategies.len(),
                folders: set.folders.len(),
            });
            Ok(Some(set))
        }
        Err(e) if !required => {
            say(MoveStep::Warning(
                MoveWarning::StrategiesNotRead,
                format!("{e:#}"),
            ));
            Ok(None)
        }
        Err(e) => Err(e.context(
            "the old core's strategy set could not be read, and the move needs it (no strategy \
             file in the snapshot, or the strategies are to arrive switched off)",
        )),
    }
}

/// The uid and connection packet of a core of this terminal, by uid or name.
fn core_packet(pick: &str) -> anyhow::Result<(u64, ConnectionPacket)> {
    let all = moon_core::config::read_core_keys()?;
    let mut found = all
        .iter()
        .filter(|e| e.uid.to_string() == pick || e.name.eq_ignore_ascii_case(pick));
    let entry = found
        .next()
        .ok_or_else(|| anyhow::anyhow!("no core {pick:?} in servers.enc"))?;
    anyhow::ensure!(
        found.next().is_none(),
        "{pick:?} names more than one core: give its uid"
    );
    anyhow::ensure!(
        entry.uid != 0,
        "core {:?} has no uid yet: start the terminal once",
        entry.name
    );
    let mut packet = ConnectionPacket::parse(entry.key.expose()).ok_or_else(|| {
        anyhow::anyhow!(
            "core {:?}: its key is not a Moonbot core packet",
            entry.name
        )
    })?;
    if let Some(mode) = entry.transport {
        packet.mode = mode;
    }
    Ok((entry.uid, packet))
}

/// A saved login and the exact service identified on the source before
/// shutdown. A successful connection to the destination cannot stand in for it.
struct SourceService {
    target: crate::ssh::Target,
    core: crate::core_cmds::Located,
}

impl SourceService {
    fn identify(host: &str, port: u16, packet: &ConnectionPacket) -> Option<Self> {
        use crate::{core_cmds, hosts::Hosts, ssh::Target};
        let hosts = Hosts::load(&Hosts::path()).ok()?;
        let login = hosts.app_login_by_ip(host)?;
        let (_, ssh_port) = login.addr.rsplit_once(':')?;
        let target = Target {
            host: host.to_owned(),
            port: ssh_port.parse().ok()?,
        };
        let (conn, privilege) = core_cmds::open(&target, &core_cmds::Login::Admin).ok()?;
        let core_cmds::LocateResult::Found(core) =
            core_cmds::locate(&conn, &privilege, port).ok()?
        else {
            return None;
        };
        let service = Self { target, core };
        service.verify(&conn, &privilege, packet, port).ok()?;
        Some(service)
    }

    fn verify(
        &self,
        conn: &crate::ssh::Conn,
        privilege: &crate::script::Privilege,
        packet: &ConnectionPacket,
        port: u16,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.core.has_mb, "the source cannot confirm its port");
        let key = crate::core_cmds::moonproto_key(conn, privilege, &self.core.dir)?;
        anyhow::ensure!(
            ConnectionPacket::parse(&key)
                .is_some_and(|now| now.port == port && now.same_key(packet)),
            "the source no longer matches the selected core"
        );
        Ok(())
    }

    fn check_stopped(
        &self,
        packet: &ConnectionPacket,
        port: u16,
        retire: Option<&str>,
    ) -> anyhow::Result<Option<report_db::CoreDbSummary>> {
        let (conn, privilege) =
            crate::core_cmds::open(&self.target, &crate::core_cmds::Login::Admin)?;
        self.verify(&conn, &privilege, packet, port)?;
        let out = privilege.run(
            &conn,
            &super::command(
                if retire.is_some() {
                    "retire"
                } else {
                    "source-status"
                },
                &[
                    &self.core.dir,
                    &self.core.unit,
                    &port.to_string(),
                    retire.unwrap_or_default(),
                ],
            ),
            &[],
            crate::script::STEP_TIMEOUT,
        )?;
        anyhow::ensure!(
            out.stdout_text().lines().any(|line| line == "RETIRED"),
            "auto-start not confirmed off"
        );
        Ok(source_report(&out.stdout_text()))
    }
}

fn source_report(stdout: &str) -> Option<report_db::CoreDbSummary> {
    let mut fields = crate::script::value(stdout, "SOURCE_REPORT")?.split('|');
    Some(report_db::CoreDbSummary {
        epoch: Some(fields.next()?.parse().ok()?).filter(|v| *v != 0),
        rows: fields.next()?.parse().ok()?,
        open_rows: fields.next()?.parse().ok()?,
        high_water: fields.next()?.parse().ok()?,
    })
}

/// A rebuilt report database in a temporary file, deleted when dropped.
struct TempDb {
    path: PathBuf,
}

impl Drop for TempDb {
    /// The file holds the core's whole trade history: it never outlives the move.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Acquire cleanup ownership only after this invocation created a copy.
fn rebuild_db(
    replica: &std::path::Path,
    uid: u64,
) -> anyhow::Result<Option<(TempDb, report_db::CoreDbSummary)>> {
    if !replica.try_exists()? {
        return Ok(None);
    }
    let mut bytes = [0; 8];
    getrandom::getrandom(&mut bytes)?;
    let path = std::env::temp_dir().join(format!(
        "moon-core-move-{uid}-{:016x}.db",
        u64::from_le_bytes(bytes)
    ));
    Ok(report_db::build(replica, uid, &path)?.map(|summary| (TempDb { path }, summary)))
}

/// The exchange the archive is filed under: the user's `chosen` as given, else the old core's
/// `reported` name checked against `settings`' strategy files, else `None` — left to the
/// strategy files (`archive::compose`).
///
/// A core-reported name decides where the rebuilt report database goes, so it must be one the
/// snapshot's strategy files carry too: a mismatch would file the database under a name the new
/// core never opens.
///
/// Errors:
///     A mismatch, marked as an unsettled exchange (`archive::is_exchange_unsettled`) with the
///     reason alone: only a caller that takes a name (the command line) may ask for one.
fn settle_exchange(
    chosen: Option<&str>,
    reported: Option<String>,
    settings: &[u8],
) -> anyhow::Result<Option<String>> {
    match (chosen, reported) {
        (Some(chosen), _) => Ok(Some(chosen.to_owned())),
        (None, Some(reported)) => {
            let known = archive::strategy_exchanges(settings)?;
            if !known.is_empty() && !known.contains(&reported) {
                return Err(archive::unsettled(format!(
                    "the old core reports exchange {reported:?}, but the snapshot's strategy \
                     files name {}",
                    known.join(", ")
                )));
            }
            Ok(Some(reported))
        }
        (None, None) => Ok(None),
    }
}

/// `error` with the old core's silence said first when it is an unsettled exchange and the core,
/// asked, named none: the strategy files were the only source left, and the user of a caller
/// that cannot take a name (the move window) needs to read why there was no other. Any other
/// error as is.
fn with_core_silence(error: anyhow::Error, core_named_none: bool) -> anyhow::Error {
    if core_named_none && archive::is_exchange_unsettled(&error) {
        error.context("the old core reports no exchange name")
    } else {
        error
    }
}

#[cfg(test)]
mod tests;
