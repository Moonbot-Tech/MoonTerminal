//! The seams the views re-plumbed: a config write raises the save flag and reaches an open
//! Settings draft exactly as it did on the backend, and Panic Sell bumps its repaint revision.
//!
//! Driven through real `moon_core` objects — a `SessionManager` with no cores, an `AppConfig` —
//! rather than through the source text, because these are behaviours a refactor can lose while
//! every line still reads the same.

use super::{ManualEdit, ManualTrading};
use moon_core::config::{AppConfig, Secret, ServerConfig, paths};
use moon_core::session::SessionManager;
use moon_core::session::panic_override::PanicLocal;
use std::time::Instant;

/// The one core every case configures, in window group [`GROUP`].
const CORE: u64 = 7;
/// The window group [`CORE`] belongs to.
const GROUP: &str = "UNIT_GROUP";
/// A market name no core carries.
const MARKET: &str = "XALPHAUSDT";

/// A session manager with no cores, its data root moved to a scratch directory.
///
/// `SessionManager::start` opens the kline cache under the data root, so the root is pointed at a
/// scratch directory first — once per process — or a test run would write beside its binary. A
/// concurrent case may install the override first; either scratch root serves.
fn session() -> SessionManager {
    if !paths::has_data_dir_override() {
        let root = std::env::temp_dir().join(format!("moon-app-manual-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("a scratch data root can be created");
        // `false` only when another case installed its own scratch root first.
        let _installed = paths::set_data_dir_override(root);
    }
    SessionManager::start(&AppConfig::headless(Vec::new()), 0.0, None, None)
}

/// A server row for [`CORE`] in [`GROUP`], keeping its own manual-trading generation or not.
fn server(own_trade_config: bool) -> ServerConfig {
    ServerConfig {
        id: CORE,
        uid: CORE,
        name: "UNIT_CORE".into(),
        active: true,
        feed: Default::default(),
        key: Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: GROUP.into(),
        market: MARKET.into(),
        color: [1, 2, 3],
        synthetic: false,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config,
        strat_slots: None,
        manual_strategy: None,
        trade: own_trade_config.then(Default::default),
        transport: None,
        workspace_membership: Default::default(),
        total_mode: Default::default(),
    }
}

/// Everything a [`ManualEdit`] borrows, owned by the test.
struct Host {
    state: ManualTrading,
    session: SessionManager,
    config: AppConfig,
    preview: Option<AppConfig>,
    config_dirty: bool,
}

impl Host {
    /// A host with one core and, when `draft` is set, a Settings window open on a copy of the
    /// config.
    fn new(own_trade_config: bool, draft: bool) -> Self {
        let config = AppConfig::headless(vec![server(own_trade_config)]);
        Self {
            state: ManualTrading::default(),
            session: session(),
            preview: draft.then(|| config.clone()),
            config,
            config_dirty: false,
        }
    }

    /// The writer view over this host.
    fn edit(&mut self) -> ManualEdit<'_> {
        ManualEdit {
            state: &mut self.state,
            session: &self.session,
            config: &mut self.config,
            preview: &mut self.preview,
            config_dirty: &mut self.config_dirty,
        }
    }
}

/// A group write lands in the live config AND in the open Settings draft, and schedules a save;
/// a write its guard refuses does neither.
///
/// Mutation: drop the draft half of `update_group_trade` and the open Settings window's Save puts
/// the old value back; drop the flag and the edit is never saved; raise it before the guard and
/// every refused wheel step costs an encrypted save.
#[test]
fn a_group_write_reaches_the_open_draft_and_schedules_a_save() {
    let mut host = Host::new(false, true);
    let draft_sizes = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    host.preview
        .as_mut()
        .expect("the draft is open")
        .group_mut(GROUP)
        .trade
        .order_sizes_usd = draft_sizes;

    host.edit().set_order_size_sel(GROUP, Some(CORE), 4);
    let live = &host
        .config
        .group_ref(GROUP)
        .expect("the group exists")
        .trade;
    let draft = &host.preview.as_ref().expect("the draft is open");
    let draft = &draft
        .group_ref(GROUP)
        .expect("the draft has the group")
        .trade;
    assert_eq!(live.order_size_sel, 4);
    assert_eq!(
        draft.order_size_sel, 4,
        "the open draft must not undo the edit"
    );
    assert_eq!(
        draft.order_sizes_usd, draft_sizes,
        "the draft's own pending edits survive the mirror"
    );
    assert!(host.config_dirty, "the edit must be saved");

    host.config_dirty = false;
    host.edit().set_order_size_sel(GROUP, Some(CORE), 6);
    assert!(!host.config_dirty, "a refused slot schedules no save");
    assert_eq!(
        host.config.group_ref(GROUP).unwrap().trade.order_size_sel,
        4
    );
}

/// A write lands in the active core's own generation while that core keeps one, and in the group's
/// otherwise; the draft follows either way.
///
/// Mutation: ignore `active_core` and a core that keeps its own sizes has them overwritten in the
/// group's set instead, so the toolbar keeps showing the old number.
#[test]
fn the_active_core_routes_a_write_to_its_own_generation() {
    let mut host = Host::new(true, true);
    let group_before = host.config.group_ref(GROUP).unwrap().trade.order_sizes_usd;

    host.edit()
        .set_order_size_value(GROUP, Some(CORE), 0, 123.0);
    let own = |config: &AppConfig| {
        config.servers[0]
            .trade
            .as_ref()
            .expect("the core keeps its own generation")
            .order_sizes_usd[0]
    };
    assert_eq!(own(&host.config), 123.0);
    assert_eq!(own(host.preview.as_ref().unwrap()), 123.0);
    assert_eq!(
        host.config.group_ref(GROUP).unwrap().trade.order_sizes_usd,
        group_before,
        "the group's set is left alone"
    );
    assert!(host.config_dirty);

    host.edit().set_order_size_value(GROUP, None, 0, 77.0);
    assert_eq!(
        host.config.group_ref(GROUP).unwrap().trade.order_sizes_usd[0],
        77.0,
        "with no active core the group takes the write"
    );
    assert_eq!(own(&host.config), 123.0);
}

/// Re-selecting the strategy already stored writes nothing and schedules no save.
///
/// Mutation: drop the equality guard in `set_manual_strat` and a held quick-select hotkey buys a
/// full encrypted config save on every repeat.
#[test]
fn reselecting_the_stored_strategy_schedules_no_save() {
    let mut host = Host::new(false, false);
    host.edit().set_manual_strat(CORE, true, 0);
    assert!(host.config_dirty, "the first selection is stored");
    assert!(host.config.servers[0].manual_strategy.as_ref().unwrap().on);

    host.config_dirty = false;
    host.edit().set_manual_strat(CORE, true, 0);
    assert!(
        !host.config_dirty,
        "the same selection again changes nothing"
    );
}

/// The settle pass stays out of a config the Settings window holds a draft of, before it looks at
/// any core.
///
/// A source check, not a run: the pass only writes for a core the session store holds, and a
/// `SessionManager` with no live connection holds none, so a run could not tell the guard's
/// presence from its absence.
///
/// Mutation: drop the draft check, or move it inside the server loop, and a tick-driven pin appears
/// inside a row the user is editing, committed by their Save.
#[test]
fn the_settle_pass_waits_while_a_draft_is_open() {
    let source = include_str!("../strategy_state.rs");
    let pass = source
        .split("pub fn tick_manual_strat_seed(&mut self) -> bool {")
        .nth(1)
        .expect("the settle pass must remain a distinct method");
    let guard = pass
        .find("if self.preview.is_some() {")
        .expect("the pass must check for an open draft");
    let walk = pass
        .find("for server in &self.config.servers {")
        .expect("the pass walks the configured servers");
    assert!(
        guard < walk,
        "the draft check must come before any core is examined"
    );
    // The draft check's own branch ends the pass: no closing brace stands between it and the
    // `return false`, whatever the indentation.
    let branch = &pass[guard..walk];
    let refuse = branch
        .find("return false;")
        .expect("an open draft must end the pass");
    assert!(
        !branch[..refuse].contains('}'),
        "the refusal must be the draft check's own branch"
    );
}

/// An override the core already agrees with settles on the tick and bumps the repaint revision;
/// one still in flight does neither.
///
/// Mutation: drop the bump and a Stop Panic label outlives its override on a quiet market.
#[test]
fn a_settled_panic_override_bumps_the_repaint_revision() {
    let mut host = Host::new(false, false);
    let key = (CORE, MARKET.to_string());
    // The snapshot shows no panic for a core with no session, so `want: false` already agrees.
    host.state.panic_local.insert(
        key.clone(),
        PanicLocal {
            want: false,
            at: Instant::now(),
        },
    );
    assert!(host.edit().tick_panic_local());
    assert_eq!(host.state.panic_rev(), 1);
    assert!(host.state.panic_local.is_empty());

    host.state.panic_local.insert(
        key.clone(),
        PanicLocal {
            want: true,
            at: Instant::now(),
        },
    );
    assert!(
        !host.edit().tick_panic_local(),
        "a fresh disagreement waits"
    );
    assert_eq!(host.state.panic_rev(), 1);
    assert!(host.state.panic_local.contains_key(&key));
}

/// A toggle the session refuses records no override and repaints nothing.
///
/// Mutation: record the override before the send and a refused click flips the button to a state
/// the core never took.
#[test]
fn a_refused_panic_toggle_leaves_no_override() {
    let mut host = Host::new(false, false);
    assert!(!host.edit().toggle_panic_sell(CORE, MARKET.to_string()));
    assert_eq!(host.state.panic_rev(), 0);
    assert!(host.state.panic_local.is_empty());
}

/// A core switching on its own sizes seeds from what the toolbar showed for its group: on a fresh
/// profile whose newcomer exit is pending and whose group row is not stored yet, that is the
/// newcomer exit (SL on −2 %, S1 engaged), not the neutral one.
///
/// Mutation: let `group_trade_settings` fall back to `GroupTradeSettings::default()` again and the
/// core's own generation starts with no stop while the toolbar a moment earlier showed −2 %.
#[test]
fn own_sizes_seed_from_the_exit_the_toolbar_showed() {
    let mut host = Host::new(false, false);
    host.config.groups.clear();
    host.config.newcomer_exit_pending = true;
    let shown = host.edit().view().group_exit_settings(GROUP);
    assert_eq!(shown, moon_core::config::GroupExitSettings::newcomer());

    host.edit().set_core_own_trade(CORE, true);
    let own = host
        .config
        .servers
        .iter()
        .find(|s| s.id == CORE)
        .and_then(|s| s.trade.clone())
        .expect("switching own sizes on stores a generation");
    assert_eq!(own.exit, shown);
}

/// Drive the desk over real order lines with no connection or outgoing order channel.
#[test]
fn two_fast_clicks_pin_each_order_once_or_report_conflicting_stops() {
    use crate::manual_trading::{StopDesk, tests::resting_buy};
    use moon_core::config::GroupExitSettings;
    let mut session = session();
    session.store_mut().ensure(CORE);
    let mut rows = [resting_buy(2, MARKET), resting_buy(1, MARKET)];
    for order in &mut rows {
        order.buy_price = 100.0;
        order.strat_id = 0;
    }
    // (limit, side, expected fill) of the two clicks, their stop percentages,
    // number of orders published and whether those orders have already filled.
    let long = (100.0, false, 100.0);
    let lower = (90.0, false, 90.0);
    let cross = (101.0, false, 100.5);
    let short = (99.0, true, 99.5);
    for (first, second, pct, count, filled, conflict) in [
        (long, long, -3.0, 2, false, false),
        (long, long, -4.0, 2, false, true),
        (long, lower, -4.0, 2, false, false),
        (long, lower, -4.0, 1, false, false),
        (cross, short, -4.0, 2, true, false),
        (cross, long, -4.0, 1, true, true),
    ] {
        rows[0].buy_price = if filled { 100.0 } else { second.0 };
        rows[0].is_short = second.1;
        for row in &mut rows {
            row.fill_pct = if filled { 100.0 } else { 0.0 };
        }
        let mut state = ManualTrading::default();
        session.store_mut().core_mut(CORE).unwrap().order_lines = Default::default();
        let mut desk = StopDesk {
            state: &mut state,
            session: &session,
        };
        for ((price, short, entry), pct) in [(first, -3.0), (second, pct)] {
            let exit = GroupExitSettings {
                stop_loss_enabled: true,
                stop_loss_pct: pct,
                ..Default::default()
            };
            let arm = desk
                .queue_bare_stop(CORE, MARKET, price, entry, short, exit)
                .unwrap();
            arm.send((Instant::now(), Vec::new())).unwrap();
        }
        session
            .store_mut()
            .core_mut(CORE)
            .unwrap()
            .order_lines
            .update(&rows[..count], 0);
        let mut desk = StopDesk {
            state: &mut state,
            session: &session,
        };
        let (_, check) = desk.tick();
        if !conflict {
            assert!(check.is_empty());
            assert_eq!(
                desk.state.stops_at_fill.get(&(CORE, 1)).copied(),
                (count == 2).then_some(-3.0)
            );
            assert_eq!(desk.state.stops_at_fill.get(&(CORE, 2)), Some(&pct));
        } else {
            assert_eq!(check, [(CORE, MARKET.to_string())]);
            assert!(desk.state.stops_at_fill.is_empty());
        }
        assert_eq!(desk.state.pending_stops.is_empty(), count == 2 || conflict);
        assert!(desk.tick().1.is_empty());
    }
}

/// An accepted click must not claim an identical order from a replacement process.
#[test]
fn an_armed_stop_survives_a_link_drop_but_not_a_core_restart() {
    use crate::manual_trading::{StopDesk, tests::resting_buy};
    use moon_core::config::GroupExitSettings;
    use moon_core::feed::{ConnStatus, FeedMsg};
    let mut session = session();
    session.store_mut().ensure(CORE);
    let buy = |uid| moon_core::feed::OrderRow {
        buy_price: 100.0,
        strat_id: 0,
        ..resting_buy(uid, MARKET)
    };
    session
        .store_mut()
        .core_mut(CORE)
        .unwrap()
        .order_lines
        .update(&[buy(1)], 0);
    let mut state = ManualTrading::default();
    let mut desk = StopDesk {
        state: &mut state,
        session: &session,
    };
    let exit = GroupExitSettings {
        stop_loss_enabled: true,
        stop_loss_pct: -3.0,
        ..Default::default()
    };
    // A rejected sibling must not disarm a click still waiting on settings.
    drop(desk.queue_bare_stop(CORE, MARKET, 100.0, 100.0, false, exit));
    let arm = desk
        .queue_bare_stop(CORE, MARKET, 100.0, 100.0, false, exit)
        .unwrap();
    assert!(desk.tick().1.is_empty());
    assert_eq!(desk.state.pending_stops.values().next().unwrap().len(), 1);
    // A matching order appeared while this click waited. It belongs to neither click.
    arm.send((Instant::now(), vec![2])).unwrap();
    drop(arm);
    let data = session.store_mut().core_mut(CORE).unwrap();
    data.order_lines.update(&[buy(1), buy(2)], 0);
    data.apply(FeedMsg::Status(ConnStatus::Disconnected));
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    let mut desk = StopDesk {
        state: &mut state,
        session: &session,
    };
    assert!(desk.tick().1.is_empty());
    assert!(!desk.state.pending_stops.is_empty());
    let data = session.store_mut().core_mut(CORE).unwrap();
    data.apply(FeedMsg::CoreProcessRestarted);
    data.order_lines.update(&[buy(3)], 0);
    let mut desk = StopDesk {
        state: &mut state,
        session: &session,
    };
    assert_eq!(desk.tick().1, [(CORE, MARKET.to_string())]);
    assert!(desk.state.pending_stops.is_empty());
    assert!(desk.state.stops_at_fill.is_empty());
}
