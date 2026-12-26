//! The Mini App's reads: report, trades, strategies, core status and its balances, open orders.

use moon_core::db::CoreNamesExt;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::db::CoreNames;
use moon_core::feed::{
    AssetsSnapshot, ConnStatus, CoreSysStatus, TransferAssetsSnapshot, fault_keys,
};
use moon_core::session::balances::{AccountReading, BalanceFigures, aggregate_account_figures};
use moon_core::session::core_order::{CoreOrder, exchange_sections};
use moon_core::session::store::CoreData;
use moon_core::session::{BalanceState, CoreRunState};
use moon_core::telegram::report::ReportRequest;
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::{
    ChartCoreDto, CoinBalanceDto, CoinRefDto, CoreBalanceFigureDto, CoreStatusDto,
    CoreStrategiesDto, CoresDto, ExchangeBalanceDto, OrdersDto, ReportDto, ReportPeriodDto,
    StrategiesDto, StrategyDto, StrategyFolderDto, TradesDto,
};
use moon_core::util::fmt;

use super::dto::{
    STRATEGY_CONFIRM_WINDOW, balance_state_dto, balance_text, conn_of, core_quotes, order_draft,
    order_quote, report_dto, report_period, strategy_pending, trade_dto,
};
use super::read_clock::ReadClock;
use super::{mini_access, visible_cores};

use super::cache::{
    CachedOrders, CachedReport, CachedStrategies, CachedTrades, OrderCoreInputs, OrderValueInputs,
    OrdersInputs, ReportInputs, Reuse, StrategiesInputs, StrategyCoreInputs, StrategyWaitInputs,
    TradesInputs, Window, report_scope, reuse, valid_until_ms,
};
use crate::labels::section_label;
use crate::{HostKind, TgHost};

/// Read one period off the owner thread, then re-check the grant before replying.
///
/// A finished read answers again within the cache TTL, and past it while its inputs are
/// unchanged (`super::cache`), so a request that already received `504` can still pick the result
/// up — but only while the stored admission grant still equals this chat's current one. A
/// mismatch drops the entry instead of serving it. A request without a valid cache hit while a
/// read is in flight is `Busy`, even for the same period.
pub(super) fn mini_report(
    host: &mut dyn TgHost,
    chat_id: i64,
    period: ReportPeriodDto,
    reply: SyncSender<Result<ReportDto, MiniAppApiError>>,
) {
    let Some(access) = mini_access(host, chat_id) else {
        let _ = reply.try_send(Err(MiniAppApiError::Rejected));
        return;
    };
    // Taken before anything is read: a commit that lands while the read runs moves the revision
    // past the one the answer is filed under, so that answer is read again rather than kept.
    let revision = host.report_revision();
    let zone = host.report_zone();
    let now = moon_core::util::time::now_unix_secs() as i64;
    // Same `Period` values the Today / Yesterday / Month / Last month buttons construct.
    let request = ReportRequest::new(report_period(period), false);
    let bounds = request.bounds(now, &zone);
    let Some(deadline) = valid_until_ms(period, now, &zone) else {
        let _ = reply.try_send(Err(MiniAppApiError::ReadFailed));
        return;
    };
    let scope = report_scope(&access, &zone);
    let order = CoreOrder::new(host.config());
    let names = CoreNames::from_servers(&host.config().servers);
    let venues = host.session().core_venues().clone();
    let window = bounds.and_then(|(from, to)| Window::of(from, to, now, &zone));
    let inputs = revision.zip(window).map(|(revision, window)| ReportInputs {
        revision,
        window,
        zone: zone.clone(),
        locale: rust_i18n::locale().to_string(),
        names: names.clone(),
        venues: venues.clone(),
        order: order.clone(),
    });
    let verdict = match &host.state().mini_report_last {
        Some(cached) => reuse(
            cached.chat == chat_id
                && cached.period == period
                && cached.dto.valid_until_ms == deadline
                && cached.report.zone == zone,
            cached.at.elapsed(),
            cached.access == access,
            cached.inputs.as_ref(),
            inputs.as_ref(),
        ),
        None => Reuse::Read,
    };
    match verdict {
        Reuse::Serve => {
            if let Some(cached) = &host.state().mini_report_last {
                let _ = reply.try_send(Ok(cached.dto.clone()));
            }
            return;
        }
        Reuse::Rebuild => {
            if let (Some(cached), Some((_, to))) = (&host.state().mini_report_last, bounds) {
                // The rows as read, answered with the window's end as a read now would carry it.
                let mut report = cached.report.clone();
                report.to = to;
                let _ = reply.try_send(report_dto(report, scope, deadline));
            }
            return;
        }
        Reuse::Drop => host.state_mut().mini_report_last = None,
        Reuse::Refresh | Reuse::Read => {}
    }
    if host.state().mini_report_pending {
        let _ = reply.try_send(Err(MiniAppApiError::Busy));
        return;
    }
    let Some((from, to)) = bounds else {
        let _ = reply.try_send(Err(MiniAppApiError::ReadFailed));
        return;
    };
    let read_access = access.clone();
    let ends_now = window.is_some_and(Window::ends_now);
    host.state_mut().mini_report_pending = true;
    let mut clock = ReadClock::start("/api/report");
    host.spawn(Box::new(move || {
        clock.step("queue");
        let result = crate::report::read_mini_report(
            from,
            to,
            &zone,
            order,
            &names,
            venues,
            read_access,
            ends_now,
            &mut clock,
        );
        Box::new(move |host: &mut dyn TgHost| {
            clock.step("owner");
            clock.finish();
            host.state_mut().mini_report_pending = false;
            if mini_access(host, chat_id).as_ref() != Some(&access) {
                host.state_mut().mini_report_last = None;
                let _ = reply.try_send(Err(MiniAppApiError::Rejected));
                return;
            }
            match result {
                Ok(report) => match report_dto(report.clone(), scope, deadline) {
                    Ok(dto) => {
                        let rows_after_to = report.rows_after_to;
                        // The captions were drawn during the read: a language switched meanwhile
                        // leaves them in neither language the key could name.
                        let locale = rust_i18n::locale().to_string();
                        let inputs = inputs.filter(|inputs| {
                            inputs.window.holds(rows_after_to) && inputs.locale == locale
                        });
                        host.state_mut().mini_report_last = Some(CachedReport {
                            chat: chat_id,
                            period,
                            access,
                            at: Instant::now(),
                            inputs,
                            report,
                            dto: dto.clone(),
                        });
                        let _ = reply.try_send(Ok(dto));
                    }
                    Err(error) => {
                        let _ = reply.try_send(Err(error));
                    }
                },
                Err(_) => {
                    let _ = reply.try_send(Err(MiniAppApiError::ReadFailed));
                }
            }
        })
    }));
}

