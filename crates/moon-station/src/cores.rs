//! Which cores the station connects to, and the bot it runs.
//!
//! `station.toml` lists them, without their keys (`STATION.md` §5.1). Each active core's key is
//! the systemd credential `core-<uid>`: the unit loads it with `LoadCredentialEncrypted=`, and
//! the station reads it from `$CREDENTIALS_DIRECTORY` — a per-service ramfs, so the key is never a
//! file on the server's disk in the clear. The terminal writes both halves.
//! An unavailable credential skips only its core; status keeps that core in the not-ready total.
//!
//! ```toml
//! [[core]]
//! uid = 3
//! name = "BinF1"
//! transport = "v1"   # optional; the key's own mode when absent
//! endpoint_override = "core.example.net:5020" # optional; empty follows the key
//! ```
//!
//! `[tape]` carries the terminal's shared window and the station's recovery policy.
//! Absent window fields use the same defaults as the terminal's `[trade_replay]`:
//!
//! ```toml
//! [tape]
//! margin_s = 600
//! long_position_min = 30
//! auto_catchup = true    # on when absent
//! archive_catchup = true # on when absent
//! max_age_days = 1825    # five years when absent; 0 keeps forever; finite limits 1..3650
//! record_emulator = true # on when absent
//! tuner_only = false     # off when absent: keep tape only for trades the tuner can use
//! min_tail_s = 60        # follows the terminal tuner when pushed; 60 seconds when absent
//! ```
//!
//! `[update]` is whether the station updates itself from the release; on when absent, set from
//! the terminal's Settings:
//!
//! ```toml
//! [update]
//! auto = false
//! ```
//!
//! `[terminal]` is the newest terminal release that drives this station, written by the terminal
//! itself (`moon_remote::station::push_terminal_version`); the automatic update never installs a
//! release past it. Absent — a station set up by an older terminal — the station updates freely.
//! Its own section, not a key of `[update]`: an older station refuses unknown `[update]` keys
//! but ignores an unknown section.
//!
//! ```toml
//! [terminal]
//! version = "v0.69.2"
//! ```
//!
//! `[telegram]` runs the bot, its token the systemd credential `telegram-token` (written by
//! `moon-remote telegram`). `mini_app` also opens the Mini App — and with it switches the station
//! to its account profile (`feed::station::Profile::Account`): orders, balances, strategies and
//! the core's health reach it, as the Mini App's tabs need, and the core's detects for its Detects
//! feed — those while the Mini App is open or an AI interface reads them, not for Control alone.
//! Without `[telegram]`, or with the Mini App off, the station stays light unless the bot's menu
//! shows Control, or `[mcp]` or `[local_agent]` enables the independent AI account feed.
//! The zone and the language are the bot's; the chats paired
//! with it, its menu and the zone the terminal pushes from its header clock are the station's own
//! state (`telegram.json` in the data root), not this file's. Once the terminal has pushed a zone
//! it wins over the one here, which stays the zone of a station no terminal pushed to.
//!
//! ```toml
//! [telegram]
//! mini_app = true
//! zone = "Europe/Moscow"   # the reports' time zone until a pushed one; UTC when absent
//! language = "ru"          # ru | en | es | uk | tr | pt | vi | zh; en when absent
//! ```
//!
//! `[mcp]` runs the AI access service (`moon_ai::mcp`): `public_url` for clients that open an HTTPS
//! address (set up by `moon-remote` with Caddy), `tunnel_id` for ChatGPT through the station's own
//! OpenAI Secure MCP Tunnel client, whose key is the systemd credential `openai-tunnel-key`. Either
//! or both.
//!
//! ```toml
//! [mcp]
//! public_url = "https://203.0.113.7"              # optional
//! tunnel_id = "tunnel_0123456789abcdef0123456789abcdef" # optional
//! ```
//!
//! A `key =` line is refused rather than ignored: a key in a plain file is exactly what this
//! layout exists to prevent.
//!
//! Without the file — or with one that lists no `[[core]]`, whose `[tape]` and `[update]` then
//! apply — a build with the `terminal-config` feature reads the terminal's own
//! configuration from the same data root (a copy of its `cfg/`), which is how the probe runs on
//! the developer's machine. A COPY: loading may assign uids to entries that lack one and save
//! them, without the terminal's durable-store uid floor.

