//! Strategy actions, edit lifecycle and schema models.

use super::WalletKind;
pub use moon_tape_model::schema::{SchemaField, SchemaFieldUi, SchemaSection};

/// Engine action accepted or rejected by the core through `Event::EngineAction`.
///
/// This is decoupled from moonproto so the UI formats the toast text itself.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineActionKind {
    /// A local failure for a command without its own engine action. Its target is a market
    /// or an order id, empty for a core-wide command.
    Command {
        key: &'static str,
        target: String,
    },
    /// One or more market entry cancellations dropped together for this core.
    CancelMarketBuys {
        markets: String,
    },
    CancelAllOrders,
    SetLeverage {
        market: String,
        leverage: i32,
    },
    SetHedgeMode {
        on: bool,
    },
    ChangePositionType {
        market: String,
    },
    ConvertDust,
    ConfirmRiskLimit {
        market: String,
    },
    SetMaMode {
        on: bool,
    },
    TransferAsset {
        asset: String,
        qty: f64,
        from: WalletKind,
        to: WalletKind,
    },
    ReloadOrderBook,
    /// The core's full strategy list was asked for and adopted in place of this client's
    /// (moonproto `request_snapshot`, MoonBot 7.72 L7 and later). The terminal does not send this
    /// request yet; the variant exists so the projection of moonproto's kinds stays total.
    RequestStrategiesSnapshot,
    /// A Moon Streamer request (moonproto `client.moon_streamer()`, MoonBot 7.73 N2 and later),
    /// sent from the Moon Streamer block of the core settings or by the periodic refresh. A refresh
    /// stays out of the toasts — see [`super::MoonStreamerAction::is_silent`].
    MoonStreamer(super::MoonStreamerAction),
    /// The Linux core's extreme RAM savings mode was saved (moonproto `set_extreme_memory_mode`,
    /// MoonBot 7.73 N7 and later); a changed mode restarts the core's service. The terminal does
    /// not need to receive the answer before the core restarts.
    ExtremeMemoryMode {
        on: bool,
    },
    /// A Compact core re-read its checked strategies' whitelists and loaded the markets it was
    /// missing (moonproto `markets().expand_compact()`, MoonBot 7.73 N8 and later). The terminal
    /// asks for it by itself when a confirmed whitelist gains a coin (`feed::live::compact_expand`).
    ExpandCompactMarkets {
        /// Markets the core added; `None` when the action failed.
        added: Option<u32>,
    },
    /// A quote-currency switch (moonproto `settings().set_spot_currency()`, MoonBot 7.73 N11) of a
    /// spot core or of a Binance futures core, sent from the header's market badge or by another
    /// client of the same core. An accepted switch closes the core's sessions and arrives as a
    /// market change on the connection, so a success here may never be seen at all.
    SpotCurrency {
        /// The quote currency asked for, as the core names it (`USDC`).
        currency: String,
    },
    /// This terminal's Hyperliquid deployer switch (moonproto `settings().switch_dex()`) failed:
    /// it could not leave, the core refused it in its log, or nothing came back in time. Only
    /// failures use it: an accepted switch closes the core's sessions, and the header's market
    /// badge shows the new deployer after the reconnect.
    DexSwitch {
        /// The deployer's wire name; empty for the main book.
        deployer: String,
    },
    /// This terminal's process restart request (moonproto `settings().request_core_restart()`,
    /// MoonBot 7.73 N10+) could not leave or was refused. Only failures use it: an acceptance is
    /// followed by the core leaving, and [`Self::CoreRestarted`] reports the return.
    CoreRestart,
    /// The core came back after the process restart this terminal asked for.
    CoreRestarted,
    /// A single-strategy deletion the user asked for never left for the core. Only failures use
    /// it: moonproto's delete is fire-and-forget, and a sent one shows as the row leaving. The
    /// Analytics purge's conditional delete does not use it: the purge reports its own failure.
    DeleteStrategy {
        /// The strategy's display name, or `strat <id>` when the core sent none.
        name: String,
        /// The feed's last guard refused it: the core had not confirmed the strategy stopped and
        /// unchecked (MoonBot 7.73 N12 deletes only a stopped strategy). The dialog checks the
        /// same thing, so this is a race with a start or a check on the core, and the user's
        /// remedy is to stop and uncheck it. `false` means the request could not be sent at
        /// all, or the core no longer lists the strategy, and `error_msg` carries why.
        stop_first: bool,
    },
    /// The core rejected this terminal's hide/restore of report deals (MoonBot 7.74 F6+): the
    /// report database changed after the deals were selected, and none of them changed. Only
    /// failures use it. Each one also moves `CoreData::report_rows_rejected`, on which every
    /// Report panel drops that core's selected rows and reads the report again; the toast only
    /// tells the user it happened.
    ReportRowsRejected,
    /// This terminal's move of one position's stop-loss (moonproto `orders().set_stop_loss()`,
    /// MoonBot 7.73 N11) was refused, or the core never confirmed it. Only failures use it: a
    /// confirmed move shows as the stop line standing at its new price. Each one also moves
    /// `CoreData::stop_moves_failed`, on which a chart stops previewing the line where it was
    /// dropped; the toast says why.
    MoveStopLoss {
        /// The order's market as the Orders table prints it.
        market: String,
        /// The absolute stop price that was asked for.
        price: f64,
        /// The core did not confirm in time, so whether the stop moved is not known. `false` is a
        /// refusal: the stop did not move.
        unknown: bool,
    },
    /// This terminal's arm (`arm: true`) or clear of trigger keys (moonproto `settings()
    /// .set_triggers_*` / `clear_triggers_*`, UI command 10) could not leave: the client could not
    /// resolve the coins to the core's market indexes (catalog not synchronized yet, a coin the
    /// core does not list) or the runtime refused it. Only failures use it: the core answers
    /// nothing to an accepted one.
    TriggerKeys {
        arm: bool,
        keys: Vec<u16>,
    },
}