/// One read of the latest closed trades: whose it is, and everything it is computed from.
struct TradesRead {
    chat: i64,
    access: TelegramReportAccess,
    zone: jiff::tz::TimeZone,
    names: CoreNames,
    inputs: Option<TradesInputs>,
}

impl TradesRead {
    /// The read `chat` is admitted to now, `None` when it is admitted to none.
    fn of(host: &dyn TgHost, chat: i64) -> Option<Self> {
        let access = mini_access(host, chat)?;
        // Before the read, for the same reason as in `mini_report`.
        let revision = host.report_revision();
        let zone = host.report_zone();
        let names = CoreNames::from_servers(&host.config().servers);
        let inputs = revision.map(|revision| TradesInputs {
            revision,
            zone: zone.clone(),
            names: names.clone(),
        });
        Some(Self {
            chat,
            access,
            zone,
            names,
            inputs,
        })
    }

    /// Read off the owner thread, then re-check the grant before keeping or answering the rows.
    ///
    /// Args:
    ///     reply: The request waiting for this read; `None` when its page already has an answer,
    ///         or nobody asked yet.
    fn start(self, host: &mut dyn TgHost, reply: Option<SyncSender<TradesAnswer>>) {
        let Self {
            chat,
            access,
            zone,
            names,
            inputs,
        } = self;
        let answer = move |result: TradesAnswer| {
            if let Some(reply) = &reply {
                let _ = reply.try_send(result);
            }
        };
        let read_access = access.clone();
        host.state_mut().mini_trades_pending = true;
        let mut clock = ReadClock::start("/api/trades");
        host.spawn(Box::new(move || {
            clock.step("queue");
            let read_at = Instant::now();
            let result = crate::report::read_mini_trades(
                &zone,
                read_access,
                names,
                crate::report::MINI_TRADES_LIMIT,
                None,
                &mut clock,
            );
            Box::new(move |host: &mut dyn TgHost| {
                clock.step("owner");
                clock.finish();
                host.state_mut().mini_trades_pending = false;
                if mini_access(host, chat).as_ref() != Some(&access) {
                    host.state_mut().mini_trades_last = None;
                    answer(Err(MiniAppApiError::Rejected));
                    return;
                }
                match result {
                    Ok(trades) => {
                        let dto = trades_dto(&*host, &zone, &trades, read_at.elapsed());
                        host.state_mut().mini_trades_last = Some(CachedTrades {
                            chat,
                            access,
                            at: Instant::now(),
                            read_at,
                            inputs,
                            trades,
                            dto: dto.clone(),
                        });
                        answer(Ok(dto));
                    }
                    Err(_) => answer(Err(MiniAppApiError::ReadFailed)),
                }
            })
        }));
    }
}

/// What the Trades tab is answered with.
type TradesAnswer = Result<TradesDto, MiniAppApiError>;

