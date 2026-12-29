//! The click transfers small facts and catalogue handles. All history belongs to the worker.
mod past;

use super::{known, model::Press, work::attempt};
use crate::{Backend, panels::OrdersPanel};
use gpui::{App, WindowId};
use moon_core::{
    config::ServerConfig,
    feed::{ConnFaultKind, ConnStatus},
    market::MarketDataSource,
    problem_report::{
        clean::KnownValues,
        history,
        input::*,
        link_drops,
        logs::{Attached, CoreSource, LogRequest},
        runs::Verdict,
    },
};
use std::collections::HashSet;

/// No GPUI objects or borrowed session data travel with this snapshot.
pub(super) struct Snapshot {
    pub input: ReportInput,
    pub display: DisplayFacts,
    pub known: std::sync::Arc<KnownValues>,
    pub keys: Vec<moon_remote::setup::FirstAccess>,
    pub markets: MarketDataSource,
    seen: HashSet<u64>,
    pub core: Option<u64>,
}

/// Remember the association so an excluded picture does not claim a chart in the file.
pub(super) struct ChartAtPress {
    pub in_press_window: Option<bool>,
    pub copy: Option<usize>,
    pub retaken_ms: Option<i64>,
    pub coin: String,
    pub core: u64,
    pub absent: Vec<u64>,
}

impl ChartAtPress {
    /// Project only public chart evidence into the selected report.
    pub(super) fn as_fact(&self) -> Chart {
        Chart {
            in_press_window: self.in_press_window,
            copy: self.copy,
            core: self.core,
            retaken_ms: self.retaken_ms,
            absent: self.absent.clone(),
            coin: Some(self.coin.clone()),
            // The store timestamps the entire core. A different market can move that clock.
            updated_ms: None,
        }
    }
}

/// The protocol has no market-waiting queue or repair boundaries yet. Plug its
/// waiting and reconciliation observations in here when the feed publishes them.
fn waiting(_uid: u64) -> Option<Vec<WaitingOrder>> {
    None
}

/// Distinguish stale tables and unmeasured loss from a confirmed empty order set.
fn core(b: &Backend, s: &ServerConfig) -> (CoreFacts, CoreSource) {
    let store = b.session.store();
    let data = store.core(s.id);
    let mut facts = CoreFacts {
        uid: s.uid,
        feed_on: Some(s.feed.orders),
        waiting: waiting(s.uid),
        ..Default::default()
    };
    let source = CoreSource {
        uid: s.uid,
        label: s.name.clone(),
        stream_on: s.feed.log
            && (s.feed.log_delivery || data.is_some_and(|d| d.log_delivery_ignored)),
        clock: data.map(|d| d.time_offset).unwrap_or_default(),
        offsets: Vec::new(),
        memory: Vec::new(),
    };
    facts.exchange = exchange(b, s.id);
    if !s.active {
        facts.link = Some(Link::Disabled);
        return (facts, source);
    }
    if let Some(data) = data {
        facts.link = Some(match &data.status {
            ConnStatus::Ready => Link::Ready,
            _ if data
                .fault
                .as_ref()
                .is_some_and(|f| matches!(f.kind, ConnFaultKind::ConnectTimedOut { .. })) =>
            {
                Link::Silent
            }
            ConnStatus::Connecting | ConnStatus::Stage(_) => Link::Connecting,
            ConnStatus::Disconnected | ConnStatus::Failed(_) => Link::Offline,
        });
        facts.build = data.server_version.map(|n| {
            moon_core::util::fmt::core_build_named(n, data.server_version_suffix.as_deref())
        });
        if matches!(data.status, ConnStatus::Ready) {
            facts.ping_ms = data.sys.round_trip_ms.map(u64::from);
            facts.compact = data.sys.extreme_memory_mode;
            if s.feed.orders && data.orders_confirmed {
                let open = data.orders.iter().filter(|o| !o.job_is_done);
                facts.open = Some(open.clone().count());
                facts.emulator = Some(open.filter(|o| o.emulator).count());
            }
        }
    }
    (facts, source)
}

