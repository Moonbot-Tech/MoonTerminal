//! Owned facts at the click. No storage, configuration or window handles cross this boundary.

use crate::config::{Language, UiThemeMode, presets::PresetMode};

use super::{
    crash_text::Platform,
    freezes::Freeze,
    history::HistorySnapshot,
    link_drops::DropSnapshot,
    logs::LogRequest,
    runs::{CrashRecord, Incident, RunRecord},
};

/// Current tables and system metrics always describe the new run, even after a failure.
pub struct ReportInput {
    pub pressed_at: i64,
    pub offset_secs: Option<i32>,
    pub words: String,
    pub origin: Origin,
    pub cores: Vec<CoreFacts>,
    /// None means the table is closed. An open table can have unknown counts.
    pub table: Option<TableFacts>,
    pub charts: Vec<Chart>,
    pub system: SystemFacts,
    /// Observations for the reported run, not the subsequent launch.
    pub freezes: Vec<Freeze>,
    pub memory: Vec<MemorySample>,
    pub survived_panics: Vec<Incident>,
    /// The crash hook ran, but no readable heartbeat proves what happened afterwards.
    pub unknown_panics: Vec<Incident>,
    /// Most recent crash, independent of which incident opened the report.
    pub last_crash: Option<CrashFacts>,
    pub logs: LogRequest,
}

/// Automatic entries name the incident separately from the time of collection.
#[derive(Clone)]
pub enum Origin {
    /// A trade pane opened on a ticker, with no associated deal.
    Ticker,
    StatusBar,
    Hotkey {
        window: Option<Window>,
    },
    Deal {
        trade: Trade,
        display: DealDisplay,
    },
    OrderRow {
        order: Order,
        price: Option<f64>,
        state: Option<OrderState>,
    },
    TradeRow(Trade),
    CoreFault {
        uid: u64,
        reason: Option<String>,
    },
    /// The latest crash opened the report, or only the verdict survived.
    Crash {
        at: i64,
    },
    /// An unseen incident can have a newer, already acknowledged successor.
    AttachedCrash {
        at: i64,
        facts: Box<CrashFacts>,
    },
    Frozen {
        since: i64,
        run: Box<RunRecord>,
    },
}

impl Origin {
    /// The originating copy is fixed when the row or order line opens its menu.
    pub fn panel_copy(&self) -> Option<PanelCopy> {
        match self {
            Self::OrderRow { order, .. } => order.copy,
            Self::Deal { trade, .. } | Self::TradeRow(trade) => trade.order.copy,
            _ => None,
        }
    }
}

/// Only built-in layouts have public names.
#[derive(Clone, Copy)]
pub enum Layout {
    Classic,
    Arbitrage,
    Scalping,
    Autopilot,
    Personal,
}

/// Window captions are private. Only a trade window carries a market symbol.
#[derive(Clone)]
pub enum Window {
    Main { mode: PresetMode, layout: Layout },
    Orders { grouped: bool },
    Deal { coin: String },
    Report,
    Analytics,
    Strategies,
    Chart,
    Assets,
    Screener,
    ProfitMonitor,
    Panel,
    Trade,
    Other,
}

/// Orders use buy/sell, closed trades use long/short.
#[derive(Clone, Copy)]
pub enum Side {
    Buy,
    Sell,
    Long,
    Short,
}

/// Use [crate::feed::order_entry_filled] to detect an entry fill while the bid is
/// still live. A short's fill_pct does not measure execution of its entry leg.
#[derive(Clone, Copy)]
pub enum OrderState {
    PositionOpen,
    /// The entry fraction is independent of the worker's current phase.
    Entry {
        phase: &'static str,
        percent: f32,
    },
}

impl OrderState {
    /// The feed projects order_entry_filled into filled (also true for an exit
    /// without an entry). Only the entry leg contributes to fill_pct.
    pub fn from_row(row: &crate::feed::OrderRow) -> Option<Self> {
        let phase = match row.status.as_str() {
            "BuySet" => "BuySet",
            "BuyDone" => "BuyDone",
            "SellSet" => "SellSet",
            "SellAlmostDone" => "SellAlmostDone",
            "SellDone" => "SellDone",
            "SellCancel" => "SellCancel",
            "SellFail" => "SellFail",
            _ => return None,
        };
        let percent = row.fill_pct;
        if !(0.0..=100.0).contains(&percent) || (percent > 0.0 && !row.filled) {
            return None;
        }
        if phase == "SellSet" && percent == 0.0 && row.filled {
            return Some(Self::PositionOpen);
        }
        Some(Self::Entry { phase, percent })
    }
}

