//! Independently specified facts for full-file comparisons.

use super::*;
use crate::config::{Language, UiThemeMode, presets::PresetMode};
use crate::problem_report::{
    history::{EventKind, HistoryEvent},
    runs::{CrashRecord, Incident, OpenFreeze, Verdict},
};

/// Real and emulated counts are measured independently of visibility.
fn core(uid: u64) -> CoreFacts {
    let mut c = CoreFacts {
        uid,
        exchange: Some("Binance F".into()),
        link: Some(Link::Ready),
        ping_ms: Some(24),
        market_age: Age::Millis(100),
        compact: Some(false),
        build: Some("7.73 N8".into()),
        feed_on: Some(true),
        open: Some(1),
        emulator: Some(0),
        ..Default::default()
    };
    c.history.last_order_set_ms = Some(CLICK - 400);
    if uid == 3 {
        c.exchange = Some("Bybit F".into());
        c.since_ms = Some(CLICK - 120_000);
        c.ping_ms = Some(61);
        c.market_age = Age::Millis(400);
        c.compact = Some(true);
        c.history.last_order_set_ms = Some(CLICK - 600);
        c.open = Some(7);
        c.emulator = Some(2);
    } else if uid == 4 {
        c.exchange = Some("Gate F".into());
        c.link = Some(Link::Silent);
        c.since_ms = Some(CLICK - 360_000);
        c.ping_ms = None;
        c.market_age = Age::Millis(360_000);
        c.compact = None;
        c.build = Some("7.72".into());
        c.history.last_order_set_ms = Some(CLICK - 360_000);
        c.open = None;
        c.emulator = None;
    }
    c
}

/// Distinguish an invalid time window from a recoverable exchange refusal.
fn deal(bad_time: bool) -> Origin {
    let trade = Trade {
        newrecid: Some(67291),
        report_uid: (!bad_time).then_some(72345189067234),
        order: Order {
            chart_market: None,
            copy: None,
            uid: 3,
            coin: Some("SOL".into()),
            task: Some(48190),
            side: Some(Side::Long),
            strategy: Some(1),
        },
        opened: Some(if bad_time {
            at(11, 6, 28)
        } else {
            at(10, 56, 27)
        }),
        closed: Some(at(11, 6, 27)),
        offset_secs: Some(0),
    };
    let display = if bad_time {
        DealDisplay {
            failure: Some("время закрытия раньше времени открытия, показать нечего".into()),
            screen: Some("«У сделки некорректное время открытия или закрытия.»".into()),
            reason: Some("DegenerateWindow, повтор не поможет".into()),
            ..Default::default()
        }
    } else {
        DealDisplay {
            local_screen: None,
            failure: Some("биржа не отдала свечи, HTTP 503".into()),
            screen: Some("«Не удалось получить данные с биржи. Можно повторить.»".into()),
            candles: Some(
                "SOLUSDT, окно 04:56:27 .. 13:06:27, отказ на первой странице: HTTP 503".into(),
            ),
            ticks: Some(
                "загрузка включена; из архива ядра: пусто, спрошено до свечей и после".into(),
            ),
            reason: None,
        }
    };
    Origin::Deal { trade, display }
}

/// The first frames belong to the unwinder and handler. Only Windows records the instruction.
pub(super) fn crash(case: &str) -> CrashFacts {
    let linux = case == "linux";
    let at = at(11, 19, 40);
    let mut crash = CrashRecord {
        id: "run".into(),
        ..Default::default()
    };
    if case == "panic" {
        crash.panics.push(Incident {
            at,
            thread: Some("main".into()),
            location: Some("moon-ui-gpui/src/panels/report/rows.rs:218:31".into()),
            text: Some("index out of bounds".into()),
            frames: vec!["moonterminal moonterminal::panels::report::rows::cell".into()],
            ..Default::default()
        });
        crash.count = 1;
    } else {
        let process = if linux {
            "rss_mb=6812"
        } else {
            "working_set=6812MiB (peak 6812MiB) commit=7204MiB handles=2140 user_objects=412 gdi_objects=388"
        };
        crash.native = Some(Incident {
            at,
            thread: Some(0x2B1Cu32.to_string()),
            code: Some(if linux { 11u32 } else { 0xC0000005 }.to_string()),
            address: Some(if linux { 0xA8C40 } else { 0x7FF6A1BA4F2Cu64 }.to_string()),
            location: (!linux).then(|| "moonterminal+0x1A4F2C".into()),
            frames: vec![
                "moonterminal +0xC1180".into(),
                "moonterminal +0xC1534".into(),
                "moonterminal +0x1A4F2C".into(),
            ],
            process: Some(process.into()),
            dump: Some("written".into()),
            ..Default::default()
        });
    }
    CrashFacts {
        crash,
        run: Some(run()),
        platform: if linux {
            crash_text::Platform::Posix
        } else {
            crash_text::Platform::Windows
        },
        posix_system: linux.then_some(PosixSystem::Linux),
        main_thread: Some(true),
    }
}