/// A wire name is never public, even when it resembles a known brand or DEX.
pub(super) fn public_venue(id: moon_core::feed::ExchangeId) -> Option<String> {
    use moon_core::venue::{Brand, MarketKind, caption::venue_id_label, venue};
    let known = venue(id.code)?;
    let mut name = venue_id_label(id, &|key| rust_i18n::t!(key, locale = "ru"));
    if id.dex != 0 {
        if known.brand != Brand::Hyperliquid || known.kind != MarketKind::Futures {
            return None;
        }
        name.push_str(" · DEX");
    }
    Some(name)
}

/// Missing directory entries stay unknown in the file and out of the ordinary word list.
pub(super) fn exchange(b: &Backend, id: u64) -> Option<String> {
    public_venue(b.session.core_venues().get(&id)?.id)
}

/// Do not infer the order phase from an unfilled quantity or from the picker.
fn object(origin: &Origin) -> (Option<u64>, Option<Attached>) {
    let order = match origin {
        Origin::OrderRow { order, .. } => order,
        Origin::TradeRow(trade) | Origin::Deal { trade, .. } => &trade.order,
        Origin::CoreFault { uid, .. } => return (Some(*uid), None),
        _ => return (None, None),
    };
    (
        Some(order.uid),
        order.task.map(|task| Attached {
            uid: order.uid,
            task,
        }),
    )
}

/// A row selected from an old menu is not proof of the current worker's state.
fn current_order(b: &Backend, origin: &Origin) -> Option<CurrentOrder> {
    let Origin::OrderRow { order, .. } = origin else {
        return None;
    };
    let uid = u64::try_from(order.task?).ok()?;
    let store = b.session.store();
    let data = store.core(order.uid)?;
    observed_order(
        data.orders_confirmed,
        &data.orders,
        uid,
        order.coin.as_deref(),
    )
}

/// Only a confirmed snapshot distinguishes a retained completion from an absent task.
pub(super) fn observed_order(
    confirmed: bool,
    rows: &[moon_core::feed::OrderRow],
    uid: u64,
    coin: Option<&str>,
) -> Option<CurrentOrder> {
    if !confirmed {
        return None;
    }
    let row = rows
        .iter()
        .find(|r| r.uid == uid && coin.is_none_or(|coin| coin == r.coin));
    match row {
        Some(row) if row.job_is_done => Some(CurrentOrder::Completed),
        Some(row) => OrderState::from_row(row).map(CurrentOrder::Present),
        None => Some(CurrentOrder::Missing),
    }
}

/// Only a visible, unambiguous chart supplies the report target.
pub(super) fn chart(
    b: &Backend,
    (core, market): (u64, String),
    copy: Option<usize>,
) -> Option<ChartAtPress> {
    let coin = b.session.market_source().market_label(core, &market).coin;
    let store = b.session.store();
    let data = store.core(core)?;
    let rows: HashSet<_> = data
        .orders
        .iter()
        .filter(|r| !r.job_is_done)
        .map(|r| r.uid)
        .collect();
    let absent = data
        .order_lines
        .iter_open_market(&market)
        .filter(|line| data.orders_confirmed && !rows.contains(&line.uid))
        .map(|line| line.uid)
        .collect();
    Some(ChartAtPress {
        in_press_window: None,
        copy,
        retaken_ms: None,
        coin,
        core,
        absent,
    })
}

/// Only visible group windows can repeat the same dock ordinal.
pub(super) fn several_groups(b: &Backend, visible: &[WindowId]) -> bool {
    b.group_windows
        .values()
        .filter(|w| visible.contains(&w.window_id()))
        .nth(1)
        .is_some()
}

/// Facts tied to the exact visible windows are supplied by the UI before it arms a frame.
pub(super) struct Visible {
    pub windows: Vec<WindowId>,
    pub seen: HashSet<u64>,
    pub picked: Option<u64>,
    pub front: Option<u64>,
    pub chart_copy: Option<usize>,
    pub system: SystemFacts,
}