use std::path::Path;

use anyhow::Context;
use jiff::tz::TimeZone;
use moon_core::config::{AppConfig, FeedFlags, Language, Secret, ServerConfig, TransportVersion};
use moon_core::feed::station::Profile;
use moon_core::station_api::{ListedCore, core_address, key_fingerprint};
use moon_core::update::ReleaseVersion;
use serde::Deserialize;
use zeroize::Zeroizing;

/// The credential holding the bot token.
const TOKEN_CREDENTIAL: &str = "telegram-token";
/// The credential holding the OpenAI tunnel key (`[mcp] tunnel_id`).
pub(crate) const TUNNEL_KEY_CREDENTIAL: &str = "openai-tunnel-key";

/// The OpenAI tunnel key, as systemd placed it for this run.
pub(crate) fn tunnel_key() -> anyhow::Result<Secret> {
    let creds = std::env::var_os("CREDENTIALS_DIRECTORY").map(std::path::PathBuf::from);
    credential(creds.as_deref(), TUNNEL_KEY_CREDENTIAL)
}

/// `station.toml`.
#[derive(Deserialize)]
struct StationFile {
    /// Written monotonically by configuration pushes, never decreased by removal.
    #[serde(default)]
    core_uid_high_water: u64,
    #[serde(default, rename = "core")]
    cores: Vec<CoreEntry>,
    #[serde(default)]
    tape: Tape,
    telegram: Option<TelegramSection>,
    mcp: Option<moon_ai::mcp::Config>,
    #[cfg(target_os = "linux")]
    local_agent: Option<crate::local_agent::Config>,
    #[serde(default)]
    update: UpdateSection,
    #[serde(default)]
    terminal: TerminalSection,
}

/// `[terminal]`: the newest terminal release that reported to this station (`auto_update.rs`).
/// Unknown keys are tolerated, so a later terminal can add one without stranding this station.
#[derive(Default, Deserialize)]
struct TerminalSection {
    /// A release tag; anything else reads as absent (logged), never as a failed file.
    version: Option<toml::Value>,
}

impl TerminalSection {
    /// The recorded release, `None` when absent or not a release tag.
    fn release(&self) -> Option<ReleaseVersion> {
        let value = self.version.as_ref()?;
        let text = value.as_str().unwrap_or_default();
        let version = ReleaseVersion::parse(text);
        if version.is_none() {
            log::warn!("[terminal] version {value} is not a release tag; updates are not held");
        }
        version
    }
}

/// `[update]`: whether the station updates itself from the release (`auto_update.rs`).
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSection {
    /// Absent means on.
    auto: Option<bool>,
}

/// `[tape]`: the recording window and recovery choices. Absent window fields use shared storage
/// defaults; absent recovery switches enable full catch-up and retention defaults to five years
/// including emulator trades.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tape {
    /// Seconds of prints on each side of a trade (`[trade_replay] margin_s`).
    pub margin_s: Option<u32>,
    /// From how many minutes a position is recorded as its two ends
    /// (`[trade_replay] long_position_min`).
    pub long_position_min: Option<u32>,
    /// Automatically recover closed-trade tape; absent means on.
    pub auto_catchup: Option<bool>,
    /// Allow daily archive recovery; absent means on.
    pub archive_catchup: Option<bool>,
    /// Retain tape up to this close age, clamped to 1..3650; zero means forever, absent five years.
    pub max_age_days: Option<u16>,
    /// Record emulator trades; absent means on.
    pub record_emulator: Option<bool>,
    /// Keep and fetch tape only for trades the tuner can use; absent means off.
    pub tuner_only: Option<bool>,
    /// Minimum post-close tape in seconds; absent means the shared 60-second default.
    pub min_tail_s: Option<u32>,
}

/// `[telegram]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TelegramSection {
    #[serde(default)]
    mini_app: bool,
    zone: Option<String>,
    language: Option<String>,
}