/// Answer the Trades tab from the last finished read, reading again when it may have moved.
///
/// Within the cache TTL, and past it while its inputs are unchanged, the held list is the answer.
/// Past that it still answers the same chat and grant at once, with its age, and one read runs
/// behind it for the page's next poll; when that read fails, the list stays, its age grows and the
/// next request tries again. A request waits for a read only when there is no list of its own to
/// show: a failure is then `ReadFailed`, never an empty list, and it is `Busy` while another read
/// is in flight.
pub(super) fn mini_trades(host: &mut dyn TgHost, chat_id: i64, reply: SyncSender<TradesAnswer>) {
    let Some(read) = TradesRead::of(host, chat_id) else {
        let _ = reply.try_send(Err(MiniAppApiError::Rejected));
        return;
    };
    let mut refresh = false;
    if let Some(cached) = &host.state().mini_trades_last {
        let verdict = reuse(
            cached.chat == chat_id,
            cached.at.elapsed(),
            cached.access == read.access,
            cached.inputs.as_ref(),
            read.inputs.as_ref(),
        );
        // The same rows built again: their strategy names, exchanges and "today" are read from
        // live state, as a new read would read them.
        let rebuilt = |age| trades_dto(&*host, &read.zone, &cached.trades, age);
        let held = match verdict {
            Reuse::Serve => Some(TradesDto {
                age_ms: age_ms(cached.read_at.elapsed()),
                ..cached.dto.clone()
            }),
            // Nothing moved since the read, so these are the rows as of now.
            Reuse::Rebuild => Some(rebuilt(Duration::ZERO)),
            Reuse::Refresh => {
                refresh = true;
                Some(rebuilt(cached.read_at.elapsed()))
            }
            Reuse::Drop | Reuse::Read => None,
        };
        if let Some(dto) = held {
            let _ = reply.try_send(Ok(dto));
            if refresh && !host.state().mini_trades_pending {
                read.start(host, None);
            }
            return;
        }
        if verdict == Reuse::Drop {
            host.state_mut().mini_trades_last = None;
        }
    }
    if host.state().mini_trades_pending {
        let _ = reply.try_send(Err(MiniAppApiError::Busy));
        return;
    }
    read.start(host, Some(reply));
}

/// Read the trades once per start of the station's bot, so the first opening of the tab after a
/// restart already has an answer. The list held is one chat's: the owner's, or the first paired
/// chat's when there is no owner.
///
/// Waits, tick by tick, for the cores, the Mini App switch and a paired chat; an opening that came
/// first has done the same read, and a failed one is left to the first opening.
pub(crate) fn warm_trades(host: &mut dyn TgHost) {
    if host.state().mini_trades_warmed
        || host.state().mini_trades_pending
        || host.kind() != HostKind::Station
        || host.config().servers.is_empty()
    {
        return;
    }
    let telegram = &host.config().telegram;
    let chat = telegram
        .owner()
        .or_else(|| telegram.authorized_chat_ids.first().copied());
    let Some(read) = chat.and_then(|chat| TradesRead::of(host, chat)) else {
        return;
    };
    host.state_mut().mini_trades_warmed = true;
    if host.state().mini_trades_last.is_none() {
        read.start(host, None);
    }
}

/// An age as the page is sent it.
fn age_ms(age: Duration) -> u64 {
    u64::try_from(age.as_millis()).unwrap_or(u64::MAX)
}

/// The Trades tab's answer for rows read from the report, with the page's fields from live state.
fn trades_dto(
    host: &dyn TgHost,
    zone: &jiff::tz::TimeZone,
    trades: &[crate::report::MiniTrade],
    age: Duration,
) -> TradesDto {
    let now_secs = moon_core::util::now_unix_ms_i64() / 1000;
    let quotes = core_quotes(&host.config().servers);
    let mut markets = std::collections::HashMap::new();
    TradesDto {
        trades: trades
            .iter()
            .map(|trade| trade_dto(host, &quotes, &mut markets, zone, now_secs, trade))
            .collect(),
        limit: u32::try_from(crate::report::MINI_TRADES_LIMIT).unwrap_or(u32::MAX),
        age_ms: age_ms(age),
    }
}

/// Capture every display and revision input of a Strategies response.
pub(super) fn strategies_inputs(
    store: &moon_core::session::CoreStore,
    listed: &[(u64, String, String)],
    wanted: &HashMap<(u64, u64), (bool, Instant, u64, u64)>,
    now: Instant,
) -> StrategiesInputs {
    let cores = listed
        .iter()
        .map(|(id, name, exchange)| {
            let data = store.core(*id);
            StrategyCoreInputs {
                core: *id,
                name: name.clone(),
                exchange: exchange.clone(),
                orders_revision: data.map_or(0, |data| data.orders_table_rev),
                strategies_revision: data.map_or(0, |data| data.strategies_rev),
                acknowledgement_revision: data.map_or(0, |data| data.strategies_ack_rev),
                activity_revision: data.map_or(0, |data| data.strategies_running_rev),
            }
        })
        .collect();
    let mut wanted: Vec<_> = wanted
        .iter()
        .map(|(&(core, strategy), entry)| StrategyWaitInputs {
            core,
            strategy,
            entry: *entry,
            timed_out: now.saturating_duration_since(entry.1) >= STRATEGY_CONFIRM_WINDOW,
        })
        .collect();
    wanted.sort_by_key(|entry| (entry.core, entry.strategy));
    StrategiesInputs { cores, wanted }
}