/// Freeze start and last heartbeat are different times, both before the new launch.
pub(super) fn case(name: &str) -> ReportInput {
    let mut i = input();
    let linux = name == "linux";
    i.system = SystemFacts {
        build: Some("1a41606af".into()),
        release_base: Some("v0.74.1".into()),
        moon_ui: Some("1f19995".into()),
        uptime_ms: Some(18_720_000),
        os: Some(
            if linux {
                "Ubuntu 24.04, X11"
            } else {
                "Windows 11 Pro 26300"
            }
            .into(),
        ),
        threads: Some(16),
        ram_mb: Some(32768),
        screens: vec![
            Screen {
                pixels: Some((2560, 1440)),
                scale: Some(1.25),
                main: Some(true),
            },
            Screen {
                pixels: Some((1920, 1080)),
                scale: Some(1.0),
                main: Some(false),
            },
        ],
        cpu_percent: Some(3),
        total_cpu_percent: Some(9),
        gpu_percent: (!linux).then_some(11),
        rss_mb: Some(1434),
        fps: Some(60),
        windows: vec![Window::Main {
            mode: PresetMode::Manual,
            layout: Layout::Scalping,
        }],
        theme: Some(UiThemeMode::Light),
        language: Some(Language::Ru),
        font_percent: Some(100),
        diagnostics: Some(false),
        crashes_in_day: CrashCount::Exact(0),
        omitted_freezes: 0,
    };
    let mut c = core(match name {
        "silent" | "fault" => 4,
        "deal" | "badtime" | "waiting" | "hidden" | "compact" | "second" | "order" | "trade"
        | "core_log" => 3,
        _ => 1,
    });
    i.words = "на ядре стоят ордера, а в терминале половины нет".into();
    match name {
        "core_log" => {
            let mut source = crate::problem_report::tests::source(3, "CORE_A", &mut run());
            source.clock.offset_secs = Some(10_800);
            i.logs.cores.push(source);
            c.drops.complete_from_ms = Some(CLICK - 1_800_000);
            c.drops.count = 1;
            c.drops.drops.push(LinkDrop {
                lost_ms: at(11, 19, 40),
                back_ms: Some(at(11, 19, 51)),
                ended_ms: None,
            });
            c.since_ms = Some(at(11, 19, 51));
        }
        "empty" => i.words = " \n ".into(),
        "deal" | "badtime" => {
            i.words = "сделка не открывается, пишет ошибку".into();
            i.origin = deal(name == "badtime");
        }
        "order" => {
            i.origin = Origin::OrderRow {
                order: Order {
                    chart_market: None,
                    copy: None,
                    uid: 3,
                    coin: Some("SUI".into()),
                    task: Some(48201),
                    side: Some(Side::Buy),
                    strategy: Some(2),
                },
                price: Some(3.812),
                state: Some(OrderState::Entry {
                    phase: "BuySet",
                    percent: 0.,
                }),
            };
            c.loss_percent = Some(7);
            i.table = Some(TableFacts {
                in_press_window: None,
                copy: None,
                detached: Some(false),
                rows: vec![TableRow {
                    uid: 3,
                    shown: Some(3),
                    hidden: Some(0),
                    ..Default::default()
                }],
                all_cores: Some(true),
                own_group: Some(false),
                kind: Some(OrderKind::All),
                coin_mask: Some(false),
                strategy_mask: Some(false),
                source: Some(OrderSource::All),
                current_market: Some(false),
            });
        }
        "trade" => {
            let Origin::Deal { mut trade, .. } = deal(false) else {
                unreachable!()
            };
            trade.opened = Some(at(10, 56, 27) - 86_400_000);
            trade.closed = Some(at(11, 6, 27) - 86_400_000);
            i.origin = Origin::TradeRow(trade);
        }
        "fault" => {
            i.origin = Origin::CoreFault {
                uid: 4,
                reason: Some("core_status.fault.short.no_response".into()),
            };
        }
        "windows" | "linux" | "panic" => {
            let at = at(11, 19, 40);
            i.system.crashes_in_day = CrashCount::Exact(1);
            i.system.uptime_ms = Some(120_000);
            i.words = "открывал отчёт за год".into();
            i.origin = Origin::Crash { at };
            let mut facts = crash(name);
            if name == "windows" {
                facts
                    .run
                    .as_mut()
                    .unwrap()
                    .facts
                    .entries
                    .push(runs::Fact::LinkDrop {
                        uid: 4,
                        from: super::at(11, 16, 2),
                        to: None,
                        observation_ended: None,
                    });
                i.memory = vec![
                    MemorySample {
                        at: at - 600_000,
                        rss_mb: 1434,
                    },
                    MemorySample { at, rss_mb: 6963 },
                ];
                i.freezes.push(crate::problem_report::freezes::Freeze {
                    since: at - 9000,
                    end: at - 4300,
                    operation: Some("открытие вкладки «Отчёт»".into()),
                });
                i.survived_panics.push(Incident {
                    at: super::at(11, 2, 14),
                    location: Some(
                        "moon-ui-gpui/src/chartdx/data_state/clusters/worker.rs:93:17".into(),
                    ),
                    text: Some("attempt to divide by zero".into()),
                    ..Default::default()
                });
            }
            i.last_crash = Some(facts);
            i.logs = logs::LogRequest::ending_at(CLICK, &Verdict::Crash { at });
        }
        "frozen" => {
            i.words = "переключил пресет, и всё встало".into();
            i.system.uptime_ms = Some(120_000);
            let mut r = run();
            let since = at(11, 19, 2);
            r.start = at(6, 9, 50);
            r.last_alive = at(11, 19, 55);
            r.freeze = Some(OpenFreeze {
                since,
                operation: Some("смена пресета «Скальпинг»".into()),
            });
            i.logs = logs::LogRequest::ending_at(
                CLICK,
                &Verdict::Frozen {
                    since,
                    last_alive: r.last_alive,
                    operation: None,
                },
            );
            i.origin = Origin::Frozen {
                since,
                run: Box::new(r),
            };
        }
        "update" => i.system.uptime_ms = Some(1_020_000),
        "feed_off" => c.feed_on = Some(false),
        "waiting" => {
            c.history.complete_from_ms = Some(CLICK - 1_800_000);
            c.history.events.extend([
                HistoryEvent {
                    at_ms: at(11, 14, 2),
                    kind: EventKind::Waiting {
                        uid: 48201,
                        coin: "SUIUSDT".into(),
                        created_ms: None,
                    },
                },
                HistoryEvent {
                    at_ms: at(11, 19, 40),
                    kind: EventKind::Released {
                        uid: 48201,
                        coin: "SUIUSDT".into(),
                    },
                },
            ]);
            let mut waiting = vec![];
            for (uid, coin) in [(48204, "ENAUSDT"), (48207, "PNUTUSDT")] {
                waiting.push(WaitingOrder {
                    uid,
                    coin: coin.into(),
                });
                c.history.events.push(HistoryEvent {
                    at_ms: at(11, 19, 51),
                    kind: EventKind::Waiting {
                        uid,
                        coin: coin.into(),
                        created_ms: None,
                    },
                });
            }
            c.history.waiting = Some(Waiting {
                count: 2,
                emulator: 0,
                orders: waiting,
            });
        }
        "hidden" | "second" => {
            let detached = name == "second";
            i.table = Some(TableFacts {
                in_press_window: None,
                copy: None,
                detached: Some(detached),
                rows: vec![TableRow {
                    uid: 3,
                    shown: Some(3),
                    hidden: Some(2),
                    hidden_by: Some(Filter::Kind(OrderKind::Real)),
                    ..Default::default()
                }],
                all_cores: Some(true),
                own_group: Some(true),
                kind: Some(OrderKind::Real),
                coin_mask: Some(false),
                strategy_mask: Some(false),
                source: Some(OrderSource::All),
                current_market: Some(false),
            });
            if detached {
                i.origin = Origin::Hotkey {
                    window: Some(Window::Orders { grouped: true }),
                };
                i.system.windows.push(Window::Orders { grouped: true });
            } else {
                i.charts.push(Chart {
                    in_press_window: None,
                    copy: None,
                    core: 3,
                    retaken_ms: None,
                    absent: vec![],
                    coin: Some("SOL".into()),
                    updated_ms: Some(at(11, 20, 2)),
                });
            }
        }
        "compact" | "no_cores" | "no_disk" | "silent" => {}
        _ => panic!("unknown fixture"),
    }
    if name != "no_cores" {
        i.cores.push(c);
    }
    i
}