/// Whether the order is sent to the exchange.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OrderKind {
    All,
    Real,
    Emulated,
}

/// Who placed the order, independent of the execution mode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OrderSource {
    All,
    Auto,
    Manual,
}

/// Predicate responsible for hiding a row, without the user's mask or group.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Cores,
    Group,
    Kind(OrderKind),
    Coin,
    Strategy,
    Source(OrderSource),
    CurrentMarket,
}

/// A dock position is public. A saved block id or a user caption is not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelCopy {
    Orders(usize),
    Report(usize),
    Chart(usize),
}

/// Only public identifiers and prices are admitted. Order sizes have no representation.
#[derive(Clone, Default)]
pub struct Order {
    /// Exact pane market for a chart-line press, never the active sibling.
    pub chart_market: Option<String>,
    pub copy: Option<PanelCopy>,
    pub uid: u64,
    pub coin: Option<String>,
    pub task: Option<i64>,
    pub side: Option<Side>,
    pub strategy: Option<u64>,
}

/// Milliseconds on the core's own clock unless a measured offset establishes UTC.
#[derive(Clone)]
pub struct Trade {
    pub order: Order,
    /// Replication key, absent for legacy rows.
    pub newrecid: Option<i64>,
    /// Archive identity, never inferred from a local row or task number.
    pub report_uid: Option<i64>,
    pub opened: Option<i64>,
    pub closed: Option<i64>,
    pub offset_secs: Option<i32>,
}

/// Screen text and independently observed details of a failed load.
#[derive(Clone, Default)]
pub struct DealDisplay {
    /// Localized overlay for the private editor only. The file uses the Russian screen fact.
    pub local_screen: Option<String>,
    pub screen: Option<String>,
    pub failure: Option<String>,
    pub reason: Option<String>,
    pub candles: Option<String>,
    pub ticks: Option<String>,
}

/// An age is unknown until the feed supplies a timestamp.
#[derive(Default)]
pub enum Age {
    #[default]
    Unknown,
    Millis(i64),
}

/// The duration of a connection is independent of the last market tick.
pub enum Link {
    Ready,
    Silent,
    Connecting,
    Offline,
    Disabled,
}

/// The waiting list has no creation stamp, only a public market and order identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingOrder {
    pub uid: u64,
    pub coin: std::sync::Arc<str>,
}

/// Counts cover the whole queue, even when only a sample of names fits the report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub count: usize,
    pub emulator: usize,
    pub orders: Vec<WaitingOrder>,
}

/// Each snapshot belongs to the same core identity, regardless of sorting or filters.
#[derive(Default)]
pub struct CoreFacts {
    pub uid: u64,
    pub exchange: Option<String>,
    pub link: Option<Link>,
    pub since_ms: Option<i64>,
    pub ping_ms: Option<u64>,
    pub loss_percent: Option<u32>,
    pub market_age: Age,
    pub compact: Option<bool>,
    pub build: Option<String>,
    pub feed_on: Option<bool>,
    /// Non-finished orders attached to a market, excluding the waiting list.
    pub open: Option<usize>,
    pub emulator: Option<usize>,
    pub history: HistorySnapshot,
    pub drops: DropSnapshot,
}

/// Filter predicates, with only the presence of user-entered masks.
#[derive(Default)]
pub struct TableFacts {
    /// Set only when several group windows can contain the same public ordinal.
    pub in_press_window: Option<bool>,
    pub copy: Option<usize>,
    pub detached: Option<bool>,
    pub rows: Vec<TableRow>,
    pub all_cores: Option<bool>,
    pub own_group: Option<bool>,
    pub kind: Option<OrderKind>,
    pub coin_mask: Option<bool>,
    pub strategy_mask: Option<bool>,
    pub source: Option<OrderSource>,
    pub current_market: Option<bool>,
}