/// Transfer the click without reading the replica, history rings or logs.
pub(super) fn snapshot(press: Press, b: &Backend, mut visible: Visible, cx: &App) -> Snapshot {
    let (attached, task) = object(&press.origin);
    let incident = matches!(
        press.origin,
        Origin::Crash { .. } | Origin::AttachedCrash { .. } | Origin::Frozen { .. }
    );
    let target = if incident {
        None
    } else {
        attached.or(press.core).or(visible.front)
    };
    let mut logs = LogRequest::ending_at(press.at, &Verdict::None);
    logs.attached = task;
    match &press.origin {
        Origin::Crash { at } | Origin::AttachedCrash { at, .. } => logs.until_utc_ms = *at,
        Origin::Frozen { run, .. } => logs.until_utc_ms = run.last_alive,
        _ => {}
    }
    let (mut known, keys) = known::collect(b);
    known.coins.extend(press.coin);
    let mut cores = Vec::new();
    for s in &b.config.servers {
        let (facts, source) = core(b, s);
        known.exchanges.extend(facts.exchange.iter().cloned());
        cores.push(facts);
        if s.active || attached == Some(s.uid) {
            logs.cores.push(source);
        }
    }
    let pressed = match (press.origin.panel_copy(), press.from) {
        (Some(PanelCopy::Orders(n)), Some(handle)) => Some((handle.window_id(), n)),
        _ => None,
    };
    let mut panels = OrdersPanel::report(
        b,
        &visible.windows,
        pressed,
        press
            .from
            .map(|w| w.window_id())
            .filter(|_| several_groups(b, &visible.windows)),
        cx,
    )
    .unwrap_or_default()
    .into_iter();
    let first = panels.next();
    let mut display = DisplayFacts {
        target: attached,
        chart_core: if incident { None } else { visible.front },
        chart_copy: if incident { None } else { visible.chart_copy },
        status_window: press
            .from
            .map(|handle| window_source(b, handle.window_id())),
        picked: visible.picked,
        current_order: current_order(b, &press.origin),
        other_panels: panels.collect(),
        ..Default::default()
    };
    let table = first.map(|p| {
        display.filters = p.filters;
        p.table
    });
    visible
        .seen
        .extend(crate::panels::CoreStatusView::report_cores(
            b,
            &visible.windows,
            cx,
        ));
    for t in table
        .iter()
        .chain(display.other_panels.iter().map(|p| &p.table))
    {
        visible.seen.extend(
            t.rows
                .iter()
                .filter(|r| {
                    r.shown.is_some_and(|n| n > 0)
                        || r.hidden.is_some_and(|n| n > 0)
                        || !r.only_panel.is_empty()
                        || !r.only_store.is_empty()
                })
                .map(|r| r.uid),
        );
    }
    visible.seen.extend(target);
    let system = &mut visible.system;
    system.theme = Some(b.config.ui_theme_mode);
    system.language = Some(b.config.language);
    system.font_percent = Some((b.config.ui_scale * 100.).round() as u32);
    let m = &b.snap;
    if m.mem_total_mb > 0. && m.mem_mb > 0. {
        system.ram_mb = Some(m.mem_total_mb.round() as u64);
        system.rss_mb = Some(m.mem_mb.round() as u32);
        let measured = |v: f32| (v.is_finite() && v >= 0.).then(|| v.round() as u32);
        system.cpu_percent = measured(m.cpu_process);
        system.total_cpu_percent = measured(m.cpu_system);
        if cfg!(windows) {
            system.gpu_percent = m.gpu_process.and_then(measured);
        }
    }
    system.uptime_ms = i64::try_from(crate::diagnostics::now_ms()).ok();
    system.build = option_env!("MOONTERMINAL_GIT_REV").map(str::to_owned);
    system.release_base = option_env!("MOONTERMINAL_RELEASE_BASE").map(str::to_owned);
    system.moon_ui = option_env!("MOONUI_GIT_REV").map(str::to_owned);
    Snapshot {
        core: target,
        keys,
        known: std::sync::Arc::new(known),
        display,
        seen: visible.seen,
        markets: b.session.market_source(),
        input: ReportInput {
            pressed_at: press.at,
            origin: press.origin,
            logs,
            cores,
            table,
            system: visible.system,
            offset_secs: None,
            words: String::new(),
            charts: Vec::new(),
            freezes: Vec::new(),
            memory: Vec::new(),
            survived_panics: Vec::new(),
            unknown_panics: Vec::new(),
            last_crash: None,
        },
    }
}

