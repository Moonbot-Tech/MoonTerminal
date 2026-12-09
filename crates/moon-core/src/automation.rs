//! Typed, guarded automation bridge over the existing per-core ActiveLib connection.
//!
//! The public API returns protocol values rather than formatted UI strings. Writes enter the
//! normal feed queue and validate their preview again there, immediately before submission.

pub mod candles;
pub mod ids;
pub mod journal;
mod origin;
pub use origin::ConnectionOrigin;
mod read;
pub mod report_chart;
pub mod reports;
pub(crate) mod settings;
mod strategies;
pub mod strategy_history;

use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::feed::live::wire::StrategyWire;
use crate::feed::{ConnStatus, CoreCmd};
use crate::session::{CoreId, SessionManager};
use crate::station_api::mcp::Scope;

pub use moonproto::{OrderActionTicket, ReportChartTicket, StrategyHistoryTicket};

/// Names used to discover documentation tabs without projecting strategy values.
pub struct StrategyFieldNames {
    pub kind: u8,
    pub saved: Vec<String>,
    /// Unknown when the current snapshot has no schema for this kind.
    pub visible: Option<Vec<String>>,
}

/// Explicit semantic actions. No shell, arbitrary command ID, or raw MoonProto packet is accepted.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Admit the edits together or refuse before dispatch. The core resolves each sent strategy separately.
    StrategyEdit {
        /// 1..=500 distinct strategies; one strategy is a list of one.
        #[schemars(length(min = 1, max = 500))]
        edits: Vec<StrategyFieldEdit>,
        /// Asks the core to refresh standing orders of the edited strategies. One flag for the
        /// whole submission, as the core takes it.
        #[serde(default)]
        apply_to_orders: bool,
    },
    StrategyCreate {
        strategy_kind: u8,
        name: String,
        path: String,
        fields: BTreeMap<String, Value>,
    },
    StrategyDelete {
        #[serde(with = "ids")]
        #[schemars(with = "String")]
        id: u64,
    },
    Trading {
        running: bool,
    },
    Autodetect {
        enabled: bool,
    },
    SettingsPatch {
        fields: BTreeMap<String, Value>,
    },
    /// Amount is denominated in the core account balance currency; it is not base-coin quantity or margin.
    OrderPlace {
        market: String,
        short: bool,
        price: f64,
        balance_amount: f64,
        #[serde(default, with = "ids::optional")]
        #[schemars(with = "Option<String>")]
        strategy_id: Option<u64>,
        use_market_stop: bool,
        planned_sell_price: Option<f64>,
    },
    OrderCancel {
        #[serde(with = "ids")]
        #[schemars(with = "String")]
        uid: u64,
    },
    OrderMove {
        #[serde(with = "ids")]
        #[schemars(with = "String")]
        uid: u64,
        price: f64,
    },
    PositionClose {
        market: String,
        /// Cancel current market orders and use aggressive closing limits, not guaranteed market fills.
        aggressive_limit: bool,
    },
    PanicSell {
        #[serde(with = "ids")]
        #[schemars(with = "String")]
        uid: u64,
        enabled: bool,
    },
    Leverage {
        market: String,
        leverage: i32,
    },
    HedgeMode {
        enabled: bool,
    },
    /// Start/restart the market runtime, leave passive mode and start checked strategies; may trade.
    RuntimeRestart,
}

/// Whether the core reports an exchange code, so the feed can mint it a connection proof. A core
/// that does not never gets one; a station deletion there keeps the retained-snapshot guard
/// (`strategies::require_deletable`) it always had instead of waiting for a runtime proof forever.
pub(crate) fn reports_venue(client: &moonproto::MoonClient) -> bool {
    client
        .snapshot()
        .is_some_and(|snap| snap.server_info().exchange_code.is_some())
}

/// A core-held research read the station asks of a core, gated on the core's build
/// ([`SessionManager::automation_core_read_unsupported`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreRead {
    /// A closed trade's saved chart (`report_chart`, MoonBot 7.73 N12, not on a Compact core).
    ReportChart,
    /// A strategy's saved edit history (`strategy_edit_history`, MoonBot 7.73 N11).
    StrategyHistory,
}

/// Refusal for per-venue trading on a core the feed holds no connection proof for.
const UNBOUND_TRADING: &str = "core connection not confirmed for trading: the core has not reported its exchange or is re-identifying; check core_status and preview again";

