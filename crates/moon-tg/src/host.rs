//! What the Telegram code needs from the process that runs it.
//!
//! The terminal implements this over its `Backend` on the UI thread; the station over its own
//! session and `station.toml`. Everything is called from ONE owner thread — the one that calls
//! [`crate::tick`] — so no method needs to be thread-safe; the only work that leaves that thread
//! is a [`Job`], and its result comes back through [`Finish`] on the same owner thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;

use jiff::tz::TimeZone;
use moon_core::config::AppConfig;
use moon_core::session::{CoreId, SessionManager};
use moon_core::telegram::runtime::Response;

use crate::TelegramState;

/// A result applied back on the owner thread, with the host as it is by then.
pub type Finish = Box<dyn FnOnce(&mut dyn TgHost) + Send>;

/// A blocking read run off the owner thread; its result comes back as a [`Finish`].
pub type Job = Box<dyn FnOnce() -> Finish + Send>;

/// Opens the host's candle cache; called on the executor, never on the owner thread, since the
/// first call may open `klines.sqlite`.
pub type CandleCacheOpener =
    Box<dyn FnOnce() -> Option<moon_core::market::kline_cache::KlineCache> + Send>;

/// Which process runs the bot: what a chat is told the bot depends on differs between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKind {
    /// The desktop terminal: the bot answers while it runs.
    Terminal,
    /// The station: the bot answers around the clock.
    Station,
}

/// The revision of everything a Mini App report or trades read reads besides its request, the
/// model Analytics refreshes on: a commit of the report replica or of the valuation cache moves it,
/// and so does any change of whether readers attach the valuation cache or of the process state
/// report money is built from (`moon_core::db::read_state_revision`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportRevision {
    reports: u64,
    valuation: u64,
    attach: u64,
    state: u64,
}

impl ReportRevision {
    /// The revision now.
    ///
    /// Args:
    ///     reports: The report writer's generation (`ReportsHandle::generation`).
    ///     valuation: The valuation worker's generation (`ValuationHandle::generation`), absent
    ///         where no worker runs and so nothing writes the cache.
    ///
    /// Returns:
    ///     `None` while readers do not attach the valuation cache, or while a read now might not
    ///     read what an earlier one did (`moon_core::db::read_state_revision`): a read then
    ///     differs from a later one with no generation to say so.
    pub fn current(reports: &AtomicU64, valuation: Option<&AtomicU64>) -> Option<Self> {
        let attach = moon_core::db::valuation::attach_epoch()?;
        let state = moon_core::db::read_state_revision()?;
        Some(Self {
            reports: reports.load(Ordering::Acquire),
            valuation: valuation.map_or(0, |generation| generation.load(Ordering::Acquire)),
            attach,
            state,
        })
    }

    /// A revision of given parts, for tests.
    #[cfg(test)]
    pub(crate) fn from_parts(reports: u64, valuation: u64, attach: u64, state: u64) -> Self {
        Self {
            reports,
            valuation,
            attach,
            state,
        }
    }
}

/// The host of the bot and the Mini App.
pub trait TgHost {
    /// Which process this is.
    fn kind(&self) -> HostKind;

    /// Durable notifications file for this host.
    ///
    /// The station keeps it beside `telegram.json`. The terminal keeps it in the telegram
    /// directory. Constructing the path does not create the file.
    fn notifications_path(&self) -> PathBuf;

    /// Saved configuration: the cores (`servers`), their order (`core_sort`) and `telegram`.
    fn config(&self) -> &AppConfig;

    /// Core groups in report order. The terminal uses its saved list; the station
    /// resolves its synced order and legacy fallback before handing groups to renderers.
    fn report_groups(&self) -> Vec<moon_core::config::CoreGroup> {
        self.config().core_groups.clone()
    }

    /// The live core sessions.
    fn session(&self) -> &SessionManager;

    /// The live core sessions, for the Mini App's owner commands.
    fn session_mut(&mut self) -> &mut SessionManager;

    /// The bot's process-only state.
    fn state(&self) -> &TelegramState;

    /// The bot's process-only state, for changes.
    fn state_mut(&mut self) -> &mut TelegramState;

    /// Zone every report and Mini App time is shown in.
    fn report_zone(&self) -> TimeZone;

    /// The revision of the report data, taken before a Mini App read so a later request can tell
    /// whether reading again would answer anything new.
    ///
    /// Returns:
    ///     `None` from a host that cannot name it, whose finished reads then answer only for the
    ///     plain cache TTL.
    fn report_revision(&self) -> Option<ReportRevision> {
        None
    }

    /// Persist `chat_id` as paired and adopt the saved configuration.
    ///
    /// Returns:
    ///     `false` when the save failed; the configuration is then unchanged.
    fn save_paired_chat(&mut self, chat_id: i64) -> bool;

    /// Persist the bot's menu and report settings changed from the chat, and adopt them.
    ///
    /// A host with an editor open on them (the terminal's Settings draft) keeps the user's
    /// unsaved edits: the change reaches the draft only where it had not been edited.
    ///
    /// Returns:
    ///     `false` when the save failed; the configuration is then unchanged.
    fn save_bot_settings(&mut self, bot: moon_core::config::telegram_menu::BotSettings) -> bool;