/// Build Strategies in the existing row order, using a map only for folder membership.
pub(super) fn build_strategies(
    store: &moon_core::session::CoreStore,
    listed: &[(u64, String, String)],
    wanted: &HashMap<(u64, u64), (bool, Instant, u64, u64)>,
    can_control: bool,
    now: Instant,
) -> StrategiesDto {
    let mut cores = Vec::with_capacity(listed.len());
    for (id, name, exchange) in listed {
        let mut folders: Vec<StrategyFolderDto> = Vec::new();
        if let Some(data) = store.core(*id) {
            let coins = strategy_coins(data);
            let mut folder_slots: HashMap<String, usize> = HashMap::new();
            for row in &data.strategies {
                let names = moon_core::feed::strategy_path::split_path(&row.folder_path);
                let path = moon_core::feed::strategy_path::join_path(&names);
                let entry = wanted.get(&(*id, row.id));
                let pending = entry.and_then(|entry| {
                    strategy_pending(
                        *entry,
                        data.strategies_ack_rev,
                        data.strategies_rev,
                        row.checked,
                        now,
                    )
                });
                let strategy = StrategyDto {
                    id: row.id,
                    name: row.name.clone(),
                    kind: row.kind.clone(),
                    checked: row.checked,
                    active: row.active,
                    wanted: pending.and(entry.map(|(wanted, ..)| *wanted)),
                    pending,
                    coins: coins.get(&row.id).cloned().unwrap_or_default(),
                };
                if let Some(&slot) = folder_slots.get(&path) {
                    folders[slot].strategies.push(strategy);
                } else {
                    folder_slots.insert(path.clone(), folders.len());
                    // Decoded once per folder, by MoonProto, so the page parses no path.
                    let keys = moon_core::feed::strategy_path::path_prefixes(&path);
                    folders.push(StrategyFolderDto {
                        path,
                        names,
                        keys,
                        strategies: vec![strategy],
                    });
                }
            }
        }
        cores.push(CoreStrategiesDto {
            core: *id,
            core_name: name.clone(),
            exchange: exchange.clone(),
            folders,
        });
    }
    StrategiesDto { cores, can_control }
}

/// Strategies of the chat's cores, grouped by folder, with active coins and pending toggles.
///
/// Confirmed, vanished and settled toggle entries are dropped from the pending map first. An
/// unchanged poll answers from the cached DTO, including the pending-to-timed-out time boundary.
pub(super) fn mini_strategies(
    host: &mut dyn TgHost,
    chat_id: i64,
) -> Result<StrategiesDto, MiniAppApiError> {
    let access = mini_access(host, chat_id).ok_or(MiniAppApiError::Rejected)?;
    let can_control = matches!(access, TelegramReportAccess::Owner);
    prune_mini_strategy_wanted(host);
    let listed = visible_cores(host, &access);
    let now = Instant::now();
    let inputs = strategies_inputs(
        host.session().store(),
        &listed,
        &host.state().mini_strategy_wanted,
        now,
    );
    if let Some(dto) = host
        .state()
        .mini_strategies_last
        .as_ref()
        .and_then(|cached| {
            (cached.chat == chat_id && cached.access == access && cached.inputs == inputs)
                .then(|| cached.dto.clone())
        })
    {
        return Ok(dto);
    }
    let dto = build_strategies(
        host.session().store(),
        &listed,
        &host.state().mini_strategy_wanted,
        can_control,
        now,
    );
    host.state_mut().mini_strategies_last = Some(CachedStrategies {
        chat: chat_id,
        access,
        inputs,
        dto: dto.clone(),
    });
    Ok(dto)
}

/// Format this core's indexed active orders, keeping strategy coin lists stable and unique.
pub(super) fn strategy_coins(data: &CoreData) -> HashMap<u64, Vec<CoinRefDto>> {
    let mut coins: HashMap<u64, Vec<CoinRefDto>> = HashMap::new();
    for (strategy, positions) in data.order_index.strategies() {
        let values = coins.entry(strategy).or_default();
        values.extend(positions.iter().map(|&position| {
            let order = &data.orders[position];
            CoinRefDto {
                coin: order.coin.clone(),
                market: order.market.clone(),
            }
        }));
    }
    for values in coins.values_mut() {
        values.sort_by(|a, b| a.market.cmp(&b.market).then(a.coin.cmp(&b.coin)));
        values.dedup_by(|a, b| a.market == b.market);
        values.sort_by(|a, b| a.coin.cmp(&b.coin).then(a.market.cmp(&b.market)));
    }
    coins
}