impl EngineActionKind {
    /// Whether a result of this kind stays out of the toasts.
    ///
    /// Only a periodic request qualifies: its answers arrive every few seconds while a view is
    /// open, and the view shows what they brought. Everything the trader pressed is toasted.
    pub fn is_silent(&self) -> bool {
        match self {
            Self::MoonStreamer(action) => action.is_silent(),
            _ => false,
        }
    }
}

/// Result of an asynchronous Engine action on the core.
///
/// A result also arrives on disconnect with `success=false` and a disconnected error, preserving
/// the toast that reports the action was not delivered.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineActionResult {
    pub kind: EngineActionKind,
    pub success: bool,
    /// Exchange or core error code; `0` means no error.
    pub error_code: i32,
    /// Error text, empty on success.
    pub error_msg: String,
}

impl EngineActionResult {
    /// A missing reply cannot tell us whether the command ran.
    pub fn reply_missing(&self) -> bool {
        !self.success
            && self.error_code == 0
            && match self.kind {
                EngineActionKind::DexSwitch { .. } => self.error_msg == "timed out",
                _ => matches!(
                    self.error_msg.as_str(),
                    "pending Engine API action timed out"
                        | "pending Engine API action receiver closed before response"
                        | "State request expired or core session changed"
                ),
            }
    }

    /// A failure for an action that never reached the core, so its toast still reports it.
    ///
    /// Args:
    ///     kind: The action that was not sent.
    ///     reason: Why, as the log states it.
    pub fn not_sent(kind: EngineActionKind, reason: String) -> Self {
        Self {
            kind,
            success: false,
            error_code: 0,
            error_msg: reason,
        }
    }
}

/// Feed decision for a single running strategy. Submission still needs a runtime echo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyDisable {
    /// Only a new uncheck needs a checkbox acknowledgement.
    Submitted { unchecked: bool },
    /// The retained catalogue has yet to be refreshed on this connection.
    AwaitingSnapshot,
    /// Removing the last active ID would require the core-wide Stop action.
    LastActive,
    /// The selection is pending, changed, or would affect other strategies.
    Conflict,
}

/// One core strategy for the Strategies window, decoupled from moonproto.
#[derive(Debug, Clone)]
pub struct StrategyRow {
    pub id: u64,
    /// Strategy name from `StrategyName`, or a fallback.
    pub name: String,
    /// Human-readable strategy type or kind.
    pub kind: String,
    /// Kind ordinal used to associate the strategy with its schema sections and fields.
    pub kind_ordinal: u8,
    /// Folder placement preserved verbatim from `StrategySnapshot::path` for the UI to parse.
    pub folder_path: String,
    /// Whether the strategy checkbox is checked; this selection does not prove it is running.
    pub checked: bool,
    /// UTC revision timestamp carried even when the core omits the textual LastEditDate.
    pub last_edit_ms: i64,
    /// Last execution state confirmed by this connection, independent of the checkbox.
    pub active: Option<bool>,
    pub is_short: bool,
    /// Strategy field values as name-to-formatted-string pairs that populate editable controls.
    pub fields: Vec<(String, String)>,
}

