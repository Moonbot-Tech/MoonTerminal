//! Owned facts at the click. No storage, configuration or window handles cross this boundary.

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
    pub last_crash: Option<CrashFacts>,
    pub logs: LogRequest,
}

/// Automatic entries name the incident separately from the time of collection.
pub enum Origin {
    StatusBar,
    Hotkey {
        window: Option<String>,
    },
    Deal {
        trade: Trade,
        display: DealDisplay,
    },
    OrderRow {
        order: Order,
        price: Option<String>,
        state: Option<String>,
    },
    TradeRow(Trade),
    CoreFault {
        uid: u64,
        reason: Option<String>,
        last_line_ms: Option<i64>,
    },
    Crash {
        at: i64,
    },
    Frozen {
        since: i64,
        run: Box<RunRecord>,
    },
}

/// Only public identifiers and prices are admitted. Order sizes have no representation.
#[derive(Default)]
pub struct Order {
    pub uid: u64,
    pub coin: Option<String>,
    pub task: Option<i64>,
    pub side: Option<String>,
    pub strategy: Option<u64>,
}

/// Trade times in UTC milliseconds with the measured core clock difference, if any.
pub struct Trade {
    pub order: Order,
    pub opened: Option<i64>,
    pub closed: Option<i64>,
    pub offset_secs: Option<i32>,
}

/// Screen text and independently observed details of a failed load.
#[derive(Default)]
pub struct DealDisplay {
    pub screen: Option<String>,
    pub failure: Option<String>,
    pub reason: Option<String>,
    pub candles: Option<String>,
    pub ticks: Option<String>,
    pub exchange_ticks: Option<String>,
}

/// A missing timestamp may mean the observer has positively seen no data.
#[derive(Default)]
pub enum Age {
    #[default]
    Unknown,
    Never,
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

/// Queue observation supplied only when the feed exposes it.
pub struct WaitingOrder {
    pub uid: u64,
    pub coin: String,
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
    pub order_age: Age,
    pub open: Option<usize>,
    pub emulator: Option<usize>,
    pub waiting: Option<Vec<WaitingOrder>>,
    pub history: HistorySnapshot,
    pub drops: DropSnapshot,
}

/// Filter predicates, with only the presence of user-entered masks.
#[derive(Default)]
pub struct TableFacts {
    pub detached: Option<bool>,
    pub rows: Vec<TableRow>,
    pub all_cores: Option<bool>,
    pub own_group: Option<bool>,
    pub kind: Option<String>,
    pub coin_mask: Option<bool>,
    pub strategy_mask: Option<bool>,
    pub source: Option<String>,
    pub current_market: Option<bool>,
}

/// Counts after filtering, independent of scrolling and virtualization.
#[derive(Default)]
pub struct TableRow {
    pub uid: u64,
    pub shown: Option<usize>,
    pub hidden: Option<usize>,
    pub hidden_by: Option<String>,
    pub changed_ms: Option<i64>,
}

/// Only charts included in the exported picture.
pub struct Chart {
    pub coin: Option<String>,
    pub updated_ms: Option<i64>,
}

/// Display geometry in pixels.
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub scale: Option<f32>,
    pub main: Option<bool>,
}

/// A measured working set, in MiB.
pub struct MemorySample {
    pub at: i64,
    pub rss_mb: u32,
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
    pub windows: Vec<String>,
    pub theme: Option<String>,
    pub language: Option<String>,
    pub font_percent: Option<u32>,
    pub diagnostics: Option<bool>,
    pub crashes_in_day: Option<usize>,
}

/// Native numbers need the writer's platform. A torn run file can leave the crash intact.
pub struct CrashFacts {
    pub crash: CrashRecord,
    pub run: Option<RunRecord>,
    pub platform: Platform,
    pub main_thread: Option<bool>,
}