impl Action {
    /// Whether this action trades on the core's venue, so a preview must be bound to the exact
    /// connection, process and market it ran on (`ConnectionOrigin`). Orders, positions and the
    /// per-venue account switches are; strategy edits, the engine switches, settings and a runtime
    /// restart are not, and keep working on a core that reports no exchange code.
    pub fn needs_connection_origin(&self) -> bool {
        matches!(
            self,
            Self::OrderPlace { .. }
                | Self::OrderCancel { .. }
                | Self::OrderMove { .. }
                | Self::PositionClose { .. }
                | Self::PanicSell { .. }
                | Self::Leverage { .. }
                | Self::HedgeMode { .. }
        )
    }
}

/// One strategy's part of an [`Action::StrategyEdit`]: the fields to set and, optionally, its
/// enabled flag and folder. Fields left out keep their values.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrategyFieldEdit {
    #[serde(with = "ids")]
    #[schemars(with = "String")]
    pub id: u64,
    #[serde(default)]
    pub fields: BTreeMap<String, Value>,
    pub checked: Option<bool>,
    pub path: Option<String>,
}

impl Action {
    /// The same typed action drives both validation and the MCP input schema.
    ///
    /// Nested types are inlined: the schema is embedded as one property of a tool's input
    /// schema, where a `$ref` to this root's `$defs` would point at nothing and the Station's
    /// tool catalog would fail to compile.
    pub fn schema() -> Value {
        let schema = schemars::generate::SchemaSettings::default()
            .with(|settings| settings.inline_subschemas = true)
            .into_generator()
            .into_root_schema_for::<Action>();
        serde_json::to_value(schema).expect("JSON schema is serializable")
    }
    /// Required capability is derived from the typed action, never from an AI-supplied scope.
    pub fn scope(&self) -> Scope {
        match self {
            Self::StrategyEdit { .. }
            | Self::StrategyCreate { .. }
            | Self::StrategyDelete { .. } => Scope::Strategies,
            Self::Autodetect { .. } | Self::SettingsPatch { .. } => Scope::Settings,
            _ => Scope::Trading,
        }
    }

    /// The action's stable name in the change journal; [`journal::summarize`] says what it changed.
    pub fn name(&self) -> &'static str {
        match self {
            Self::StrategyEdit { .. } => "strategy_edit",
            Self::StrategyCreate { .. } => "strategy_create",
            Self::StrategyDelete { .. } => "strategy_delete",
            Self::Trading { .. } => "trading",
            Self::Autodetect { .. } => "autodetect",
            Self::OrderPlace { .. } => "order_place",
            Self::OrderCancel { .. } => "order_cancel",
            Self::OrderMove { .. } => "order_move",
            Self::PositionClose { .. } => "position_close",
            Self::PanicSell { .. } => "panic_sell",
            Self::Leverage { .. } => "leverage",
            Self::HedgeMode { .. } => "hedge_mode",
            Self::RuntimeRestart => "runtime_restart",
            Self::SettingsPatch { .. } => "settings_patch",
        }
    }
}

/// A revocation check supplied by the authenticated transport, evaluated on the feed thread.
#[derive(Clone)]
pub struct Authorization(pub Arc<dyn Fn() -> bool + Send + Sync>);

impl std::fmt::Debug for Authorization {
    /// Debug logs must never include captured credentials.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Authorization")
    }
}

/// One authorized preview plus its reply channel; cloneable because CoreCmd is cloneable.
#[derive(Clone, Debug)]
pub struct Submission {
    /// The connection the preview was taken on, when the feed holds a proof for this core.
    /// `None` only for a core that has none (it reports no exchange code, or its identity is
    /// unconfirmed): such a submission may carry no per-venue trading action
    /// ([`Action::needs_connection_origin`]).
    pub origin: Option<ConnectionOrigin>,
    pub action: Action,
    pub expected: Value,
    pub expires: Instant,
    pub authorization: Authorization,
    pub reply: mpsc::SyncSender<std::result::Result<Receipt, String>>,
}

/// A feed receipt can carry a nonblocking runtime admission ticket without waiting on the feed.
#[derive(Debug)]
pub struct Receipt {
    pub value: Value,
    pub admission: Option<moonproto::OrderActionTicket>,
    /// The strategy revisions a strategy edit or create sent, which the core's resolutions are
    /// matched against. Kept out of `value`: the client never needs them, and a batch would
    /// carry hundreds.
    pub sent: Vec<SentRevision>,
}

