//! Deterministic monitor publications with separate names, amounts, errors and private ratios.

use super::*;
use crate::load_state::LoadState;
use days_model::{DayReport, DayRow};
use moon_core::config::CoreGroup;
use moon_core::db::{FailCode, QuoteBreakdown, QuoteCurrency, UsdtTotal, ValuationCoverage};
use moon_core::venue::CoreVenue;

/// Exercise each label producer, both load state machines and the narrow column layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scene {
    Core,
    Narrow,
    Groups,
    Exchanges,
    Percent,
    Split,
    SplitExchange,
    Days,
    StaleDays,
    EmptyDays,
    PendingDays,
    LoadingDays,
    FailedDays,
    Failed,
    Loading,
    NotReady,
    Incomparable,
    OutOfRange,
}

/// A local error can reveal both the file and arbitrary text from a driver.
fn failure(suffix: char) -> ReadFail {
    ReadFail::Failed {
        kind: FailKind::Busy,
        path: format!("FILE_{suffix}").into(),
        msg: format!("DETAIL_{suffix}").into(),
        operation: "read",
        code: FailCode::None,
    }
}

/// Keep an unvalued row beside a valued one. Their dates and trade counts are public.
fn days(cents: f64) -> DayReport {
    let money = |profit, orders| {
        let mut quotes = QuoteBreakdown::from_groups([(Some(1), profit, orders)]);
        quotes.traded_volume.eligible_orders = orders;
        quotes.with_valuation(ValuationCoverage {
            eligible_orders: orders,
            valued_orders: orders,
            unavailable_orders: 0,
            usdt: Some(UsdtTotal {
                profit,
                spent: None,
            }),
        })
    };
    DayReport {
        rows: vec![
            DayRow {
                date: jiff::civil::date(2024, 3, 10),
                quotes: money(81. + cents, 17),
            },
            DayRow {
                date: jiff::civil::date(2024, 3, 11),
                quotes: QuoteBreakdown::default(),
            },
        ],
        total: money(91. + cents, 19),
        core_uids: vec![1, 2],
        refreshed: "2024-04-02T12:00:00Z".parse().unwrap(),
    }
}

/// Retire the startup read before installing data so both draws see the same cached body.
pub(crate) fn window(
    scene: Scene,
    suffix: char,
    backend: Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    backend.update(cx, |b, _| {
        b.profit_monitor_window = Some(window.window_handle().downcast().unwrap());
        b.layout.profit_monitor_exchange_icons = Some(false);
    });
    cx.new(|cx| {
        let mut view = ProfitMonitorView::new(backend, window, cx);
        view.seq += 1;
        view.db_active = false;
        view.prefs = MonitorPrefs {
            group_sections: matches!(scene, Scene::Groups | Scene::Split),
            idle_cores: true,
            last_trade: scene != Scene::Narrow,
            exchange_icons: false,
            win_rate: true,
            profit_factor: true,
            ..Default::default()
        };
        view.live = LiveContext {
            core_names: [(1, format!("CORE_{suffix}")), (4, format!("IDLE_{suffix}"))].into(),
            core_groups: vec![CoreGroup {
                name: format!("TEAM_{suffix}"),
                cores: vec![1, 2],
            }],
            core_order: vec![1, 2, 3, 4],
            active: [1, 2, 3, 4].into(),
            configured_total: 4,
            configured_core_ids: [1, 2, 3, 4].into(),
            compact: [1].into(),
            venues: [
                (
                    1,
                    CoreVenue::identify(255, "", Some(&format!("VENUE_{suffix}"))),
                ),
                (2, CoreVenue::identify(3, "", None)),
                (3, CoreVenue::identify(13, &format!("DEX_{suffix}"), None)),
            ]
            .into(),
            ..Default::default()
        };
        view.group = if matches!(scene, Scene::Exchanges | Scene::SplitExchange) {
            GroupMode::Exchange
        } else {
            GroupMode::Core
        };
        let cents = match suffix {
            'A' => 0.21,
            'L' => 123_456.78,
            _ => 0.22,
        };
        let summary = ProfitMonitorSummary {
            cores: (1..=3)
                .map(|core_uid| ProfitMonitorCore {
                    core_uid,
                    report_name: format!("WIRE_{core_uid}_{suffix}"),
                    profit: 31. + cents,
                    last_profit: Some(41. + cents),
                    last_close: 100,
                    trades: 4,
                    wins: if suffix == 'A' { 3 } else { 2 },
                    win_sum: if suffix == 'A' { 22.5 } else { 20.25 },
                    loss_sum: 9.,
                    positive_spent: 51. + cents,
                    positive_orders: 1,
                })
                .collect(),
        };
        match scene {
            Scene::Split | Scene::SplitExchange => {
                view.data = ProfitLoadState::Split(QuoteBreakdown::from_groups([
                    (Some(1), 61. + cents, 12),
                    (Some(0), 71. + cents, 4),
                ]));
                view.currencies = vec![
                    ProfitMonitorCurrency {
                        currency: Some(QuoteCurrency::usdt()),
                        data: summary.clone(),
                    },
                    ProfitMonitorCurrency {
                        currency: None,
                        data: ProfitMonitorSummary {
                            cores: vec![summary.cores[0].clone()],
                        },
                    },
                ];
            }
            Scene::Days
            | Scene::StaleDays
            | Scene::EmptyDays
            | Scene::PendingDays
            | Scene::LoadingDays
            | Scene::FailedDays => {
                view.days_open = true;
                view.days_month = jiff::civil::date(2024, 3, 1);
                view.days_data = match scene {
                    Scene::FailedDays => LoadState::Failed(failure(suffix)),
                    Scene::PendingDays => LoadState::NotReady,
                    Scene::LoadingDays => LoadState::Loading { stale: None },
                    Scene::StaleDays => LoadState::Loading {
                        stale: Some(days(cents).into()),
                    },
                    Scene::EmptyDays => LoadState::Ready(
                        DayReport {
                            rows: Vec::new(),
                            ..days(cents)
                        }
                        .into(),
                    ),
                    _ => LoadState::Ready(days(cents).into()),
                };
            }
            Scene::Failed => {
                view.refresh_error = Some(failure(suffix));
                view.data = ProfitLoadState::Failed(failure(suffix));
            }
            Scene::Loading => {
                view.db_active = true;
                view.data = ProfitLoadState::Loading;
            }
            Scene::NotReady => view.data = ProfitLoadState::NotReady,
            Scene::Incomparable => view.data = ProfitLoadState::Failed(ReadFail::IncomparableQuote),
            Scene::OutOfRange => view.data = ProfitLoadState::Failed(ReadFail::PeriodOutOfRange),
            _ => {
                view.data = ProfitLoadState::Ready {
                    unit: Some(if scene == Scene::Percent {
                        ProfitUnit::Percent
                    } else {
                        ProfitUnit::Quote(QuoteCurrency::usdt())
                    }),
                    data: summary.into(),
                }
            }
        }
        view
    })
    .into()
}

/// Mount the monitor's own settings layer over an otherwise capturable table.
pub(crate) fn settings(backend: Entity<Backend>, host: &mut Window, cx: &mut App) -> AnyView {
    let view = window(Scene::Core, 'A', backend, host, cx);
    view.clone()
        .downcast::<ProfitMonitorView>()
        .unwrap_or_else(|_| panic!("monitor root"))
        .update(cx, |this, cx| {
            this.settings_open = true;
            cx.notify();
        });
    view
}
