//! Closed header inputs for the native region and its visitors in other rows.

use crate::{
    Backend,
    chrome::{controls::ControlHost, terminal_chrome::Ticker},
};
use gpui::{App, Entity};
use moon_core::config::presets::sections::bars::controls;
use std::{cell::OnceCell, rc::Rc};

/// Keep the instrument identity even when two tickers display the same price.
#[derive(PartialEq)]
struct Rate {
    core: u64,
    market: String,
    readout: Ticker,
}

/// The header reads market data and time between backend notifications.
#[derive(PartialEq)]
pub(crate) struct HeaderInputs {
    clock: (i64, Option<String>),
    ticker: Option<Rate>,
    mode: moon_core::config::WorkspaceMode,
    quiet: bool,
    expert: bool,
    update: crate::update::UpdateState,
    account: Option<Account>,
    no_cores: bool,
}

/// Inputs only present when the header addresses a single account.
#[derive(PartialEq)]
struct Account {
    core: u64,
    name: Option<String>,
    ready: bool,
    balance: Option<(moon_core::session::BalanceState, f64, f64)>,
    emulator: Option<bool>,
    market: Option<moon_core::venue::market::CoreMarket>,
    base: Option<String>,
    picker: bool,
    deployers: bool,
    strategies: Option<(u64, u64)>,
    manual: (bool, u64),
    unresolved: bool,
    named: bool,
    slots: Option<[moon_core::config::StratSlot; moon_core::config::MANUAL_STRAT_SLOTS]>,
}

impl HeaderInputs {
    /// Resolve a closed header from the same scope as a face in another row.
    pub(crate) fn read(
        group: &str,
        backend: &Entity<Backend>,
        ticker: Option<&(u64, String)>,
        cx: &App,
    ) -> Self {
        let b = backend.read(cx);
        let scoped = b.scoped_trade_core(group);
        let mode = b.workspace_mode(group);
        let cores = || {
            b.group_cores(group)
                .into_iter()
                .filter(|(id, _)| b.core_displayed_in_group(group, *id))
        };
        let account = scoped.map(|core| {
            let data = b.session.store().core(core);
            Account {
                core,
                name: cores().find(|(id, _)| *id == core).map(|(_, name)| name),
                ready: data.is_some_and(|d| d.status == moon_core::feed::ConnStatus::Ready),
                balance: data.map(|d| {
                    (
                        d.balance_state(),
                        d.assets.global.free_usdt,
                        d.assets.global.total_usdt,
                    )
                }),
                emulator: data
                    .and_then(|d| d.client_settings.as_ref())
                    .map(|s| s.emu_mode),
                market: b.session.core_market(core).cloned(),
                base: b.session.core_base(core).map(str::to_owned),
                picker: crate::chrome::market_badge::picker_available(Some(core), backend, cx),
                deployers: b.session.core_deployer_choices(core).is_some(),
                strategies: data.map(|d| (d.strategies_rev, d.schema_rev)),
                manual: b.manual_strat_state(core),
                unresolved: b.manual_strat_unresolved(core).is_some(),
                named: b.selected_manual_strategy_name(core).is_some(),
                slots: b.strat_slots(core),
            }
        });
        Self {
            clock: clock_inputs(b),
            ticker: ticker.map(|(id, market)| Rate {
                core: *id,
                market: market.clone(),
                readout: Ticker::read(ticker, b),
            }),
            mode,
            quiet: b.quiet_sleeping(),
            expert: b.core_settings_expert(),
            update: b.updater.read(cx).state(),
            account,
            no_cores: mode == moon_core::config::WorkspaceMode::Classic && cores().next().is_none(),
        }
    }
}

/// The clock advances even if no feed notification arrived.
fn clock_inputs(b: &Backend) -> (i64, Option<String>) {
    (
        moon_core::util::time::now_unix_ms_i64().div_euclid(1000),
        b.header_clock_zone().map(str::to_owned),
    )
}

/// Each placement compares only the part of the shared row snapshot it paints.
/// The clock, gear and quiet button need no account or market scan at all.
#[derive(PartialEq)]
pub(crate) enum Facts {
    Clock(i64, Option<String>),
    Gear(Option<u64>, bool),
    Quiet(bool),
    Header(Face),
}

/// A single allocation per row, regardless of how many copies it contains.
pub(crate) struct Face {
    key: Part,
    inputs: Rc<HeaderInputs>,
}

/// Only these controls need the account, updater or ticker portion of the row snapshot.
#[derive(PartialEq)]
enum Part {
    Core,
    Balance,
    TradeMode,
    Market,
    Strategy,
    Ticker,
    Update,
    Frame,
}

impl PartialEq for Face {
    /// Compare the identity of the target as well as the visible values. Two cores
    /// can have identical balances or strategy names and still route presses differently.
    fn eq(&self, other: &Self) -> bool {
        if self.key != other.key {
            return false;
        }
        let (a, b) = (&self.inputs, &other.inputs);
        match self.key {
            Part::Ticker => return a.ticker == b.ticker,
            Part::Frame => return a == b,
            Part::Update => return a.update == b.update,
            Part::Core if a.mode != b.mode || a.no_cores != b.no_cores => return false,
            _ => {}
        }
        let (Some(a), Some(b)) = (&a.account, &b.account) else {
            return a.account.is_none() && b.account.is_none();
        };
        a.core == b.core
            && match self.key {
                Part::Core => a.name == b.name && a.ready == b.ready,
                Part::Balance => a.balance == b.balance,
                Part::TradeMode => a.emulator == b.emulator,
                Part::Market => {
                    a.market == b.market
                        && a.base == b.base
                        && a.picker == b.picker
                        && a.deployers == b.deployers
                }
                Part::Strategy => {
                    a.strategies == b.strategies
                        && a.manual == b.manual
                        && a.unresolved == b.unresolved
                        && a.named == b.named
                        && a.slots == b.slots
                }
                _ => true,
            }
    }
}

/// Capture the native inputs of a relocated header control without borrowing the shell.
pub(in crate::chrome::controls) fn facts(
    inputs: &OnceCell<Rc<HeaderInputs>>,
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Facts {
    let b = backend.read(cx);
    let key = match control {
        "header.clock" => {
            let (second, zone) = clock_inputs(b);
            return Facts::Clock(second, zone);
        }
        controls::GEAR => {
            return Facts::Gear(b.scoped_trade_core(host.group), b.core_settings_expert());
        }
        "header.quiet" => return Facts::Quiet(b.quiet_sleeping()),
        controls::CORE => Part::Core,
        controls::MARKET => Part::Market,
        controls::TRADE_MODE => Part::TradeMode,
        controls::BALANCE => Part::Balance,
        controls::STRATEGY => Part::Strategy,
        controls::UPDATE => Part::Update,
        "header.ticker" => Part::Ticker,
        _ => Part::Frame,
    };
    let header = inputs.get_or_init(|| {
        Rc::new(HeaderInputs::read(
            host.group,
            backend,
            b.header_ticker().as_ref(),
            cx,
        ))
    });
    Facts::Header(Face {
        key,
        inputs: header.clone(),
    })
}