impl From<Value> for Receipt {
    /// Most semantic actions report queue admission immediately and have no runtime ticket.
    fn from(value: Value) -> Self {
        Self {
            value,
            admission: None,
            sent: Vec::new(),
        }
    }
}

/// A core value cut to 120 characters, never inside a UTF-8 sequence: a coin list the core
/// adjusted is kilobytes, and fifty adjusted strategies would otherwise fill an operation result.
fn clip(text: &str) -> String {
    match text.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// One strategy revision a submission sent: the identity a resolution must carry to be its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SentRevision {
    pub id: u64,
    pub version: i32,
    pub last_date: u64,
}

impl Submission {
    /// Check time and current grant just before touching the live client's command queue.
    ///
    /// A bound submission must still meet the connection it was previewed on: a reconnect, a
    /// restart or a market switch since the preview refuses it. An unbound one is admitted only
    /// for actions that are not per-venue trading.
    pub(crate) fn admitted(&self, client: &moonproto::MoonClient) -> Result<()> {
        match &self.origin {
            Some(origin) => ensure!(
                origin.current(client),
                "core connection or market changed since preview"
            ),
            None => ensure!(!self.action.needs_connection_origin(), "{UNBOUND_TRADING}"),
        }
        ensure!(Instant::now() < self.expires, "preview expired");
        ensure!((self.authorization.0)(), "authorization expired or revoked");
        Ok(())
    }
}

impl SessionManager {
    /// Exact schema and dynamic picklists of this core, not its market-data provider, optionally
    /// narrowed to one exact field or a lexical field-name prefix.
    pub fn automation_schema_selected(
        &self,
        core: CoreId,
        kind: Option<u8>,
        field: Option<&str>,
        prefix: Option<&str>,
        offset: usize,
    ) -> Result<Value> {
        let client = self.automation_client(core)?;
        strategies::schema_selected(&client, kind, field, prefix, offset)
    }

    /// Selected values and schema status use one snapshot without exposing the live client.
    pub fn automation_strategy_read(
        &self,
        core: CoreId,
        id: u64,
        fields: &[String],
    ) -> Result<Value> {
        let client = self.automation_client(core)?;
        strategies::read_selected(
            &client,
            id,
            fields,
            self.store()
                .core(core)
                .and_then(|c| c.strategy_runtime_origin.as_ref()),
        )
    }