/// Drop toggle entries whose strategy is gone or whose state [`strategy_pending`] settled.
fn prune_mini_strategy_wanted(host: &mut dyn TgHost) {
    // Taken out and put back: the store and the map both live behind `host`.
    let mut wanted = std::mem::take(&mut host.state_mut().mini_strategy_wanted);
    {
        let store = host.session().store();
        let now = Instant::now();
        wanted.retain(|&(core, id), entry| {
            let Some(data) = store.core(core) else {
                return false;
            };
            let Some(row) = data.strategies.iter().find(|row| row.id == id) else {
                return false;
            };
            strategy_pending(
                *entry,
                data.strategies_ack_rev,
                data.strategies_rev,
                row.checked,
                now,
            )
            .is_some()
        });
    }
    host.state_mut().mini_strategy_wanted = wanted;
}

/// The core-list version cell: the dotted build, plus a non-empty letter.
///
/// Args:
///     core: The store record for one core.
///
/// Returns:
///     `Some("7.71 R3")` when the core reported a number, else `None`. A release (`Some("")`)
///     and an older core (`None`) both print the bare number.
pub(super) fn core_list_version(core: &CoreData) -> Option<String> {
    core.server_version
        .map(|v| fmt::core_build_named(v, core.server_version_suffix.as_deref()))
}

/// Without a recorded fault the page shows the connection state, including startup progress.
pub(super) fn core_list_fault(core: &CoreData) -> Option<String> {
    let fault = core.fault.as_ref()?;
    let verdict = moon_core::feed::diagnose(&core.status, Some(fault), &core.startup)?;
    Some(crate::t!(fault_keys::failure_short_key(&verdict.class)).to_string())
}

/// Core status and balances in canonical order. Only the owner follows pending cancellations.
///
/// The grand total and each exchange section use [`aggregate_account_figures`] over those same
/// cores, so a stale figure counts and an awaiting or unpriced one does not. They add up the
/// exchange wallets the cores report ([`CoreData::account_reading`]), while a core's own row
/// keeps its trading balance. `total_text` is empty when nothing was counted.
pub(super) fn mini_cores(host: &dyn TgHost, chat_id: i64) -> Result<CoresDto, MiniAppApiError> {
    let access = mini_access(host, chat_id).ok_or(MiniAppApiError::Rejected)?;
    let can_control = matches!(access, TelegramReportAccess::Owner);
    let listed = visible_cores(host, &access);
    let store = host.session().store();
    let venues = host.session().core_venues();
    let mut cores = Vec::with_capacity(listed.len());
    let mut account_rows = Vec::with_capacity(listed.len());
    for (id, name, exchange) in &listed {
        let data = store.core(*id);
        let run = data.map(CoreRunState::from_core).unwrap_or_default();
        let (status, sys, fault, reading, coins) = match data {
            Some(core) => {
                let reading = balance_reading(core);
                let coins = coin_rows(
                    &core.assets,
                    &core.transfer_assets,
                    &account_quote(host, *id),
                    reading,
                );
                (
                    core.status.clone(),
                    core.live_sys(),
                    core_list_fault(core),
                    reading,
                    coins,
                )
            }
            None => (
                ConnStatus::Disconnected,
                CoreSysStatus::default(),
                None,
                BalanceFigures {
                    state: BalanceState::Awaiting,
                    free: 0.0,
                    total: 0.0,
                },
                Vec::new(),
            ),
        };
        cores.push(CoreStatusDto {
            id: *id,
            name: name.clone(),
            exchange: exchange.clone(),
            conn: conn_of(&status),
            ping_ms: sys.round_trip_ms,
            exch_ping_ms: sys.order_api_latency_ms.map(u32::from),
            cpu_proc: sys.process_cpu_percent.map(f32::from),
            cpu_sys: sys.system_cpu_percent.map(f32::from),
            fault,
            trading: run.trading,
            auto_detect: run.auto_detect,
            // A filled long is also a buy. Count only the phases the command targets.
            pending_buys: (can_control && run.online)
                .then(|| crate::control::pending_buys(host, *id)),
            version: data.and_then(core_list_version),
            mem_mb: sys.used_memory_mb.map(u32::from),
            free_mem_mb: sys.free_physical_memory_mb.map(u32::from),
            balance: core_balance_figure(reading),
            coins,
        });
        let counted: AccountReading = data.map(CoreData::account_reading).unwrap_or_default();
        account_rows.push((*id, name.clone(), counted));
    }
    // Folds cores sharing one exchange account, exactly as the Assets footer does.
    let grand =
        aggregate_account_figures(host.session(), &host.config().servers, &account_rows).sum;
    let mut per_exchange = Vec::new();
    for (venue, members) in exchange_sections(
        listed
            .iter()
            .enumerate()
            .map(|(index, (id, _, _))| (index, venues.get(id))),
    ) {
        let rows: Vec<_> = members
            .iter()
            .map(|&index| account_rows[index].clone())
            .collect();
        let summed = aggregate_account_figures(host.session(), &host.config().servers, &rows).sum;
        per_exchange.push(ExchangeBalanceDto {
            exchange: section_label(venue),
            total: summed.total,
            total_text: summed.total.map(balance_text),
            counted: summed.counted,
            stale: summed.stale,
            excluded: summed.excluded,
        });
    }
    Ok(CoresDto {
        cores,
        can_control,
        total: grand.total,
        total_text: grand.total.map(balance_text).unwrap_or_default(),
        counted: grand.counted,
        stale: grand.stale,
        excluded: grand.excluded,
        per_exchange,
    })
}