/// Counts after filtering, independent of scrolling and virtualization.
#[derive(Default)]
pub struct TableRow {
    /// Differences against confirmed terminal rows at the press, including equal-size swaps.
    pub only_panel: Vec<u64>,
    pub only_store: Vec<u64>,
    pub uid: u64,
    pub shown: Option<usize>,
    pub hidden: Option<usize>,
    pub hidden_by: Option<Filter>,
}

/// Only charts included in the exported picture.
pub struct Chart {
    /// Set only when several group windows can contain the same public ordinal.
    pub in_press_window: Option<bool>,
    pub copy: Option<usize>,
    pub core: u64,
    /// A later photograph must not be read as evidence from the original press.
    pub retaken_ms: Option<i64>,
    pub absent: Vec<u64>,
    pub coin: Option<String>,
    pub updated_ms: Option<i64>,
}

/// Observations that belong to specific windows, independent of order publication.
#[derive(Default)]
pub struct DisplayFacts {
    /// Original front chart, independent of later picture selection and retakes.
    pub chart_copy: Option<usize>,
    pub target: Option<u64>,
    pub chart_core: Option<u64>,
    pub status_window: Option<Window>,
    pub picked: Option<u64>,
    /// The observed table row is separate from the row that opened the menu.
    pub current_order: Option<CurrentOrder>,
    /// First panel uses ReportInput.table. Each mask can reject the same order.
    pub filters: Vec<(u64, Filter, usize)>,
    pub other_panels: Vec<PanelFacts>,
}

/// A task number can recur. A matching row is evidence for its current state only.
pub enum CurrentOrder {
    Completed,
    Missing,
    Present(OrderState),
}

/// A separate set of counts for each other open Orders panel.
pub struct PanelFacts {
    pub table: TableFacts,
    pub filters: Vec<(u64, Filter, usize)>,
}

/// Display geometry in pixels.
pub struct Screen {
    pub pixels: Option<(u32, u32)>,
    pub scale: Option<f32>,
    pub main: Option<bool>,
}

/// A measured working set, in MiB.
pub struct MemorySample {
    pub at: i64,
    pub rss_mb: u32,
}

/// A partial history cannot establish an exact number of crashes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrashCount {
    #[default]
    Unknown,
    Exact(usize),
    AtLeast(usize),
}

/// Missing metrics include platforms without a measurement and unwarmed samplers.
#[derive(Default)]
pub struct SystemFacts {
    pub build: Option<String>,
    pub release_base: Option<String>,
    pub moon_ui: Option<String>,
    pub uptime_ms: Option<i64>,
    pub os: Option<String>,
    pub threads: Option<usize>,
    pub ram_mb: Option<u64>,
    pub screens: Vec<Screen>,
    pub cpu_percent: Option<u32>,
    pub total_cpu_percent: Option<u32>,
    pub gpu_percent: Option<u32>,
    pub rss_mb: Option<u32>,
    pub fps: Option<u32>,
    pub windows: Vec<Window>,
    pub theme: Option<UiThemeMode>,
    pub language: Option<Language>,
    pub font_percent: Option<u32>,
    pub diagnostics: Option<bool>,
    pub crashes_in_day: CrashCount,
    pub omitted_freezes: usize,
}

/// A POSIX signal record alone cannot identify the operating system.
#[derive(Clone, Copy)]
pub enum PosixSystem {
    Linux,
    MacOs,
}

/// Native numbers need the writer's platform. A torn run file can leave the crash intact.
#[derive(Clone)]
pub struct CrashFacts {
    pub crash: CrashRecord,
    pub run: Option<RunRecord>,
    pub platform: Platform,
    pub posix_system: Option<PosixSystem>,
    pub main_thread: Option<bool>,
}

impl CrashFacts {
    /// A torn checkpoint can leave only an unrelated run beside the incident.
    pub(super) fn own_run(&self) -> Option<&RunRecord> {
        self.run.as_ref().filter(|r| r.id == self.crash.id)
    }
}

impl SystemFacts {
    /// A missing revision must never identify two builds as the same.
    pub(super) fn same_build(&self, run: &RunRecord) -> bool {
        self.build.as_ref() == Some(&run.build) && !matches!(run.build.trim(), "" | "?" | "unknown")
    }
}