    /// Read saved keys and the kind-visible schema in the same authorized strategy snapshot.
    pub fn automation_strategy_field_names(
        &self,
        core: CoreId,
        id: u64,
    ) -> Result<StrategyFieldNames> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("no live snapshot")?;
        let strategy = snapshot.strategy_snapshots().find(|row| row.strategy_id == id)
            .context("strategy not found in the current snapshot; refresh strategy_list on the same core before selecting an id")?;
        let kind = strategy.kind();
        let visible = snapshot
            .strats()
            .strategy_schema()
            .filter(|schema| {
                schema
                    .kinds
                    .iter()
                    .any(|entry| entry.ordinal() == kind.ordinal())
            })
            .map(|schema| {
                schema
                    .fields
                    .iter()
                    .filter(|field| field.visible_for_strategy_kind(kind))
                    .map(|field| field.name.clone())
                    .collect()
            });
        Ok(StrategyFieldNames {
            kind: kind.ordinal(),
            saved: strategy
                .fields
                .iter()
                .map(|(name, _)| name.to_string())
                .collect(),
            visible,
        })
    }

    /// Core-authoritative strategy values and any outstanding local edit are separately labelled.
    pub fn automation_strategies(
        &self,
        core: CoreId,
        id: Option<u64>,
        offset: usize,
    ) -> Result<Value> {
        let client = self.automation_client(core)?;
        strategies::read(
            &client,
            id,
            offset,
            self.store()
                .core(core)
                .and_then(|c| c.strategy_runtime_origin.as_ref()),
        )
    }

    /// Why this core may not be asked for a core-held research read now, as the status word a
    /// station answer carries; `None` when it may.
    ///
    /// The terminal's own gates decide (`saved_chart::askable` for a saved chart, Compact
    /// included; `saved_chart::build_askable` with `strategy_history_supported` for the edit
    /// history), on the build the store holds, which a restart withholds until MoonProto confirms
    /// the new process. An older core stays silent on either request, so asking it would only
    /// wait out moonproto's pending window.
    ///
    /// `None` for a core that is not Ready as well: the store drops the build when a core leaves
    /// Ready, and such a core is refused as not connected by the request itself, never answered
    /// with a build status.
    pub fn automation_core_read_unsupported(
        &self,
        core: CoreId,
        read: CoreRead,
    ) -> Option<&'static str> {
        use crate::market::trade_replay::saved_chart::{SavedChartSkip, askable, build_askable};
        let compact = self.automation_compact(core) == Some(true);
        let data = self
            .store()
            .core(core)
            .filter(|data| data.status == ConnStatus::Ready)?;
        let (version, suffix) = (data.server_version, data.server_version_suffix.as_deref());
        let verdict = match read {
            CoreRead::ReportChart => askable(version, suffix, compact),
            CoreRead::StrategyHistory => {
                build_askable(version, suffix, crate::feed::strategy_history_supported)
            }
        };
        verdict.err().map(|skip| match skip {
            SavedChartSkip::VersionUnknown => "build_unknown",
            SavedChartSkip::OldBuild => "unsupported_build",
            SavedChartSkip::Compact => "compact_core",
            // Not returned by the build gates; the Ready check above already let such a core
            // through to the request's own refusal.
            SavedChartSkip::NotConnected | SavedChartSkip::NoClient => "core_unavailable",
        })
    }

    /// Request exactly the selected part of a saved report chart from the connected core.
    pub fn automation_report_chart(
        &self,
        core: CoreId,
        report_uid: i64,
        sections: moonproto::ReportChartSections,
    ) -> Result<ReportChartTicket> {
        Ok(self
            .automation_client(core)?
            .reports()
            .request_chart(report_uid, sections)?)
    }

    /// Fetch the core's own saved edits, including those made while Station was offline.
    pub fn automation_strategy_history(
        &self,
        core: CoreId,
        sid: u64,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<StrategyHistoryTicket> {
        Ok(self.automation_client(core)?.strategies().request_history(
            sid,
            moonproto::MoonTime::from_unix_millis(from_ms),
            moonproto::MoonTime::from_unix_millis(to_ms),
        )?)
    }

    /// The core's verdict on one strategy revision this client sent.
    ///
    /// Matched to the exact submitted revision, never to the strategy ID alone, so a later edit
    /// of the same strategy cannot pass for this one's result. An adjusted strategy names the
    /// fields the core kept differently, not its whole saved snapshot: a batch of hundreds would
    /// otherwise answer with megabytes.
    ///
    /// Args:
    ///     core: Core the revision was sent to.
    ///     sent: The revision as [`SentRevision`] recorded it at submission.
    ///
    /// Returns:
    ///     `{status, kept_by_core?}` — up to 16 `{field, sent, saved}` with long values clipped —
    ///     or `None` while no resolution of that revision is retained.
    pub fn automation_strategy_resolution(
        &self,
        core: CoreId,
        sent: &SentRevision,
    ) -> Option<Value> {
        let data = self.store().core(core)?;
        let note = data.strategy_edit_notes_since(0).find(|note| {
            note.id == sent.id && note.sent_revision == (sent.version, sent.last_date)
        })?;
        let status = match note.result {
            crate::feed::StrategyEditResult::Confirmed => "confirmed",
            crate::feed::StrategyEditResult::Adjusted => "adjusted",
            crate::feed::StrategyEditResult::Superseded => "superseded",
        };
        let mut resolution = json!({"status": status});
        if !note.changes.is_empty() {
            resolution["kept_by_core"] = note
                .changes
                .iter()
                .take(16)
                .map(|change| {
                    json!({"field":change.name,"sent":clip(&change.sent),"saved":clip(&change.saved)})
                })
                .collect();
        }
        Some(resolution)
    }

    /// Prepare from one live snapshot; `expected` is opaque to clients and retained by the caller.
    ///
    /// Returns the preview and the connection proof it was taken on. Per-venue trading needs the
    /// proof; any other action is bound to it when the feed holds one and previewed unbound on a
    /// core without one (no reported exchange code), as before proofs existed.
    pub fn automation_preview(
        &self,
        core: CoreId,
        action: &Action,
    ) -> Result<(Value, Option<ConnectionOrigin>)> {
        let client = self.automation_client(core)?;
        let origin = self.automation_origin(core, &client);
        ensure!(
            origin.is_some() || !action.needs_connection_origin(),
            "{UNBOUND_TRADING}"
        );
        if matches!(action, Action::StrategyDelete { .. }) && reports_venue(&client) {
            ensure!(
                self.store()
                    .core(core)
                    .and_then(|c| c.strategy_runtime_origin.as_ref())
                    .is_some_and(|observed| observed.current(&client)),
                "awaiting a strategy runtime report for this connection"
            );
        }
        let value = preview(&client, action)?;
        ensure!(
            origin.as_ref().is_none_or(|origin| origin.current(&client)),
            "core connection or market changed during preview"
        );
        Ok((value, origin))
    }

    /// Return a receipt channel without blocking the SessionManager owner on the feed.
    pub fn automation_submit(&self, core: CoreId, submission: Submission) -> Result<()> {
        self.automation_client(core)?;
        self.send_core_cmd(
            core,
            CoreCmd::Automation(Box::new(submission)),
            "automation",
        )
    }

    /// Toggle this client's desired log delivery; other terminal connections are unaffected.
    pub fn automation_logs(&self, core: CoreId, enabled: bool) -> Result<()> {
        let client = self
            .market_source()
            .core_client(core)
            .context("core client unavailable")?;
        client
            .settings()
            .set_logs_subscription(enabled)
            .context("queue log subscription")
    }

    /// The core's Compact mode as an AI reader should be told it: the stored Ping value, else the
    /// client's own snapshot — the light station drops health events before the store.
    ///
    /// Returns:
    ///     `Some(true)` for a core in extreme RAM savings mode, `None` when it reported no mode
    ///     (before its first Ping, or a build older than 7.73 N6).
    pub fn automation_compact(&self, core: CoreId) -> Option<bool> {
        self.store()
            .core(core)
            .and_then(|data| data.sys.extreme_memory_mode)
            .or_else(|| {
                self.market_source()
                    .core_client(core)?
                    .snapshot()?
                    .kernel_health()
                    .extreme_memory_mode
            })
    }

    /// Never preview or admit a mutation against retained data from a disconnected core.
    fn automation_client(&self, core: CoreId) -> Result<Arc<moonproto::MoonClient>> {
        ensure!(
            self.store()
                .core(core)
                .is_some_and(|c| c.status == ConnStatus::Ready),
            "core is not connected"
        );
        self.market_source()
            .core_client(core)
            .context("core client unavailable")
    }

    /// Use the feed's accepted process identity for reads and mutations deriving native evidence.
    fn automation_origin(
        &self,
        core: CoreId,
        client: &moonproto::MoonClient,
    ) -> Option<ConnectionOrigin> {
        self.market_source()
            .core_automation_origin(core)
            .filter(|origin| origin.current(client))
    }
}