impl moon_strategy_ops::plan::PlacedRow for StrategyRow {
    /// Use the original strategy ID for placement anchors.
    fn id(&self) -> u64 {
        self.id
    }

    /// Keep the core spelling until the planner applies its path rules.
    fn path(&self) -> &str {
        &self.folder_path
    }

    /// Keep the name already resolved by the feed.
    fn name(&self) -> &str {
        &self.name
    }
}

impl moon_strategy_ops::plan::CopyRow for StrategyRow {
    /// Forward the row's strategy kind.
    fn kind_ordinal(&self) -> u8 {
        self.kind_ordinal
    }

    /// Keep the original display kind in clipboard data.
    fn kind_name(&self) -> &str {
        &self.kind
    }

    /// Copy the field text that the feed already formatted for this row.
    fn fields(&self) -> &[(String, String)] {
        &self.fields
    }
}

impl StrategyRow {
    /// Bind a deferred deletion to the row the user saw.
    pub fn delete_target(&self) -> moon_strategy_ops::ops::delete::DeleteTarget {
        moon_strategy_ops::ops::delete::DeleteTarget {
            id: self.id,
            name: self.name.clone(),
            folder_path: self.folder_path.clone(),
            last_edit_ms: self.last_edit_ms,
        }
    }

    /// Acknowledged checkbox changes leave the saved strategy revision alone.
    pub fn matches_delete_target(
        &self,
        target: &moon_strategy_ops::ops::delete::DeleteTarget,
    ) -> bool {
        self.id == target.id
            && self.name == target.name
            && self.folder_path == target.folder_path
            && self.last_edit_ms == target.last_edit_ms
    }

    /// A selected or still-running strategy cannot be removed from the tree.
    pub fn blocks_deletion(&self) -> bool {
        self.checked || self.active != Some(false)
    }
}

/// Per-row result of a paste, in the order in which the user requested the copies.
#[derive(Debug, PartialEq, Eq)]
pub enum CreatedStrategy {
    Confirmed(u64),
    /// Fields missing at conversion or adjusted by the core. Empty on outright refusal.
    Unverified(Vec<String>),
}

/// Phase of a strategy edit that has not yet reached a terminal outcome.
///
/// Pollable from `strategy_edits()`, unlike a resolution: moonproto keeps a `Pending`/`TimedOut`
/// edit in its map until something else happens to it, so [`StrategyEditSnapshot::open`] can
/// always be rebuilt from scratch and a dropped publish cannot strand a phantom pending marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyEditPhase {
    Pending,
    TimedOut,
}

/// Terminal outcome of a strategy edit, reached once and never revisited.
///
/// A separate enum from [`StrategyEditPhase`] rather than one five-arm enum: folding `Confirmed`
/// in there would let `open` hold a row claiming that phase, and that state does not exist —
/// moonproto removes an edit from its map in the same step that resolves it, so a resolution is a
/// one-time fact carried by an event, never a phase a row sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyEditResult {
    Confirmed,
    Adjusted,
    Superseded,
}

/// One strategy edit still awaiting a terminal outcome, with desired values formatted for UI consumers.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyEditRow {
    pub id: u64,
    pub phase: StrategyEditPhase,
    pub submitted_at_ms: i64,
    /// Desired field values formatted through the same `fmt_field` [`StrategyRow::fields`] uses,
    /// so a pending value is string-comparable with a confirmed one. `moon-core` cannot localize
    /// (`rust_i18n::i18n!` is declared in `moon-ui-gpui`), and `moon-ui-gpui` never sees a raw
    /// `StrategySnapshot`, so the desired values must leave this crate already formatted.
    pub fields: Vec<(String, String)>,
}

/// How many adjusted fields a log line or a banner names before it ends with `+N`.
pub const STRATEGY_ADJUSTMENT_PREVIEW: usize = 3;

/// One place the core kept a different value from the snapshot this terminal sent.
///
/// `name` is the schema field, or `checked` / `path` / `kind` when that part of the snapshot
/// differs. `sent` and `saved` are already formatted for display; this crate does not localize,
/// so the UI wraps them with `t!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyFieldChange {
    pub name: String,
    pub sent: String,
    pub saved: String,
}

/// One resolved strategy edit plus, for [`StrategyEditResult::Adjusted`], the fields that differ.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyEditResolution {
    pub id: u64,
    pub result: StrategyEditResult,
    /// Exact submitted revision and immutable event payload; later edits cannot rewrite this result.
    pub sent_revision: (i32, u64),
    pub actual: std::sync::Arc<moonproto::StrategySnapshot>,
    /// Empty unless `result` is [`StrategyEditResult::Adjusted`].
    pub changes: Vec<StrategyFieldChange>,
}