/// The bot the station runs.
pub struct Telegram {
    /// `None` when the credential is missing or empty: the bot stays off, the rest of the station
    /// runs — the cores do not wait on the bot.
    pub token: Option<Secret>,
    /// The Mini App is open, and the station runs the account it shows.
    pub mini_app: bool,
    /// The zone every report and Mini App time is shown in.
    pub zone: TimeZone,
    pub language: Language,
}

impl Telegram {
    /// Whether this configuration equals `other`, the token included: any difference takes a
    /// restart, which a reload cannot give.
    pub fn same_as(&self, other: &Self) -> bool {
        self.mini_app == other.mini_app
            && self.zone == other.zone
            && self.language == other.language
            && self.token.as_ref().map(Secret::expose) == other.token.as_ref().map(Secret::expose)
    }
}

/// What the station runs with: the cores, the tape window and the bot.
pub struct Station {
    /// Independent AI access: the public HTTPS endpoint, the OpenAI tunnel for ChatGPT, or both;
    /// its owner permissions live in the private auth store.
    pub mcp: Option<moon_ai::mcp::Config>,
    #[cfg(target_os = "linux")]
    pub local_agent: Option<crate::local_agent::Config>,
    /// Persisted allocation floor, raised from all configured identities.
    pub core_uid_high_water: u64,
    /// Every configured core, including entries with unavailable credentials.
    pub listed: Vec<ListedCore>,
    pub config: AppConfig,
    pub tape: Tape,
    pub telegram: Option<Telegram>,
    /// `[update] auto`: the station updates itself from the release.
    pub auto_update: bool,
    /// `[terminal] version`: the newest terminal release that reported; the automatic update
    /// never installs a release past it. `None` updates freely.
    pub terminal_version: Option<ReleaseVersion>,
    /// Active cores skipped because their credentials are unavailable, for status reporting.
    pub skipped_cores: Vec<String>,
}

impl Station {
    /// An explicitly configured agent uses the account read model and bounded detect ring.
    pub fn agent_reads(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.local_agent.is_some() {
            return true;
        }
        self.mcp.is_some()
    }

    /// Select the account profile for an enabled agent interface or a configured bot that uses
    /// account data through its Mini App or Control section. The Station chooses this at startup.
    pub fn profile(&self, control: bool) -> Profile {
        if self.agent_reads() {
            return Profile::Account;
        }
        match &self.telegram {
            Some(telegram) if (telegram.mini_app || control) && telegram.token.is_some() => {
                Profile::Account
            }
            _ => Profile::Reports,
        }
    }

    /// Whether the Mini App is open: `[telegram] mini_app = true` and a token for the bot that
    /// serves it. One of the two readers of the core's detects (see [`Self::reads_detects`]); the
    /// bot's Control section shows none.
    pub fn mini_app_open(&self) -> bool {
        self.telegram
            .as_ref()
            .is_some_and(|telegram| telegram.mini_app && telegram.token.is_some())
    }

    /// Whether something on the station reads the cores' detects: the Mini App's Detects feed
    /// ([`Self::mini_app_open`]) or an AI interface's `market_detects` ([`Self::agent_reads`]).
    /// Both read the same bounded ring the feed keeps, so either one turns the detects on.
    pub fn reads_detects(&self) -> bool {
        self.mini_app_open() || self.agent_reads()
    }
}

/// One `[[core]]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreEntry {
    /// The station's stable identity for report rows, traces and the credential `core-<uid>`.
    /// Terminal identities are independent; the terminal matches them by core address.
    uid: u64,
    name: String,
    /// Skip a core without deleting its entry.
    #[serde(default = "default_true")]
    active: bool,
    /// A transport mode the terminal overrides the key's with.
    #[serde(default)]
    transport: Option<TransportVersion>,
    /// The terminal's hand-typed endpoint, carried into the feed unchanged.
    #[serde(default)]
    endpoint_override: String,
}