/// Why a market name found nothing on a core, worded for an AI reader.
///
/// A Compact core (extreme RAM savings) loads only the markets its checked strategies'
/// whitelists name, so a market that exists on the exchange is still absent from it; saying "use
/// its exact core name" there sends the reader after a spelling mistake that is not there.
///
/// Args:
///     compact: Whether the core reported Compact mode.
///     otherwise: The reason for any other core.
pub(crate) fn missing_market(compact: bool, otherwise: &str) -> String {
    if compact {
        "market not loaded on this core, or misspelled: it runs Compact (extreme RAM savings) and \
         loads only the markets its checked strategies' whitelists name. A coin added to a checked \
         whitelist is loaded once the strategy is saved on MoonBot 7.73 N8 and later, and only at \
         the core's next restart on older builds; otherwise use a core that is not Compact"
            .to_string()
    } else {
        otherwise.to_string()
    }
}

/// Validate action arguments and return the before/after facts that must still hold at apply time.
pub(crate) fn preview(client: &moonproto::MoonClient, action: &Action) -> Result<Value> {
    match action {
        Action::SettingsPatch { fields } => {
            settings::preview(&client.settings().build_shared_config()?, fields)
        }
        Action::StrategyEdit { .. }
        | Action::StrategyCreate { .. }
        | Action::StrategyDelete { .. } => strategies::preview(client, action),
        Action::OrderPlace {
            market,
            price,
            balance_amount,
            strategy_id,
            planned_sell_price,
            ..
        } => {
            ensure!(!market.is_empty() && market.len() <= 64, "invalid market");
            ensure!(
                price.is_finite()
                    && *price > 0.0
                    && balance_amount.is_finite()
                    && *balance_amount > 0.0,
                "positive finite price and balance amount required"
            );
            ensure!(
                planned_sell_price.is_none_or(|p| p.is_finite() && p > 0.0),
                "invalid planned sell price"
            );
            let snapshot = client.snapshot().context("snapshot unavailable")?;
            let info = snapshot.server_info();
            let core_emulator = snapshot
                .settings()
                .client_settings
                .as_ref()
                .context(
                    "core trading settings unavailable; cannot determine real/emulated execution",
                )?
                .emu_mode;
            let exchange = info.exchange_code.context("exchange unavailable")?;
            let inverse = exchange == moonproto::ExchangeCode::QBinance;
            let compact = snapshot.kernel_health().extreme_memory_mode == Some(true);
            let handle = snapshot.markets().get(market).with_context(|| {
                missing_market(compact, "market not found; use its exact core name")
            })?;
            ensure!(
                snapshot.markets().indexes_synchronized(),
                "market catalog is not synchronized"
            );
            let limits = market_limits(&handle);
            ensure!(
                limits["trading"].as_bool() == Some(true),
                "market is not open for trading"
            );
            let currency = if inverse {
                limits["market_currency"]
                    .as_str()
                    .context("settlement currency unavailable")?
            } else {
                info.base_currency_name
                    .as_deref()
                    .context("balance currency unavailable")?
            };
            ensure!(!currency.is_empty(), "balance currency unavailable");
            let strategy = strategy_id
                .map(|id| {
                    ensure!(
                        snapshot.strategy_edit(id).is_none(),
                        "selected strategy has an unresolved edit"
                    );
                    snapshot
                        .strategy_snapshot(id)
                        .context("selected strategy does not exist")
                })
                .transpose()?;
            let configured_size =
                strategy
                    .and_then(|s| s.fields.get("OrderSize"))
                    .and_then(|value| match value {
                        moonproto::FieldValue::Double(value) => Some(*value),
                        moonproto::FieldValue::Single(value) => Some(f64::from(*value)),
                        _ => None,
                    });
            let strategy_emulator = strategy
                .map(|strategy| match strategy.fields.get("EmulatorMode") {
                    Some(moonproto::FieldValue::Bool(enabled)) => Ok(*enabled),
                    _ => anyhow::bail!("selected strategy emulator mode unavailable"),
                })
                .transpose()?;
            let overridden = strategy.is_some_and(|s| s.kind() != moonproto::StrategyKind::MANUAL)
                && configured_size.is_some_and(|value| value > 0.0);
            let effective = if overridden {
                configured_size.context("strategy OrderSize unavailable")?
            } else {
                *balance_amount
            };
            ensure!(
                effective.is_finite() && effective > 0.0,
                "invalid effective order size"
            );
            let quantity = if inverse {
                let contract_size = limits["contract_size"]
                    .as_f64()
                    .context("contract size unavailable")?;
                ensure!(
                    contract_size.is_finite() && contract_size > 0.0,
                    "contract size unavailable"
                );
                effective * price / contract_size
            } else {
                effective / price
            };
            ensure!(
                quantity.is_finite() && quantity > 0.0,
                "order quantity cannot be represented"
            );
            check_price(*price, &limits)?;
            Ok(
                json!({"action":action,"market_limits":limits,"balance_currency":currency,"inverse":inverse,
                "initial_order_balance_amount":effective,"size_source":if overridden { "strategy.OrderSize" } else { "command.balance_amount" },
                "core_emulator":core_emulator,"strategy_emulator":strategy_emulator,
                "strategy":strategy.map(strategies::row),"initial_order_quantity_estimate":quantity,
                "total_balance_amount":null,
                "multiplicity":"A selected strategy can create multiple orders and scale their size (OrdersCount, OrderSizeStep and grid settings). This estimate covers the initial order, not total exposure; read the strategy and MoonDoc before applying.",
                "quantity_unit":if inverse { "contracts" } else { "base_asset" },
                "size_semantics":"Linear futures amount is not margin and is not multiplied by leverage. The core applies exchange-specific rounding, minimums, available balance and position limits.",
                "delivery":"submission is not exchange execution","manual_strategy":"absent strategy_id requests no strategy; older cores may attach Manual and change size/emulator behavior. Use an explicit strategy_id when exact strategy behavior is required."}),
            )
        }
        Action::OrderCancel { uid }
        | Action::OrderMove { uid, .. }
        | Action::PanicSell { uid, .. } => {
            let snapshot = client.snapshot().context("snapshot unavailable")?;
            let order = snapshot
                .orders()
                .get(*uid)
                .context("order does not exist")?;
            ensure!(
                !order.job_is_done
                    && !order.pending_cancel
                    && !order.bulk_replace_buy
                    && !order.bulk_replace_sell,
                "order is finished or changing; read its next state first"
            );
            let limits = if let Action::OrderMove { price, .. } = action {
                let market = snapshot
                    .markets()
                    .get(&order.market_name)
                    .context("order market unavailable")?;
                let limits = market_limits(&market);
                check_price(*price, &limits)?;
                limits
            } else {
                Value::Null
            };
            if let Action::PanicSell { enabled, .. } = action {
                ensure!(
                    order.status == moonproto::OrderWorkerStatus::SellSet,
                    "Panic Sell requires a SELL phase order"
                );
                ensure!(
                    order.panic_sell != *enabled,
                    "Panic Sell already has the requested value; no command needed"
                );
            }
            Ok(
                json!({"action":action,"before":read::order(order),"market_limits":limits,
                "concurrency":"The current order phase is rechecked before queueing. MoonProto does not provide a server-side compare-and-swap.",
                "effect":match action {
                    Action::PanicSell { .. } => "Set this order's Panic Sell flag; preserve other orders and stop settings.",
                    Action::OrderMove { .. } => "Move the observed pending trigger or current exchange leg to the requested price.",
                    _ => "Cancel the observed pending order or current exchange leg; this is not position liquidation."
                }}),
            )
        }
        Action::PositionClose { market, .. } | Action::Leverage { market, .. } => {
            let snapshot = client.snapshot().context("snapshot unavailable")?;
            let compact = snapshot.kernel_health().extreme_memory_mode == Some(true);
            let handle = snapshot
                .markets()
                .get(market)
                .with_context(|| missing_market(compact, "market does not exist"))?;
            let position = handle.balance_position();
            let closing_emulator = if matches!(action, Action::PositionClose { .. }) {
                Some(snapshot.settings().client_settings.as_ref()
                    .context("core trading settings unavailable; cannot determine real/emulated execution")?.emu_mode)
            } else {
                None
            };
            if let Action::Leverage { leverage, .. } = action {
                ensure!(
                    *leverage > 0,
                    "leverage must be positive; the exchange enforces its market limit"
                );
            }
            let mut orders: Vec<_> = snapshot
                .orders()
                .iter()
                .filter(|order| order.market_name == *market && !order.job_is_done)
                .collect();
            orders.sort_by_key(|order| order.uid);
            Ok(
                json!({"action":action,"before":{"position":read::position(&position),"core_emulator":closing_emulator,
                "leverage":position.leverage_x,"hedge_mode":snapshot.account().hedge_mode(),"orders":orders.into_iter().map(read::order).collect::<Vec<_>>()},
                "effect":if matches!(action, Action::PositionClose { .. }) {
                    "Cancel existing market orders and create closing LIMIT orders for both hedge legs. aggressive_limit requests crossing prices (currently about 4%); ordinary mode uses about 2%. Neither promises an immediate market fill."
                } else { "Request the market leverage setting; the exchange validates and applies its limits." },
                "concurrency":"Positions and orders may change after dispatch. Inspect the resulting exchange state; never blindly retry."}),
            )
        }
        Action::Trading { .. }
        | Action::Autodetect { .. }
        | Action::RuntimeRestart
        | Action::HedgeMode { .. } => {
            let snapshot = client.snapshot().context("snapshot unavailable")?;
            Ok(
                json!({"action":action,"before":{"strategies_running":snapshot.strats().strategies_running(),
                "runtime_started":snapshot.settings().runtime_state.as_ref().map(|state| state.is_started),
                "autodetect":snapshot.settings().runtime_state.as_ref().map(|state| state.auto_detect_active),"hedge_mode":snapshot.account().hedge_mode()},
                "effect":match action {
                    Action::RuntimeRestart => "Start/restart the market runtime, leave passive mode and start checked strategies. This can start trading.",
                    Action::Trading { .. } => "Change the global strategy engine state; this is not position liquidation.",
                    Action::Autodetect { .. } => "Change the market autodetection flag.",
                    _ => "Change the account hedge-mode setting; exchange constraints still apply."
                }}),
            )
        }
    }
}