    /// Switch the Mini App on or off from the chat, saved and applied.
    ///
    /// Returns:
    ///     `None` from a host whose Mini App is switched elsewhere — the station, by its
    ///     administrator in the terminal's Settings; `Some(false)` when the save failed.
    fn save_mini_app(&mut self, on: bool) -> Option<bool> {
        let _ = on;
        None
    }

    /// Persist an empty pairing — no chats, no owner, no grants — and adopt it.
    ///
    /// Returns:
    ///     `false` when the save failed; the configuration is then unchanged.
    fn save_cleared_pairing(&mut self) -> bool;

    /// Whether Panic Sell is armed for `(core, market)`, a fresh local toggle included.
    fn is_panic_armed(&self, core: CoreId, market: &str) -> bool;

    /// Toggle Panic Sell for a market.
    ///
    /// Returns:
    ///     Whether the command was accepted, not the resulting armed state.
    fn toggle_panic_sell(&mut self, core: CoreId, market: String) -> bool;

    /// Hold `core`'s `market` — its trades and its order book — for a Mini App chart, for `lease`
    /// from now. Every chart poll renews it; a chart that stops polling lets it go when it runs
    /// out, and nothing then stays subscribed for it.
    ///
    /// By default the station's way: the tape recorder's lease on the pair, which selects its
    /// trades and subscribes its book on the pair's donor (`tape_recorder::watch_market`). The
    /// terminal holds it through its own charts' market and book subscriptions instead.
    fn watch_chart_market(&mut self, core: CoreId, market: &str, lease: std::time::Duration) {
        let Ok(address) = self.session().market_source().replay_address(core) else {
            return;
        };
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        moon_core::market::tape_recorder::watch_market(
            &address.exchange_key,
            market,
            moon_core::util::now_unix_ms_i64().saturating_add(lease_ms),
        );
    }

    /// The candle cache a Mini App chart's venue top-up stores into, for a host whose market
    /// source keeps none: the station, whose `klines.sqlite` is opened lazily and shared with its
    /// AI tool `market_candles`. `None` (the default, the terminal): the market source's own
    /// cache is used, or there is none.
    fn candle_cache(&self) -> Option<CandleCacheOpener> {
        None
    }

    /// Queue a core for the host's reconnect path; the queue is drained by the host.
    fn request_reconnect(&mut self, core: CoreId);

    /// The manual-trading stop desk a Mini App chart order queues its stop on.
    ///
    /// ONE desk per core: a desk binds a queued stop to the next new bare order of that side on
    /// the market, and two desks over one core could each bind the other's order. The terminal
    /// hands its own (the desktop chart's), the station the bot's
    /// ([`TelegramState::stop_desk`]).
    fn stop_desk(&mut self) -> moon_app::manual_trading::StopDesk<'_>;

    /// Tick [`Self::stop_desk`] on the bot's owner tick: bind queued stops to their orders, pin
    /// them at the fill.
    ///
    /// A host that already ticks that desk itself — the terminal, on its coordination tick —
    /// overrides this with nothing, so each desk is ticked by its owner alone.
    fn tick_stop_desk(&mut self) {
        self.stop_desk().tick();
    }

    /// Run `job` off the owner thread and apply its [`Finish`] back on it.
    ///
    /// Every `Finish` must be applied while this state lives: it clears the busy flag its read
    /// set, and a dropped one leaves that read `Busy` for good. A host may drop it only together
    /// with the state itself.
    fn spawn(&mut self, job: Job);

    /// Tell the host its Telegram state changed, so whatever shows it redraws.
    fn repaint(&mut self);

    /// Answer the station's status through `reply` (the chat's "Status"): the station reads it on
    /// its loop with the latest completed background release result ([`crate::station_status_reply`]).
    ///
    /// Args:
    ///     from_settings: Asked from the Settings section, so the answer leads back to it; from
    ///         the keyboard or `/status` it does not.
    ///
    /// Returns:
    ///     `false` from a host with no station behind its bot — the terminal —, which then
    ///     answers it as a request it cannot run.
    fn station_status(&mut self, reply: SyncSender<Response>, from_settings: bool) -> bool {
        let _ = (reply, from_settings);
        false
    }

    /// Ask the station's updater, which runs as root beside it, to install the latest release.
    /// The request names no version: the updater finds the release and checks it itself.
    ///
    /// Returns:
    ///     `None` from a host with no station — the terminal; `Err` with why the request could
    ///     not be filed.
    fn request_station_update(&mut self) -> Option<Result<(), crate::UpdateRefusal>> {
        None
    }

    /// Ask the server's root helper to install the server's Linux updates, against the state
    /// revision the chat was shown: the helper refuses it once that state moved on, and the
    /// chat hears of the refusal from the helper's journal.
    ///
    /// Returns:
    ///     `None` from a host with no station — the terminal; `Err` with why the request could
    ///     not be filed.
    fn request_linux_update(&mut self, revision: u64) -> Option<Result<(), crate::UpdateRefusal>> {
        let _ = revision;
        None
    }

    /// The station server's Linux packages as its helper last published them, for the owner
    /// chats' notices (`notify::linux`). Reads a file: the caller paces it.
    ///
    /// Returns:
    ///     `None` from a host with no station — the terminal — and before the helper published
    ///     anything.
    fn linux_state(&self) -> Option<moon_core::station_api::linux::LinuxUpdate> {
        None
    }
}