/// What the light station reads from a core: its reports alone (`STATION.md` §3.2). Above all no
/// `log`: with it the feed writes every core's log to the data root, and the station keeps no
/// logs. It does not even ask the core for its log (`log_delivery`): the clock offset comes from
/// the core's Ping.
const STATION_FEED: FeedFlags = FeedFlags {
    orders: false,
    detects: false,
    reports: true,
    balance: false,
    strategies: false,
    log: false,
    alerts: false,
    arb: false,
    log_delivery: false,
};

/// What the account station reads besides: the account its tabs show — orders, balances,
/// strategies. Still no log, detects, chart alerts or `arb`.
const ACCOUNT_FEED: FeedFlags = FeedFlags {
    orders: true,
    balance: true,
    strategies: true,
    ..STATION_FEED
};

/// What the account station reads besides when something on it reads detects: the core's
/// detects, for the Mini App's Detects feed and the AI tool `market_detects`.
///
/// `detects` alone carries drawn-figure alert firings too: the core sends them as detects, and the
/// feed takes every detect in when `detects` is on. `alerts` stays off — it is the chart-alert
/// OBJECTS (a snapshot request on every connect, each upsert logged in full), which nothing on the
/// station draws and the station's event filter drops anyway.
const DETECTS_FEED: FeedFlags = FeedFlags {
    detects: true,
    ..ACCOUNT_FEED
};

/// Give every core the feed of `profile`, plus the detects when something on the station reads
/// them.
///
/// Args:
///     config: The configuration whose cores get the feed.
///     profile: The profile the station runs.
///     detects: [`Station::reads_detects`] — the Mini App or an AI interface reads detects; an
///         account opened for the bot's Control section alone does not.
pub fn set_feed(config: &mut AppConfig, profile: Profile, detects: bool) {
    let feed = match profile {
        Profile::Reports => STATION_FEED,
        Profile::Account if detects => DETECTS_FEED,
        Profile::Account => ACCOUNT_FEED,
    };
    for server in &mut config.servers {
        server.feed = feed;
    }
}

fn default_true() -> bool {
    true
}

/// A reload failure must not quote the selected path or invalid configuration data.
pub(crate) fn load_failure(error: &anyhow::Error) -> String {
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        return format!("{:?}", io.kind());
    }
    "invalid configuration".to_owned()
}

/// The station's configuration: every core of `station.toml` at `path`, or of the terminal's own
/// files when there is none — or, on a `terminal-config` build, when the file lists none.
/// Unavailable core credentials skip only that core, with a warning.
pub fn load(path: &Path) -> anyhow::Result<Station> {
    if path.exists() {
        let text = std::fs::read_to_string(path).context("config not read")?;
        #[cfg(feature = "terminal-config")]
        if let Some(station) = terminal_config_with(&text).context("invalid configuration")? {
            return Ok(station);
        }
        let creds = std::env::var_os("CREDENTIALS_DIRECTORY").map(std::path::PathBuf::from);
        return from_station_file(&text, creds.as_deref()).context("invalid configuration");
    }
    terminal_config(path)
}

/// Seed upgrades from retained report rows; unreadable history disables allocation safely.
pub fn observed_high_water(configured: u64) -> u64 {
    let reports =
        moon_core::db::open_readonly().and_then(|conn| moon_core::db::max_core_uid(&conn));
    high_water_from_reports(configured, reports)
}

/// Fold the persisted/configured maximum with report history, failing closed on read errors.
fn high_water_from_reports(
    configured: u64,
    reports: moon_core::db::ReadResult<Option<u64>>,
) -> u64 {
    match reports {
        Ok(maximum) => configured.max(maximum.unwrap_or(0)),
        Err(moon_core::db::ReadFail::NotReady) => configured,
        Err(error) => {
            log::error!("station uid history unreadable: {error}; new core allocation disabled");
            u64::MAX
        }
    }
}