/// One resolved strategy edit: the core's final verdict on a submission this terminal made.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyEditNote {
    /// Generated PER CORE, meaningful only within the `CoreData` that produced it. A consumer
    /// carrying one scalar cursor across cores would suppress another core's lower-sequence notes.
    pub seq: u64,
    pub id: u64,
    pub result: StrategyEditResult,
    pub at_ms: i64,
    /// Correlates an automation receipt with this resolution instead of matching only the strategy ID.
    pub sent_revision: (i32, u64),
    pub actual: std::sync::Arc<moonproto::StrategySnapshot>,
    /// Empty unless `result` is [`StrategyEditResult::Adjusted`]. The UI formats a bounded prefix
    /// of this list; the full list stays here so `+N` counts what was actually different.
    pub changes: Vec<StrategyFieldChange>,
}

/// Strategy-edit state published on its own cadence, faster than the heavy [`StrategyRow`]
/// rebuild, so a button press gets feedback before a user concludes it did nothing.
///
/// `open` is a FULL REPLACE and `resolved` is a batch, travelling in the SAME message: a dropped
/// `open` message costs nothing because the next one is self-healing, but `open` and `resolved`
/// must apply atomically, or a poller observing between them sees either an edit still pending
/// after its own resolution, or a resolution for a row that no longer exists.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyEditSnapshot {
    /// Absence means resolved: a strategy id with no row here has no open edit.
    pub open: Vec<StrategyEditRow>,
    pub resolved: Vec<StrategyEditResolution>,
}

/// Cap on resolved strategy-edit notes retained per core.
pub const STRATEGY_EDIT_NOTE_CAP: usize = 64;

/// How long a resolved note outlives [`STRATEGY_EDIT_NOTE_CAP`], in milliseconds.
///
/// Long enough for any poller to read it after the pass that applied it. The ring is trimmed
/// back to its cap by the first resolution message after that, not by a timer, so a large batch
/// stays until the core resolves another edit — bounded by one batch.
pub const STRATEGY_EDIT_NOTE_KEEP_MS: i64 = 10_000;

/// State already visible at dispatch. The core can merge consecutive edits into one echo.
#[derive(Debug, Clone, Copy)]
pub struct StrategyEditCursor {
    pub(crate) id: u64,
    pub(crate) incarnation: u64,
    pub(crate) since: u64,
    pub(crate) previous_timeout: Option<i64>,
}

/// Evidence for a submitted strategy edit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StrategyEditOutcome<'a> {
    Resolved(&'a StrategyEditNote),
    /// The open row timed out. A late echo can still resolve it.
    TimedOut,
    Pending,
    /// The core process changed before a verdict was observed.
    Interrupted,
}

/// Schema for one strategy kind and its sections.
#[derive(Debug, Clone)]
pub struct SchemaKind {
    pub ordinal: u8,
    /// Kind name from the core schema, except that an internal-only kind uses the shared `Unknown`
    /// label. Consumed by strategy creation and kind/filter UI.
    pub name: String,
    pub sections: Vec<SchemaSection>,
}

/// One strategy and the schema and in-flight settings of its own core.
#[derive(Clone, Copy)]
pub struct StrategySource<'a> {
    pub row: &'a StrategyRow,
    pub kind: &'a SchemaKind,
    pub edit: Option<&'a StrategyEditRow>,
}

impl<'a> StrategySource<'a> {
    pub fn field(&self, name: &str) -> Option<&'a SchemaField> {
        self.kind
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|f| f.name == name)
    }

    /// The selected edit wins over the stored text. The server omits fields at their defaults.
    pub fn field_text(&self, field: &'a SchemaField) -> (&'a str, bool) {
        let find = |(name, _): &&(String, String)| name == &field.name;
        match self
            .edit
            .and_then(|edit| edit.fields.iter().rfind(find))
            .or_else(|| self.row.fields.iter().rfind(find))
        {
            Some((_, text)) => (text, false),
            None => (field.default.as_deref().unwrap_or_default(), true),
        }
    }

    pub fn text(&self, name: &str) -> Option<&'a str> {
        Some(self.field_text(self.field(name)?).0)
    }
}

/// Complete schema for all core strategy kinds, sent when the schema revision changes.
#[derive(Debug, Clone, Default)]
pub struct StrategySchemaModel {
    pub kinds: Vec<SchemaKind>,
}