/// One core's account balance as the Cores tab and the terminal's header read it: free and total
/// in USDT, with the store's trust state.
fn balance_reading(core: &CoreData) -> BalanceFigures {
    BalanceFigures {
        state: core.balance_state(),
        free: core.assets.global.free_usdt,
        total: core.assets.global.total_usdt,
    }
}

/// The core a market chart reads, named `name` as the chat's core list names it, with its
/// balance — the same figure its Cores row shows, so the two never disagree.
pub(super) fn chart_core(host: &dyn TgHost, core: u64, name: String) -> ChartCoreDto {
    let reading = host.session().store().core(core).map_or(
        BalanceFigures {
            state: BalanceState::Awaiting,
            free: 0.0,
            total: 0.0,
        },
        balance_reading,
    );
    ChartCoreDto {
        name,
        balance: core_balance_figure(reading),
    }
}

/// Free and total for one core. Empty text when the reading cannot be shown or summed.
///
/// Args:
///     reading: The core's balance figures, including the store's trust state.
///
/// Returns:
///     The figure a Cores row carries. Numbers are absent when [`BalanceFigures::usable`] is false.
fn core_balance_figure(reading: BalanceFigures) -> CoreBalanceFigureDto {
    let show = reading.usable();
    CoreBalanceFigureDto {
        state: balance_state_dto(reading.state),
        free: show.then_some(reading.free),
        total: show.then_some(reading.total),
        free_text: show
            .then_some(reading.free)
            .map(balance_text)
            .unwrap_or_default(),
        total_text: show
            .then_some(reading.total)
            .map(balance_text)
            .unwrap_or_default(),
    }
}

/// One coin before it becomes a DTO. Duplicate wallets of the same coin collapse into this.
struct CoinDraft {
    /// Display spelling, taken from the chosen source row.
    coin: String,
    /// Held quantity. Non-finite fields are zero before the max. For a market row this is
    /// the max of the absolute finite `qty_full` and `qty`. For a spot transfer wallet it is
    /// the max of the absolute finite `total` and `amount`. A market row whose result is zero
    /// is not a coin.
    qty: f64,
    /// USDT value of the chosen row. `0` means the rate is unknown.
    value_usdt: f64,
    /// Dust floor from the market row. A transfer wallet has none, so this stays `0`.
    min_lot_usd: f64,
}

/// Absolute held quantity. A non-finite field is zero, so it cannot win a compare.
///
/// Args:
///     value: One quantity field from a market row or a transfer wallet.
///
/// Returns:
///     `value.abs()` when `value` is finite, otherwise `0`.
fn finite_abs(value: f64) -> f64 {
    if value.is_finite() { value.abs() } else { 0.0 }
}

/// Positive finite USDT value used when comparing and showing a coin.
///
/// Args:
///     value_usdt: Row value in USDT.
///
/// Returns:
///     `value_usdt` when it is finite and positive, otherwise `0` (unpriced).
fn priced_usdt(value_usdt: f64) -> f64 {
    if value_usdt.is_finite() && value_usdt > 0.0 {
        value_usdt
    } else {
        0.0
    }
}

/// A priced holding smaller than its lot. A zero or non-finite value is an unknown rate, not dust.
///
/// Args:
///     value_usdt: Row value in USDT. Non-finite and non-positive values are unpriced.
///     min_lot_usd: Minimum sellable lot. `0` means unknown, so nothing is dust.
fn priced_dust(value_usdt: f64, min_lot_usd: f64) -> bool {
    let value = priced_usdt(value_usdt);
    value > 0.0 && value < min_lot_usd
}

/// Quote currency used when the asset snapshot has no `base_currency`.
///
/// The desktop assets table uses the core's configured market quote for that fallback, and
/// `USDT` when the core is not in the server list. An unrecognized market yields an empty
/// string, which hides no wallet.
fn account_quote(host: &dyn TgHost, id: u64) -> String {
    host.config()
        .servers
        .iter()
        .find(|server| server.id == id)
        .map(|server| moon_core::symbol::resolve_quote(&server.market))
        .unwrap_or_else(|| "USDT".to_string())
}