/// `creds` is the credentials directory; `None` when the process was not given one. Keep the
/// station running and every core listed when one credential cannot be read, while rejecting
/// malformed configuration. Listings never contain keys.
fn from_station_file(text: &str, creds: Option<&Path>) -> anyhow::Result<Station> {
    let file: StationFile = moon_core::config::parse_toml(text)?;
    anyhow::ensure!(!file.cores.is_empty(), "no [[core]] entries");
    // A uid keys a core's reports, traces and tape: two entries sharing one would merge two
    // cores' histories, and 0 means "unassigned" everywhere in the terminal.
    let mut seen = std::collections::HashSet::new();
    for entry in &file.cores {
        let label = moon_core::feed::core_snapshot_label(entry.uid, &entry.name);
        anyhow::ensure!(entry.uid != 0, "{label}: uid 0 is not a uid");
        anyhow::ensure!(
            seen.insert(entry.uid),
            "{label}: uid {} is used twice",
            entry.uid
        );
    }
    #[cfg(target_os = "linux")]
    let local_agent = if let Some(agent) = file.local_agent {
        agent.validate()?;
        let missing = agent.cores().find(|core| !seen.contains(core));
        if let Some(core) = missing {
            // Removing a core through the existing control path can leave this section behind.
            log::warn!("local agent disabled: bound core UID {core} is not configured");
            None
        } else {
            Some(agent)
        }
    } else {
        None
    };
    let mut skipped_cores = Vec::new();
    let mut servers = Vec::new();
    let mut listed = Vec::new();
    for entry in file.cores {
        // Inactive cores read credentials only for the listing, never for a connection.
        let key = core_key(creds, entry.uid);
        listed.push(ListedCore {
            uid: entry.uid,
            name: entry.name.clone(),
            address: key
                .as_ref()
                .ok()
                .and_then(|key| core_address(key.expose(), &entry.endpoint_override)),
            key_fp: key.as_ref().ok().map(|key| key_fingerprint(key.expose())),
            endpoint_override: Some(entry.endpoint_override.clone()),
        });
        // Every other field keeps the terminal's own default for a new server.
        // `id` alone has no serde default; it is set from the uid below.
        let mut server: ServerConfig = moon_core::config::parse_toml("id = 0")?;
        server.uid = entry.uid;
        if entry.active {
            match key {
                Ok(key) => server.key = key,
                Err(e) => {
                    let skipped = format!(
                        "{}: credential unavailable, skipped",
                        moon_core::feed::core_snapshot_label(entry.uid, &entry.name)
                    );
                    log::warn!("{skipped}: {e:#}");
                    skipped_cores.push(skipped);
                    continue;
                }
            }
        }
        server.name = entry.name;
        server.active = entry.active;
        server.transport = entry.transport;
        server.endpoint_override = entry.endpoint_override;
        servers.push(server);
    }
    let telegram = file
        .telegram
        .map(|section| telegram(section, creds))
        .transpose()
        .context("[telegram]")?;
    let mut station = Station {
        mcp: file.mcp,
        #[cfg(target_os = "linux")]
        local_agent,
        core_uid_high_water: file
            .core_uid_high_water
            .max(seen.into_iter().max().unwrap_or(0)),
        listed,
        config: AppConfig::headless(servers),
        tape: file.tape,
        telegram,
        auto_update: file.update.auto.unwrap_or(true),
        terminal_version: file.terminal.release(),
        skipped_cores,
    };
    // What `station.toml` alone asks for; the station's start adds the bot's menu (`profile`).
    let profile = station.profile(false);
    let detects = station.reads_detects();
    set_feed(&mut station.config, profile, detects);
    Ok(station)
}

/// Resolve `[telegram]` with its token, defaulting an absent zone to UTC and language to English.
///
/// Invalid zones or unsupported language prefixes return an error. Missing or unreadable token
/// credentials are logged and leave the bot disabled without rejecting the configuration.
fn telegram(section: TelegramSection, creds: Option<&Path>) -> anyhow::Result<Telegram> {
    let zone = match section.zone {
        Some(name) => moon_core::util::display_time::zone_by_name(&name)
            .ok_or_else(|| anyhow::anyhow!("zone {name:?} is not an IANA time zone"))?,
        None => TimeZone::UTC,
    };
    let language = match section.language {
        Some(code) => Language::from_code(&code).ok_or_else(|| {
            anyhow::anyhow!("language {code:?}: ru, en, es, uk, tr, pt, vi or zh")
        })?,
        None => Language::En,
    };
    let token = credential(creds, TOKEN_CREDENTIAL)
        .inspect_err(|e| log::error!("[telegram]: {e:#}; the bot stays off"))
        .ok();
    Ok(Telegram {
        token,
        mini_app: section.mini_app,
        zone,
        language,
    })
}