/// Stable market constraints belong in a preview; changing quotes do not invalidate its consent.
fn market_limits(handle: &moonproto::state::MarketHandle) -> Value {
    handle.with(|market| json!({"tick_size":market.tick_size(),"quantity_step":market.step_size(),"min_quantity":market.min_qty(),
        "max_quantity":market.max_qty(),"min_notional":market.min_notional(),"max_notional":market.max_notional(),
        "min_price":market.min_price(),"max_price":market.max_price(),"contract_size":market.contract_size(),
        "market_currency":market.market_currency_canonic,"trading":market.status_trading}))
}

/// Reject a price outside advertised positive bounds without inventing exchange-specific rounding.
fn check_price(price: f64, limits: &Value) -> Result<()> {
    ensure!(
        price.is_finite() && price > 0.0,
        "positive finite price required"
    );
    if let Some(min) = limits["min_price"].as_f64().filter(|min| *min > 0.0) {
        ensure!(price >= min, "price below market minimum");
    }
    if let Some(max) = limits["max_price"].as_f64().filter(|max| *max > 0.0) {
        ensure!(price <= max, "price above market maximum");
    }
    Ok(())
}

/// Submit actions outside full strategy synchronization; success is only queue admission.
pub(crate) fn execute(
    client: &moonproto::MoonClient,
    action: &Action,
    expected: &Value,
) -> Result<Receipt> {
    use moonproto::{ClosePositionParams, NewOrderParams, OrderSide};
    match action {
        Action::Trading { running } => submit_trading(client, *running)?,
        Action::Autodetect { enabled } => client.settings().set_auto_detect_active(*enabled)?,
        Action::OrderPlace {
            market,
            short,
            price,
            balance_amount,
            strategy_id,
            use_market_stop,
            planned_sell_price,
        } => {
            // MoonProto would accept the ticket and never send the order; refuse it here so the
            // caller is not told "submitted".
            if let Some(why) = crate::feed::trade::untradable_reason(client, market) {
                anyhow::bail!("order not sent: {why}");
            }
            let side = if *short {
                OrderSide::Short
            } else {
                OrderSide::Long
            };
            let mut params = NewOrderParams::new(market.clone(), side, *price, *balance_amount)
                .with_market_stop(*use_market_stop);
            if let Some(id) = strategy_id {
                params = params.with_strategy_id(*id);
            }
            if let Some(price) = planned_sell_price {
                params = params.with_planned_sell_price(*price);
            }
            let ticket = client.trade().new_order(params)?;
            return Ok(json!({"status":"submitted","client_order_id":ticket.client_order_id.to_string(),"execution_confirmed":false,
                "correlation":"The core does not echo this client ID in its order stream. Do not infer a server order UID or retry automatically."}).into());
        }
        Action::OrderCancel { uid }
        | Action::OrderMove { uid, .. }
        | Action::PanicSell { uid, .. } => {
            let snapshot = client.snapshot().context("order snapshot unavailable")?;
            let order = snapshot
                .orders()
                .get(*uid)
                .context("order no longer exists")?;
            ensure!(
                read::order(order) == expected["before"],
                "order changed since preview"
            );
            let guard = order.guard();
            let ticket = match action {
                Action::OrderMove { price, .. } => client.orders().move_guarded(guard, *price)?,
                Action::PanicSell { enabled, .. } => {
                    client.orders().panic_guarded(guard, *enabled)?
                }
                _ => client.orders().cancel_guarded(guard)?,
            };
            return Ok(Receipt {
                value: json!({"status":"queued_in_runtime","execution_confirmed":false}),
                admission: Some(ticket),
                sent: Vec::new(),
            });
        }
        Action::PositionClose {
            market,
            aggressive_limit,
        } => {
            let params = if *aggressive_limit {
                ClosePositionParams::market_order(market.clone())
            } else {
                ClosePositionParams::limit_orders(market.clone())
            };
            client.trade().close_position(params)?;
        }
        Action::Leverage { market, leverage } => {
            client.account().set_leverage(market, *leverage)?;
        }
        Action::HedgeMode { enabled } => {
            client.account().set_hedge_mode(*enabled)?;
        }
        Action::RuntimeRestart => client.settings().restart_now()?,
        _ => anyhow::bail!("strategy action requires the strategy synchronization owner"),
    }
    Ok(json!({"status":"submitted","execution_confirmed":false}).into())
}

/// Submit the strategy engine state selected by a validated automation Trading action.
pub(crate) fn submit_trading(wire: &impl StrategyWire, running: bool) -> Result<()> {
    if running {
        wire.start()?;
    } else {
        wire.stop()?;
    }
    Ok(())
}

pub(crate) use strategies::{apply as apply_strategy, require_deletable};