impl Snapshot {
    /// Select sources only after the history has identified recovered failures.
    pub(super) fn complete(&mut self) {
        let i = &mut self.input;
        let at = i.pressed_at;
        i.offset_secs =
            i32::try_from(moon_core::util::time::local_utc_offset_ms_at(at) / 1000).ok();
        i.system.threads = std::thread::available_parallelism().ok().map(usize::from);
        i.system.os = Some(std::env::consts::OS.into());
        i.system.diagnostics = Some(moon_core::diagnostics::active().any_active());
        for c in &mut i.cores {
            c.history = attempt(|| history::snapshot(c.uid, at)).unwrap_or_default();
            c.drops = attempt(|| link_drops::snapshot(c.uid, at)).unwrap_or_default();
            c.market_age = attempt(|| link_drops::last_prices_ms(c.uid))
                .flatten()
                .filter(|t| *t <= at)
                .map_or(Age::Unknown, |t| Age::Millis(at - t));
            if let Some(drop) = c.drops.drops.last() {
                c.since_ms = match c.link {
                    Some(Link::Ready) => drop.back_ms,
                    Some(Link::Silent | Link::Offline)
                        if drop.back_ms.is_none() && drop.ended_ms.is_none() =>
                    {
                        Some(drop.lost_ms)
                    }
                    _ => None,
                };
            }
            if c.drops.count > 0
                || !matches!(c.link, Some(Link::Ready) | None)
                || c.feed_on == Some(false)
                || c.ping_ms.is_some_and(|ms| ms >= 500)
            {
                self.seen.insert(c.uid);
            }
        }
        let _ = attempt(|| past::runs(i, &mut self.seen));
        i.logs.cores.retain(|c| self.seen.contains(&c.uid));
        i.logs.cores.sort_by_key(|s| Some(s.uid) != self.core);
        let _ = attempt(|| past::offsets(&mut i.logs));
    }
}

/// Copy only the requested tails. The log reader needs original core stamps and UTC receipts.
pub(super) fn tails(b: &Backend, ids: &[u64]) -> Vec<Vec<moon_core::feed::CoreLogLine>> {
    let store = b.session.store();
    ids.iter()
        .map(|&uid| {
            store
                .core(uid)
                .map(|d| {
                    d.server_log_raw
                        .iter()
                        .skip(d.server_log_raw.len().saturating_sub(200))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// Public source names are shared by hotkey attribution and the inventory of visible windows.
/// The caller may refine a trade view to its market after the input listener releases its lease.
pub(super) fn window_source(b: &Backend, id: WindowId) -> Window {
    if let Some((group, _)) = b.group_windows.iter().find(|(_, w)| w.window_id() == id) {
        let mode = b.workspace_mode(group).into();
        let layout = match b.presets.active(group, mode).0.as_str() {
            "builtin.style_moonbot" => Layout::Classic,
            "builtin.arbitrage" => Layout::Arbitrage,
            "builtin.scalping" => Layout::Scalping,
            "builtin.full_auto" => Layout::Autopilot,
            _ => Layout::Personal,
        };
        Window::Main { mode, layout }
    } else if b.report_window.is_some_and(|w| w.window_id() == id)
        || b.multi_coin_windows.iter().any(|w| w.window_id() == id)
    {
        Window::Report
    } else if b.analytics_window.is_some_and(|w| w.window_id() == id) {
        Window::Analytics
    } else if b.strategies_window.is_some_and(|w| w.window_id() == id) {
        Window::Strategies
    } else if b.profit_monitor_window.is_some_and(|w| w.window_id() == id) {
        Window::ProfitMonitor
    } else if b.screener_window.is_some_and(|w| w.window_id() == id) {
        Window::Screener
    } else if b.assets_window.is_some_and(|w| w.window_id() == id) {
        Window::Assets
    } else if b
        .detached_chart_windows
        .iter()
        .any(|(_, w)| w.window_id() == id)
    {
        Window::Chart
    } else if b.trade_windows.iter().any(|(_, w)| w.window_id() == id) {
        Window::Trade
    } else if let Some(((_, name), _)) = b
        .detached_panel_windows
        .iter()
        .find(|(_, w)| w.window_id() == id)
    {
        match crate::persistence::panel_meta::base(name) {
            "Orders" => Window::Orders { grouped: true },
            "Assets" => Window::Assets,
            "Report" => Window::Report,
            "ChartTabs" => Window::Chart,
            _ => Window::Panel,
        }
    } else {
        Window::Other
    }
}