/// The credential `core-<uid>`, as systemd placed it.
fn core_key(creds: Option<&Path>, uid: u64) -> anyhow::Result<Secret> {
    credential(creds, &format!("core-{uid}"))
}

/// The credential `name`, as systemd placed it.
fn credential(creds: Option<&Path>, name: &str) -> anyhow::Result<Secret> {
    let dir = creds.ok_or_else(|| {
        anyhow::anyhow!(
            "no $CREDENTIALS_DIRECTORY: run under systemd with LoadCredentialEncrypted={name}:…"
        )
    })?;
    let text = Zeroizing::new(
        std::fs::read_to_string(dir.join(name))
            .with_context(|| format!("read credential {name}"))?,
    );
    let value = text.trim();
    anyhow::ensure!(!value.is_empty(), "credential {name} is empty");
    Ok(Secret::new(value))
}

#[cfg(feature = "terminal-config")]
/// Load the terminal-config probe and describe its cores without exposing their keys.
fn terminal_config(_missing: &Path) -> anyhow::Result<Station> {
    log::info!("no station.toml: reading the terminal's configuration from the data root");
    let config = AppConfig::load(None, false)?;
    let listed = config
        .servers
        .iter()
        .map(|server| ListedCore {
            uid: server.uid,
            name: server.name.clone(),
            address: core_address(server.key.expose(), &server.endpoint_override),
            key_fp: (!server.key.is_empty()).then(|| key_fingerprint(server.key.expose())),
            endpoint_override: Some(server.endpoint_override.clone()),
        })
        .collect();
    Ok(Station {
        mcp: None,
        #[cfg(target_os = "linux")]
        local_agent: None,
        core_uid_high_water: config
            .servers
            .iter()
            .map(|server| server.uid)
            .max()
            .unwrap_or(0),
        listed,
        config,
        tape: Tape::default(),
        telegram: None,
        auto_update: true,
        terminal_version: None,
        skipped_cores: Vec::new(),
    })
}

#[cfg(feature = "terminal-config")]
/// A `station.toml` with no `[[core]]` on a terminal-config build: the terminal's cores with this
/// file's `[tape]` and `[update]`. It runs the station's recording settings of a reported station
/// against real cores on a developer's machine (#1081), where the cores' keys exist only in the
/// terminal's `servers.enc`.
///
/// Returns:
///     `None` when the file lists cores of its own, which then load as on any station.
fn terminal_config_with(text: &str) -> anyhow::Result<Option<Station>> {
    let file: StationFile = moon_core::config::parse_toml(text)?;
    if !file.cores.is_empty() {
        return Ok(None);
    }
    // The terminal-config path runs no bot; a section that would silently do nothing is refused.
    anyhow::ensure!(
        file.telegram.is_none(),
        "[telegram] needs [[core]] entries: the terminal's cores run without a bot"
    );
    #[cfg(target_os = "linux")]
    anyhow::ensure!(
        file.local_agent.is_none(),
        "[local_agent] needs explicit [[core]] entries"
    );
    let mut station = terminal_config(Path::new(""))?;
    station.tape = file.tape;
    station.mcp = file.mcp;
    station.auto_update = file.update.auto.unwrap_or(true);
    station.terminal_version = file.terminal.release();
    // The main loop adds report history to the configured floor on both paths.
    station.core_uid_high_water = station.core_uid_high_water.max(file.core_uid_high_water);
    Ok(Some(station))
}

#[cfg(not(feature = "terminal-config"))]
/// A headless station cannot start without its own configuration.
fn terminal_config(_missing: &Path) -> anyhow::Result<Station> {
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "station configuration not found: it lists the cores to connect to",
    )
    .into())
}

#[cfg(test)]
mod tests;