/// Coin rows for one core. One row per coin. A positive finite value is a number only when
/// `reading` is usable.
///
/// Coin-margined wallets repeat the same coin once per contract. Those rows collapse to the
/// one with the larger held quantity, then the larger finite value. Values are not summed.
/// A non-finite quantity is zero before that compare. A market row whose held quantity is
/// zero is skipped, so a position-only futures market is not a coin. A row is dust only when
/// its value is finite, positive, and strictly below `min_lot_usd`. A zero or non-finite
/// value stays and is unpriced. The coin set is recorded before dust is dropped, so a priced
/// dust market coin is not added again from a spot transfer wallet. Quote-currency market
/// rows stay: this list is the core's coins, not the desktop assets table. Spot transfer
/// wallets are added only for a spot account, and only for coins that had no positive-qty
/// market row. The account quote wallet is collateral and is not added. Unpriced rows keep
/// input order and follow every priced row. Priced rows of equal value keep input order.
///
/// Args:
///     assets: The core's asset snapshot.
///     transfer: The core's transfer wallets. Only `spot` is read, and only for a spot account.
///     quote_fallback: Quote used when `assets.base_currency` is empty. See [`account_quote`].
///     reading: The same core's balance figures. [`BalanceFigures::usable`] gates coin values.
///
/// Returns:
///     Coins sorted by USDT value descending, with unpriced rows last.
pub(super) fn coin_rows(
    assets: &AssetsSnapshot,
    transfer: &TransferAssetsSnapshot,
    quote_fallback: &str,
    reading: BalanceFigures,
) -> Vec<CoinBalanceDto> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut drafts: Vec<CoinDraft> = Vec::new();
    for row in &assets.rows {
        let key = row.coin.trim().to_ascii_uppercase();
        if key.is_empty() {
            continue;
        }
        let qty = finite_abs(row.qty_full).max(finite_abs(row.qty));
        if qty == 0.0 {
            continue;
        }
        if let Some(&at) = index.get(&key) {
            let draft = &mut drafts[at];
            let richer = qty > draft.qty
                || (qty == draft.qty
                    && priced_usdt(row.value_usdt) > priced_usdt(draft.value_usdt));
            if richer {
                draft.coin = row.coin.clone();
                draft.qty = qty;
                draft.value_usdt = row.value_usdt;
                draft.min_lot_usd = row.min_lot_usd;
            }
        } else {
            index.insert(key, drafts.len());
            drafts.push(CoinDraft {
                coin: row.coin.clone(),
                qty,
                value_usdt: row.value_usdt,
                min_lot_usd: row.min_lot_usd,
            });
        }
    }
    let mut seen: HashSet<String> = drafts
        .iter()
        .map(|draft| draft.coin.trim().to_ascii_uppercase())
        .collect();
    drafts.retain(|draft| !priced_dust(draft.value_usdt, draft.min_lot_usd));
    if !assets.futures_account {
        let base = assets.base_currency.trim();
        let quote = if base.is_empty() {
            quote_fallback.trim().to_ascii_uppercase()
        } else {
            base.to_ascii_uppercase()
        };
        for wallet in &transfer.spot {
            let key = wallet.currency.trim().to_ascii_uppercase();
            if key.is_empty() || seen.contains(&key) {
                continue;
            }
            if !quote.is_empty() && key == quote {
                continue;
            }
            seen.insert(key);
            drafts.push(CoinDraft {
                coin: wallet.currency.clone(),
                qty: finite_abs(wallet.total).max(finite_abs(wallet.amount)),
                value_usdt: wallet.value_usdt,
                min_lot_usd: 0.0,
            });
        }
    }
    let priced = reading.usable();
    let unpriced_word = crate::t!("telegram.mini_coin_unpriced").to_string();
    let mut rows: Vec<CoinBalanceDto> = drafts
        .into_iter()
        .map(|draft| {
            let show = priced && priced_usdt(draft.value_usdt) > 0.0;
            CoinBalanceDto {
                coin: draft.coin,
                qty_text: fmt::qty(draft.qty),
                value: show.then_some(draft.value_usdt),
                value_text: if show {
                    balance_text(draft.value_usdt)
                } else {
                    unpriced_word.clone()
                },
            }
        })
        .collect();
    rows.sort_by(|left, right| match (left.value, right.value) {
        (Some(left_value), Some(right_value)) => right_value.total_cmp(&left_value),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    rows
}

/// Capture order revisions, display fields, conversion rates and panic state without walking rows.
pub(super) fn orders_inputs(
    store: &moon_core::session::CoreStore,
    listed: &[(u64, String, String)],
    mut usd_rate: impl FnMut(u64, &str) -> Option<f64>,
    mut panic_armed: impl FnMut(u64, &str) -> bool,
) -> OrdersInputs {
    let cores = listed
        .iter()
        .map(|(id, name, exchange)| {
            let data = store.core(*id);
            let values = data
                .into_iter()
                .flat_map(|data| data.order_index.quote_markets())
                .map(|(quote, market)| OrderValueInputs {
                    usd_rate: usd_rate(*id, &order_quote(quote, market)),
                    panic_armed: panic_armed(*id, market),
                })
                .collect();
            OrderCoreInputs {
                core: *id,
                name: name.clone(),
                exchange: exchange.clone(),
                revision: data.map_or(0, |data| data.orders_table_rev),
                values,
            }
        })
        .collect();
    OrdersInputs {
        epoch: store.time_offset_epoch(),
        cores,
    }
}

/// Build drafts and closing identities from shared captures on the background executor.
pub(super) fn project_orders(
    captured: &[super::order_capture::CoreOrders],
    inputs: &OrdersInputs,
) -> (
    Vec<super::dto::OrderDraft>,
    super::order_handoff::PreparedSnapshots,
) {
    let mut snapshots = Vec::new();
    let mut orders = Vec::new();
    for core in captured {
        if let Some(input) = inputs.cores.iter().find(|input| input.core == core.core) {
            // OrderIndex captures these same distinct raw pairs in BTree order. Reconstruct
            // their lookup on the executor instead of allocating two strings per owner key.
            let keys: BTreeSet<_> = core
                .rows
                .iter()
                .map(|row| (row.quote.as_str(), row.market.as_str()))
                .collect();
            let values: HashMap<_, _> = keys.into_iter().zip(&input.values).collect();
            for order in core.rows.iter() {
                // Completed turns can remain in the current Orders response briefly; they are
                // still clickable and need the same closing identity as an open row.
                snapshots.push((core.core, super::order_handoff::OrderSnapshot::new(order)));
                let value = values.get(&(order.quote.as_str(), order.market.as_str()));
                orders.push(order_draft(
                    core.core,
                    core.name.clone(),
                    core.exchange.clone(),
                    order,
                    |_| value.and_then(|value| value.usd_rate),
                    value.is_some_and(|value| value.panic_armed),
                ));
            }
        }
    }
    (orders, snapshots.into_iter().collect())
}

/// Open orders for the chat's cores. `can_control` is true only for the owner.
pub(super) fn mini_orders(
    host: &mut dyn TgHost,
    chat_id: i64,
    reply: SyncSender<Result<OrdersDto, MiniAppApiError>>,
) {
    let Some(access) = mini_access(host, chat_id) else {
        let _ = reply.try_send(Err(MiniAppApiError::Rejected));
        return;
    };
    let can_control = matches!(access, TelegramReportAccess::Owner);
    let listed = visible_cores(host, &access);
    let source = host.session().market_source();
    let inputs = orders_inputs(
        host.session().store(),
        &listed,
        |core, quote| source.currency_usd_rate(core, quote),
        |core, market| host.is_panic_armed(core, market),
    );
    if let Some(dto) = host.state().mini_orders_last.as_ref().and_then(|cached| {
        (cached.chat == chat_id && cached.access == access && cached.inputs == inputs)
            .then(|| cached.dto.clone())
    }) {
        let _ = reply.try_send(Ok(dto));
        return;
    }
    if host.state().mini_orders_pending {
        let _ = reply.try_send(Err(MiniAppApiError::Busy));
        return;
    }
    let mut captures = std::mem::take(&mut host.state_mut().mini_order_captures);
    let captured = captures.capture(host.session().store(), &listed);
    host.state_mut().mini_order_captures = captures;
    let observed: Vec<_> = listed.iter().map(|(core, ..)| *core).collect();
    host.state_mut().mini_orders_pending = true;
    host.state_mut().mini_orders_generation = host.state().mini_orders_generation.wrapping_add(1);
    let generation = host.state().mini_orders_generation;
    let service = Arc::clone(&host.state().mini_chart_jobs);
    // Each admission drains the previous publication's retired handles. With one pending
    // Orders job, at most one completed response waits here; destruction runs on its executor.
    let retired = std::mem::take(&mut host.state_mut().mini_order_retired);
    host.spawn(Box::new(move || {
        drop(retired);
        let (drafts, snapshots) = project_orders(&captured, &inputs);
        let dto = OrdersDto {
            orders: drafts
                .into_iter()
                .map(super::dto::OrderDraft::render)
                .collect(),
            can_control,
        };
        Box::new(move |host: &mut dyn TgHost| {
            if !Arc::ptr_eq(&service, &host.state().mini_chart_jobs)
                || host.state().mini_orders_generation != generation
            {
                let _ = reply.try_send(Err(MiniAppApiError::Rejected));
                return;
            }
            host.state_mut().mini_orders_pending = false;
            if mini_access(host, chat_id).as_ref() != Some(&access) {
                let _ = reply.try_send(Err(MiniAppApiError::Rejected));
                return;
            }
            super::order_handoff::remember_order_snapshots(host.state_mut(), &observed, snapshots);
            let listed = visible_cores(host, &access);
            let source = host.session().market_source();
            let current = orders_inputs(
                host.session().store(),
                &listed,
                |core, quote| source.currency_usd_rate(core, quote),
                |core, market| host.is_panic_armed(core, market),
            );
            // The reply is a valid snapshot of admission. A moving feed must not starve it;
            // only unchanged inputs permit caching it for the next poll.
            if current == inputs {
                host.state_mut().mini_orders_last = Some(CachedOrders {
                    chat: chat_id,
                    access,
                    inputs,
                    dto: dto.clone(),
                });
            }
            let _ = reply.try_send(Ok(dto));
        })
    }));
}
