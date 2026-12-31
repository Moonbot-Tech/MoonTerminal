//! Synthetic report states shared by the layout and native pixel checks.
use super::super::{
    model::{CoreName, LogIssue, Offer, Picture, Press, Preview, Update, Work},
    state::State,
};
use super::{
    CoverageState, Draft, Layer, MoonPalette, NoPicture, OrderState, Origin, Outcome, Platform,
    Report, Shot, Side, Source, attachments, design, fault, footer, inside, object, preview,
    readable, restore_fullscreen, warning,
};
use gpui::{
    AnyWindowHandle, ClipboardItem, Context, Modifiers, TestAppContext, TextRun, VisualTestContext,
    Window, WindowTextSystem, font, px, size,
};
use moon_core::{
    config::{Language, UiThemeMode},
    problem_report::compose::Section,
};
use moon_ui::MoonTheme;
use rust_i18n::t;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc::channel},
};

#[cfg(windows)]
mod snapshot;
pub(super) mod thumbnails;

/// A UTC-only title disagrees with the header in both winter and summer.
#[test]
fn loaded_report_clock_matches_the_display_zone() {
    // The selected city is process-wide. Other layout tests must not inherit it.
    crate::test_support::fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::loaded_report_clock_matches_the_display_zone"
        ),
        || {
            let zone = moon_core::util::display_time::zone_by_name("Europe/Warsaw").unwrap();
            crate::chartdx::axes::set_display_zone(&zone);
            assert_eq!(super::clock(1_704_067_200_000), "01:00:00");
            assert_eq!(super::clock(1_719_792_000_000), "02:00:00");
            assert_eq!(super::clock(i64::MAX), "--:--:--");
        },
    );
}

const STATES: &[&str] = &[
    "default",
    "empty",
    "picture",
    "copied",
    "copy_folder_failed",
    "missing_logs",
    "no_sources",
    "tail",
    "trade",
    "deal",
    "core",
    "order",
    "crash",
    "frozen",
    "collect",
    "wait",
    "fail",
    "linux",
    "shown",
    "capturing",
    "refused",
    "crash_nolog",
    "freeze_nolog",
    "cores60",
    "logs",
    "minimized",
    "one_core",
    "long",
    "es",
    "min",
    "two",
    "wins",
    "dropped",
    "team",
    "busy",
    "second",
    "nocores",
    "nopicture",
    "late",
    "stale",
    "retake_failed",
    "detached",
    "full",
    "nolog",
    "badtime",
    "mac",
    "macold",
    "nofolder",
    "nofolder_win",
];

/// Mount editor inputs under the same focus and overlay root as a production report.
fn editor_window(
    app: &mut TestAppContext,
    name: &'static str,
    viewport: gpui::Size<gpui::Pixels>,
    zoom: f32,
) -> gpui::WindowHandle<moon_ui::Root> {
    use gpui::AppContext as _;
    app.open_window(viewport, |w, cx| {
        w.set_content_zoom(zoom, cx);
        let report = cx.new(|cx| fixture(name, w, cx));
        crate::window::windowing::frame(moon_ui::Root::new(report, w, cx))
    })
}

/// Reach the mounted editor after the root has dispatched input and layout.
fn edit<T>(
    handle: gpui::WindowHandle<moon_ui::Root>,
    app: &mut TestAppContext,
    action: impl FnOnce(&mut Report, &mut Window, &mut Context<Report>) -> T,
) -> anyhow::Result<T> {
    handle.update(app, |root, w, cx| {
        let report = root.view().clone().downcast::<Report>().expect("report");
        report.update(cx, |report, cx| action(report, w, cx))
    })
}

/// An unmistakable striped surface gives the capture a top, bottom and both edges.
fn offer(i: u64) -> Offer {
    let mut pixels = vec![245; 410 * 240 * 4];
    for (n, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = (n % 410, n / 410);
        let color = if !(18..=217).contains(&y) || x.is_multiple_of(82) || y.is_multiple_of(41) {
            [218, 209, 198, 255]
        } else if x % 9 < 5
            && y.abs_diff(80 + (x * 19 / 55) % 40 + (x / 9 * 37) % 29) < (x / 8) % 23
        {
            if x % 7 > 2 {
                [115, 161, 39, 255]
            } else {
                [72, 76, 203, 255]
            }
        } else {
            [249, 248, 247, 255]
        };
        pixel.copy_from_slice(&color);
    }
    Offer {
        shot: Shot(i),
        retake: None,
        title: if i == 0 {
            t!("problem_report.main_window").to_string()
        } else {
            format!("MoonTerminal - XALPHA{i} - 2026-12-27 11:06:27")
        },
        picture: Ok(Some(Picture {
            taken_at: 1234,
            shown: crate::media::render_image_bgra(410, 240, pixels).expect("image"),
            png: Arc::from([1]),
        })),
    }
}

/// A fake channel replaces all background and platform access in the fixture.
fn draft() -> Draft {
    Draft::new(
        40936000,
        None,
        false,
        Work {
            commands: channel().0,
            updates: crate::problem_report::model::updates().1,
        },
    )
}

/// Build typed input so fixture labels follow the same conversion as the trader's click.
fn press(name: &str) -> Press {
    use moon_core::problem_report::input::{DealDisplay, Order, Trade};
    use moon_core::problem_report::runs::{RunRecord, State as RunState};
    let order = Order {
        uid: 2,
        coin: Some("XALPHA".into()),
        side: Some(Side::Buy),
        ..Default::default()
    };
    let origin = match name {
        "core" => Origin::CoreFault {
            uid: 2,
            reason: Some("core_status.fault.short.no_response".into()),
        },
        "order" => Origin::OrderRow {
            order,
            price: Some(3.812),
            state: Some(OrderState::Entry {
                phase: "BuySet",
                percent: 0.,
            }),
        },
        "deal" | "badtime" | "second" | "trade" => {
            let trade = Trade {
                order: Order {
                    side: Some(Side::Short),
                    ..order
                },
                newrecid: None,
                report_uid: None,
                opened: Some(0),
                closed: Some(60_000),
                offset_secs: None,
            };
            if name == "trade" {
                Origin::TradeRow(trade)
            } else {
                let message = if name == "badtime" {
                    t!("trade_window.empty.bad_window")
                } else {
                    t!("trade_window.state.failed")
                };
                Origin::Deal {
                    trade,
                    display: DealDisplay {
                        failure: Some(message.to_string()),
                        screen: Some(message.to_string()),
                        local_screen: Some(message.to_string()),
                        ..Default::default()
                    },
                }
            }
        }
        "crash" | "crash_nolog" => Origin::Crash { at: 40_740_000 },
        "frozen" | "freeze_nolog" => Origin::Frozen {
            since: 40_740_000,
            run: Box::new(RunRecord {
                version: 1,
                id: "UNIT_01".into(),
                pid: 1,
                build: String::new(),
                labels: 1,
                start: 0,
                state: RunState::Starting,
                ui: None,
                recovered: None,
                last_alive: 0,
                quitting_at: None,
                freeze: None,
                opening_report: false,
                seen: false,
                disk_logging: false,
                disk_changes: None,
                facts: Default::default(),
            }),
        },
        _ => Origin::StatusBar,
    };
    Press {
        at: 40936000,
        pressed: std::time::Instant::now(),
        origin,
        core: Some(2),
        coin: Some("XALPHA".into()),
        from: None,
    }
}

/// Render the actual editor; do not mock the controls or the layout.
fn fixture(name: &str, window: &mut Window, cx: &mut Context<Report>) -> Report {
    let mut d = draft();
    let mut offers = vec![offer(0)];
    match name {
        "wins" => offers.extend((1..10).map(offer)),
        "minimized" => offers.push(Offer {
            title: t!("toolbar.screener").to_string(),
            picture: Err(NoPicture::NotReadable),
            ..offer(1)
        }),
        "two" | "dropped" => offers.push(offer(1)),
        "macold" => {
            offers[0].picture = Err(NoPicture::Unproven);
            for (i, error) in [(1, NoPicture::NotReadable), (2, NoPicture::OldSystem)] {
                offers.push(Offer {
                    picture: Err(error),
                    ..offer(i)
                });
            }
        }
        "late" => offers[0].picture = Err(NoPicture::OutOfTime),
        "stale" => offers[0].picture = Err(NoPicture::Stale),
        "retake_failed" => offers[0].retake = Some(NoPicture::OutOfTime),
        "nopicture" => offers[0].picture = Err(NoPicture::OpenLayer),
        "crash" | "crash_nolog" | "freeze_nolog" | "frozen" | "linux" | "nofolder" | "shown" => {
            offers.clear()
        }
        _ => {}
    }
    if name != "two" {
        for o in offers.iter_mut().skip(1) {
            if o.picture.is_ok() {
                o.picture = Ok(None);
            }
        }
    }
    let included = offers
        .first()
        .filter(|o| o.picture.is_ok())
        .map(|o| o.shot)
        .into_iter()
        .collect();
    if name != "capturing" {
        d.update(Update::Offers(0, offers, included));
    }
    let count = match name {
        "cores60" => 60,
        "logs" => 57,
        "one_core" => 1,
        "nocores" | "no_sources" => 0,
        _ => 4,
    };
    d.update(Update::Cores(
        (1..=count)
            .map(|uid| CoreName {
                exchange: "EX-XX".to_string(),
                uid,
                name: if count == 1 {
                    format!("UNIT_01_{}", "i".repeat(34))
                } else if count > 4 {
                    format!("UNIT_{uid}_{}", "W".repeat(80))
                } else {
                    format!("UNIT_{uid:02}")
                },
            })
            .collect(),
    ));
    let mut s = State::new(d);
    if name != "empty" {
        s.words = if name == "long" {
            "W".repeat(8000)
        } else {
            "XALPHA".to_string()
        };
    }
    if name == "second" {
        s.previous = Some(draft());
    }
    let d = &mut s.draft;
    match name {
        "picture" => s.layer = Layer::Picture(Shot(0)),
        "cores60" => s.layer = Layer::Names,
        "team" => s.layer = Layer::Preview,
        "two" => d.included.push(Shot(1)),
        "dropped" => {
            d.current = None;
            d.included.clear();
            d.dropped = Some(Shot(0));
        }
        "crash" | "crash_nolog" | "freeze_nolog" | "frozen" => {
            d.automatic = true;
            d.frozen = matches!(name, "frozen" | "freeze_nolog");
        }
        "core" => {
            d.local_fault = Some(crate::problem_report::front::LocalFault {
                name: "UNIT_02".into(),
                elapsed_ms: Some(30_000),
                retrying: true,
            });
        }
        "detached" => d.offers[0].title = t!("dock.tab.orders").to_string(),
        _ => {}
    }
    d.source = Some(press(name));
    let mut sections = vec![Section {
        title: "Отчёт".into(),
        range: 0..7,
    }];
    if !matches!(
        name,
        "missing_logs" | "no_sources" | "crash_nolog" | "freeze_nolog"
    ) {
        sections.push(Section {
            title: "Лог терминала".into(),
            range: 8..14,
        });
        if !matches!(name, "nocores" | "nolog") {
            sections.push(Section {
                title: "Лог ядра 3".into(),
                range: 15..21,
            });
        }
    }
    d.update(Update::Preview(
        0,
        Preview {
            file_name: "MoonTerminal-27-12-1122.txt".into(),
            cores_total: if name == "logs" {
                7
            } else if count == 0 {
                0
            } else {
                2
            },
            cores_done: if name == "logs" {
                7
            } else if count == 0 {
                0
            } else if matches!(name, "collect" | "wait" | "team") {
                1
            } else {
                2
            },
            text: "UNIT_01\nXALPHA\nXBETA1\n".into(),
            sections: sections.into(),
            pending: if matches!(name, "collect" | "wait" | "team") {
                vec![Source::Core(2)]
            } else {
                vec![]
            },
            incomplete: match name {
                "logs" => (1..=6)
                    .map(|n| (Source::Core(n), LogIssue::Limited))
                    .chain([(Source::Core(7), LogIssue::Warning(CoverageState::NoLines))])
                    .collect(),
                "fail" => vec![(Source::Core(3), LogIssue::Warning(CoverageState::Busy))],
                "nolog" | "tail" | "crash_nolog" | "freeze_nolog" => {
                    vec![(Source::Terminal, LogIssue::Warning(CoverageState::DiskOff))]
                }
                _ => vec![],
            },
        },
    ));
    if name == "wait" {
        d.request();
    }
    d.outcome = match name {
        "copied" | "mac" | "copy_folder_failed" => Outcome::Copied,
        "busy" => Outcome::Busy,
        "refused" => Outcome::Refused,
        "full" => Outcome::Full,
        "nofolder" | "nofolder_win" => Outcome::NoFolder,
        "shown" => Outcome::Shown,
        _ => Outcome::Editing,
    };
    if matches!(name, "nofolder" | "nofolder_win" | "copy_folder_failed") {
        d.folder_failed = name == "copy_folder_failed";
        let home = std::env::home_dir().expect("synthetic host home");
        let relative = if name == "nofolder_win" {
            "MoonTerminal/UNIT_01/UNIT_02/UNIT_03/UNIT_04/reports/7/report.txt"
        } else {
            "reports/7/report.txt"
        };
        d.saved = Some((7, home.join(relative)));
        assert_eq!(
            footer::portable_path(
                std::path::Path::new("/elsewhere/report.txt"),
                Some(std::path::Path::new("/home/test")),
                Platform::Linux,
            ),
            "/elsewhere/report.txt"
        );
        assert_eq!(footer::location(d).as_deref(), Some("…/7/report.txt"));
    }
    let mut report = Report::editor(Rc::new(RefCell::new(s)), window, cx);
    report.platform = match name {
        "linux" | "nofolder" | "shown" => Platform::Linux,
        "mac" | "macold" => Platform::Mac,
        _ => Platform::Windows,
    };
    assert_text(name, &report);
    if name == "core" {
        let access = t!("core_status.fault.short.access").to_string();
        assert_eq!(fault(Some(&access)), access);
        assert_eq!(
            fault(Some("not a public reason")),
            t!("core_status.fault.short.unknown").to_string()
        );
    }
    report
}

/// Assert each fixture's visible summary and the state-specific caption selected by the real view.
fn assert_text(name: &str, report: &Report) {
    let state = report.session.borrow();
    let d = &state.draft;
    assert!(!restore_fullscreen(true, false));
    assert!(!restore_fullscreen(false, true));
    assert!(restore_fullscreen(true, true));
    match name {
        "core" => {
            let (title, detail) = object(d).expect("fault");
            assert!(
                title.contains("UNIT_02")
                    && title.contains(&*t!("core_status.fault.short.no_response"))
            );
            assert!(detail.contains("30") && detail.contains(&*t!("problem_report.reconnecting")));
            if &*rust_i18n::locale() == "ru" {
                assert_eq!(detail, "30 секунд тишины, переподключается");
            }
            assert!(warning(d));
        }
        "order" => {
            let (title, detail) = object(d).expect("order");
            assert!(title.contains("UNIT_02") && title.contains("XALPHA"));
            assert!(
                detail.contains("BUY")
                    && detail.contains("3.812")
                    && detail.contains(&*t!("problem_report.unfilled"))
            );
            assert!(!warning(d));
            if &*rust_i18n::locale() == "ru" {
                assert_eq!(detail, "BUY по 3.812, не исполнен");
            }
            let mut partial = draft();
            let mut source = press("order");
            let Origin::OrderRow {
                state: Some(OrderState::Entry { percent, .. }),
                ..
            } = &mut source.origin
            else {
                unreachable!()
            };
            *percent = 30.;
            partial.source = Some(source);
            let (_, detail) = object(&partial).expect("partially filled order");
            let expected = match rust_i18n::locale().as_ref() {
                "tr" => "giriş %30 gerçekleşti",
                "ru" | "uk" | "es" => "30 %",
                "en" | "pt" | "vi" | "zh" => "30%",
                other => panic!("missing percentage form for {other}"),
            };
            assert!(detail.contains(expected), "{detail}");
            assert_eq!(detail.matches('%').count(), 1);
        }
        "trade" | "deal" | "badtime" => {
            let (_, detail) = object(d).expect("trade");
            if name == "trade" {
                assert_eq!(detail, "SHORT, 01.01 00:01:00");
                let mut measured = draft();
                let mut source = press("trade");
                let Origin::TradeRow(trade) = &mut source.origin else {
                    unreachable!()
                };
                trade.offset_secs = Some(0);
                measured.source = Some(source);
                assert_eq!(object(&measured).unwrap().1, "SHORT, 01.01 00:01:00 UTC");
            }
            assert_eq!(warning(d), name != "trade");
            if name != "trade" {
                let message = if name == "badtime" {
                    t!("trade_window.empty.bad_window")
                } else {
                    t!("trade_window.state.failed")
                };
                assert_eq!(detail, format!("«{message}»"));
            }
            if name == "deal" {
                let mut ready = draft();
                let mut source = press("deal");
                let Origin::Deal { display, .. } = &mut source.origin else {
                    unreachable!()
                };
                display.screen = Some("Ready".into());
                display.failure = None;
                ready.source = Some(source);
                assert!(!warning(&ready));
            }
        }
        _ => {}
    }
    let summary = match name {
        "crash" => "problem_report.incident",
        "frozen" => "problem_report.freeze",
        "freeze_nolog" => "problem_report.freeze_no_log",
        "crash_nolog" => "problem_report.incident_no_log",
        "nocores" => "problem_report.terminal_only",
        "missing_logs" => "problem_report.without_logs",
        "no_sources" => "problem_report.version_only",
        "team" | "collect" | "wait" => "problem_report.preparing",
        "tail" | "fail" | "logs" => "problem_report.partial",
        "nolog" => "problem_report.no_log",
        _ => "problem_report.inside",
    };
    assert_eq!(inside(d), t!(summary).to_string(), "{name}");
    let status = footer::status_text(d, report.platform == Platform::Linux);
    let status = if name == "wait" {
        assert!(status.is_empty());
        footer::copy_count(d).expect("progress on the button")
    } else {
        status
    };
    let expected = match name {
        "full" => t!("problem_report.full"),
        "busy" => t!("problem_report.busy"),
        "refused" => t!("problem_report.refused"),
        "nofolder" | "nofolder_win" => t!("problem_report.folder_failed"),
        "mac" | "copied" | "copy_folder_failed" => t!("problem_report.copied"),
        "linux" | "shown" => t!("problem_report.drag"),
        "team" | "collect" => t!("problem_report.collect", done = 1, total = 2),
        "wait" => t!("problem_report.progress", done = 1, total = 2),
        "capturing" => t!("problem_report.collect", done = 2, total = 2),
        "two" => t!(
            &crate::display_text::plural_key("problem_report.multiple", 2),
            count = 2
        ),
        "crash" | "crash_nolog" | "frozen" | "freeze_nolog" | "nopicture" | "macold"
        | "dropped" | "late" | "stale" => t!("problem_report.file"),
        _ => t!("problem_report.pair"),
    };
    assert!(status.starts_with(&*expected), "{name} {status}");
    if d.outcome == Outcome::Copied {
        assert_eq!(
            footer::contents(d),
            t!("problem_report.chat_pair").to_string()
        );
    }
    if matches!(rust_i18n::locale().as_ref(), "ru" | "es") {
        assert!(footer::size_text(1_200_000).contains("1,2"));
    }
    if let Some(key) = match name {
        "linux" | "shown" | "nofolder" => Some("problem_report.linux"),
        "crash" | "crash_nolog" => Some("problem_report.no_incident"),
        "frozen" | "freeze_nolog" => Some("problem_report.no_freeze"),
        "dropped" => Some("problem_report.none"),
        "capturing" => Some("problem_report.preparing"),
        "late" => Some("problem_report.out_of_time"),
        "stale" => Some("problem_report.stale"),
        "nopicture" => Some("problem_report.layer"),
        "macold" => Some("problem_report.old"),
        _ => None,
    } {
        assert_eq!(
            attachments::missing_text(d, report.platform),
            t!(key).to_string(),
            "{name}"
        );
    }
}

/// Missing shrink constraints let the longest word or a chip push the action off the monitor.
#[gpui::test]
fn footer_and_picture_fit(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for zoom in [1_f32, 2.] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, zoom),
                app,
            );
        });
        let mut fixed_height = None;
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for &case in STATES {
                let width = if case == "team" {
                    1094. / zoom
                } else {
                    (1094. / zoom).min(620.)
                };
                let height = (606. - 14.) / zoom - 24.;
                let handle =
                    editor_window(cx, case, size(px(width * zoom), px(height * zoom)), zoom);
                let mut visual = VisualTestContext::from_window(handle.into(), cx);
                for _ in 0..3 {
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                }
                let context = format!("{} {case} {zoom}", language.code());
                if matches!(case, "crash" | "default") {
                    let opening = edit(handle, cx, |report, _, app| {
                        super::opening_height(&report.session.borrow(), 620., report.platform, app)
                    })
                    .unwrap();
                    if case == "crash" {
                        assert!(opening < 500., "{context}: {opening}");
                    } else {
                        assert!((560. ..=620.).contains(&opening), "{context}: {opening}");
                        if zoom == 1. {
                            let facts = visual.debug_bounds("report-disclosure").expect("facts");
                            let footer = visual.debug_bounds("report-footer").expect("footer");
                            assert!(
                                facts.bottom() <= footer.top(),
                                "{context}: {facts:?} {footer:?}"
                            );
                            // Only the rendered disclosure changes height across these locales.
                            let fixed = opening - f32::from(facts.size.height);
                            assert_eq!(*fixed_height.get_or_insert(fixed), fixed, "{context}");
                        }
                    }
                }
                let header = visual.debug_bounds("report-header").expect("header");
                assert_eq!(header.size.height, px(38.), "{context}");
                let title = visual.debug_bounds("report-heading").expect("title");
                assert!(
                    title.left() >= header.left() && title.right() <= header.right(),
                    "{context}"
                );
                if case == "minimized" {
                    edit(handle, cx, |report, _, _| {
                        let mut state = report.session.borrow_mut();
                        let d = &mut state.draft;
                        assert!(matches!(d.offers[1].picture, Err(NoPicture::NotReadable)));
                        assert_eq!(d.offers[1].title, t!("toolbar.screener").to_string());
                        d.select(Shot(1));
                        assert_eq!(d.current, Some(Shot(0)));
                        assert_eq!(d.included, [Shot(0)]);
                    })
                    .unwrap();
                }
                if case == "logs" {
                    edit(handle, cx, |report, _, app| {
                        let state = report.session.borrow();
                        let preview = state.draft.preview.as_ref().unwrap();
                        let rows = super::log_notices(preview).collect::<Vec<_>>();
                        assert!(matches!(rows.as_slice(), [(false, _), (true, _)]));
                        for (_, line) in rows {
                            let ink = design::ui_text_width_zoomed(
                                app,
                                &line,
                                design::BODY_TEXT - 1.5,
                                500.,
                                false,
                            );
                            assert!(ink <= width - 72., "{context}: {line} ({ink})");
                        }
                    })
                    .unwrap();
                }
                if case == "one_core" {
                    assert!(
                        visual.debug_bounds("report-names-trigger").is_none(),
                        "{context}"
                    );
                }
                if case == "default" {
                    let clock = visual.debug_bounds("report-clock").expect("press time");
                    assert!(
                        (f32::from(clock.left() - title.right()) - 12.).abs() <= 1.,
                        "{context}"
                    );
                }
                if matches!(case, "copy_folder_failed" | "nofolder" | "nofolder_win") {
                    let location = visual
                        .debug_bounds("report-location")
                        .expect("visible path");
                    assert!(
                        location.left() >= px(0.) && location.right() <= px(width),
                        "{context}"
                    );
                    cx.write_to_clipboard(ClipboardItem::new_string("UNIT_01".into()));
                    // Platform input uses client pixels before GPUI divides by the content zoom.
                    visual.simulate_click(location.center().map(|x| x * zoom), Modifiers::none());
                    assert_eq!(
                        cx.read_from_clipboard()
                            .and_then(|item| item.text())
                            .as_deref(),
                        Some(match case {
                            "nofolder" => "~/reports/7/report.txt",
                            "nofolder_win" => {
                                r"%USERPROFILE%\MoonTerminal\UNIT_01\UNIT_02\UNIT_03\UNIT_04\reports\7\report.txt"
                            }
                            _ => "UNIT_01",
                        }),
                        "{context}: {location:?}"
                    );
                }
                if case == "team" {
                    assert!(visual.debug_bounds("report-back").is_some(), "{context}");
                    assert!(
                        visual.debug_bounds("report-file-card").is_some(),
                        "{context}"
                    );
                } else {
                    let footer = visual.debug_bounds("report-footer").expect("footer");
                    assert_eq!(footer.size.height, px(62.), "{context}");
                    assert!(footer.bottom() <= px(height + 1.), "{context}: {footer:?}");
                    let action = visual.debug_bounds("report-action").expect("action");
                    let status = visual.debug_bounds("report-status").expect("status");
                    if case == "nofolder_win" {
                        let path = visual.debug_bounds("report-location").expect("path");
                        assert!(path.right() <= action.left(), "{context}: {path:?}");
                    }
                    assert!(
                        action.left() >= status.right()
                            && action.right() <= footer.right()
                            && action.bottom() <= footer.bottom()
                            && action.top() >= footer.top()
                            && status.top() >= footer.top()
                            && status.bottom() <= footer.bottom(),
                        "{context}: {status:?} {action:?} {footer:?}"
                    );
                    if matches!(case, "copied" | "mac" | "copy_folder_failed") {
                        let paste = visual
                            .debug_bounds("report-paste")
                            .expect("paste instruction");
                        assert!(
                            paste.right() <= action.left() && paste.top() >= footer.top(),
                            "{context}"
                        );
                    } else {
                        assert_eq!(action.size.height, px(36.), "{context}");
                    }
                    if case == "retake_failed" {
                        let notice = visual
                            .debug_bounds("report-retake-refusal")
                            .expect("reason");
                        let frame = visual.debug_bounds("report-frame").expect("kept picture");
                        let facts = visual
                            .debug_bounds("report-disclosure")
                            .expect("core names");
                        assert!(notice.top() >= frame.bottom() && notice.bottom() <= facts.top());
                        if zoom == 1. {
                            assert!(
                                facts.bottom() <= footer.top(),
                                "{context}: {facts:?} {footer:?}"
                            );
                        }
                    }
                    if case == "wins" {
                        let chip = visual.debug_bounds("report-chip").expect("chip");
                        let frame = visual.debug_bounds("report-frame").expect("picture");
                        assert!(chip.right() <= px(width));
                        if zoom == 1. {
                            assert!(chip.left() >= frame.right());
                        } else {
                            assert!(chip.top() >= frame.bottom());
                        }
                        assert_eq!(chip.size.height, px(28.));
                        assert_eq!(frame.size, size(px(410.), px(240.)));
                    }
                    if case == "cores60" {
                        let list = visual.debug_bounds("report-core-list").expect("core list");
                        assert!(
                            list.size.height <= px(260.) && f32::from(list.size.height) % 26. == 0.
                        );
                        edit(handle, cx, |report, _, app| {
                            let mut state = report.session.borrow_mut();
                            let height =
                                |s: &State| super::opening_height(s, 620., report.platform, app);
                            let normal = height(&state);
                            let preview = state.draft.preview.as_mut().expect("logs");
                            preview.incomplete = std::iter::once(Source::Terminal)
                                .chain((1..=60).map(Source::Core))
                                .map(|source| (source, LogIssue::Warning(CoverageState::DiskOff)))
                                .collect();
                            // Only the third core, not the first listed source, has retained rows.
                            preview.sections = vec![Section {
                                title: "Лог ядра 3".into(),
                                range: 15..21,
                            }]
                            .into();
                            assert_eq!(
                                super::log_notices(preview)
                                    .map(|(_, text)| text)
                                    .collect::<Vec<_>>(),
                                [format!(
                                    "{}, {}",
                                    t!("problem_report.disk_off"),
                                    t!("problem_report.tail")
                                )]
                            );
                            assert_eq!(height(&state), normal + 24.);
                            let preview = state.draft.preview.as_mut().unwrap();
                            preview.sections = Arc::from([]);
                            assert_eq!(
                                super::log_notices(preview)
                                    .map(|(_, text)| text)
                                    .collect::<Vec<_>>(),
                                [t!("problem_report.disk_off").to_string()]
                            );
                        })
                        .expect("60-core draft");
                    }
                }
                visual.update(|w, _| w.remove_window());
            }
        }
    }
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let h = editor_window(cx, "wins", size(px(620.), px(586.)), 1.);
    let mut visual = VisualTestContext::from_window(h.into(), cx);
    visual.update(|w, app| {
        let _ = w.draw(app);
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
            app,
        );
        w.set_content_zoom(2., app);
        let _ = w.draw(app);
        let _ = w.draw(app);
    });
    let frame = visual.debug_bounds("report-frame").expect("scaled picture");
    assert!(
        frame.left() >= px(0.) && frame.right() <= px(310.),
        "{frame:?}"
    );
    let action = visual.debug_bounds("report-action").expect("scaled action");
    assert!(
        action.left() >= px(0.) && action.right() <= px(310.) && action.bottom() <= px(293.),
        "{action:?}"
    );
    visual.update(|w, _| w.remove_window());
}

/// Wrap fallback glyphs as well as ASCII, retaining the exact original bytes and section anchors.
#[gpui::test]
fn preview_width_uses_shaped_lines(cx: &mut TestAppContext) {
    cx.update(moon_ui::init);
    cx.update(|app| {
        let text = format!("{}\n{}\n", "i".repeat(160), "界".repeat(145));
        let size = design::t_body_step_px(app, -2.);
        let lines = preview::Lines::new(
            text.clone().into(),
            app.text_system().clone(),
            preview::Layout {
                font: size,
                width: px(156.),
            },
        );
        let width = |s: &str| {
            let run = TextRun {
                len: s.len(),
                font: font(design::mono()),
                ..Default::default()
            };
            WindowTextSystem::new(app.text_system().clone())
                .shape_line(s.to_owned().into(), size, &[run], None)
                .width
        };
        let mut rebuilt = String::new();
        for (i, &start) in lines.starts.iter().enumerate() {
            let end = lines.starts.get(i + 1).copied().unwrap_or(text.len());
            let row = &text[start..end];
            assert!(width(row.trim_end_matches('\n')) <= px(157.), "{row:?}");
            rebuilt.push_str(row);
        }
        assert_eq!(rebuilt, text);
        let next = lines.row(161);
        assert!(next > 1);
        assert_eq!(lines.starts[next], 161);
        let preview = Preview {
            text: text.clone().into(),
            file_name: "report.txt".into(),
            cores_total: 0,
            cores_done: 0,
            pending: vec![],
            incomplete: vec![],
            sections: Arc::from([
                Section {
                    title: "UNIT_01".into(),
                    range: 0..160,
                },
                Section {
                    title: "UNIT_02".into(),
                    range: 161..text.len() - 1,
                },
            ]),
        };
        let position = preview::Position::default();
        assert_eq!(lines.active(&preview, &position), 0);
        let scroll = gpui::UniformListScrollHandle::new();
        position.jump(1, next, &scroll);
        position.visible(0);
        assert_eq!(lines.active(&preview, &position), 1);
        position.visible(1);
        assert_eq!(lines.active(&preview, &position), 0);
        position.visible(next);
        assert_eq!(lines.active(&preview, &position), 1);
    });
}

/// Changing the palette must not leave the disclosure or its links below normal text contrast.
#[gpui::test]
fn disclosure_contrast_and_trade_labels(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for mode in [
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
    ] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.),
                app,
            );
            let p = MoonPalette::active(app);
            for color in [p.accent, p.text_muted] {
                let ink = design::u32_to_rgb(readable(color, p.window));
                assert!(crate::contrast::contrast_ratio(ink, design::u32_to_rgb(p.window)) >= 4.5);
            }
            let (fill, ink, muted) = preview::section_colors(p);
            assert_eq!(
                footer::file_size(49999),
                t!("common.size_kb", value = 50).to_string()
            );
            assert_eq!(
                footer::section_size(4000),
                t!("common.size_kb", value = 4).to_string()
            );
            assert_eq!(
                footer::section_size(7),
                t!("problem_report.bytes", count = 7).to_string()
            );
            for foreground in [ink, muted] {
                assert!(
                    crate::contrast::contrast_ratio(
                        design::u32_to_rgb(foreground),
                        design::u32_to_rgb(fill)
                    ) >= 4.5
                );
            }
            let mut offers = [offer(1), offer(2)];
            for title in ["Orders", "UNIT_01 · Orders", "Main"] {
                for o in &mut offers {
                    o.title = title.into();
                }
                let names = attachments::chip_names(&offers, app);
                assert_ne!(names[0].0, names[1].0);
                assert_ne!(names[0].1, names[1].1);
                assert_eq!(names[0].1, format!("1 · {title}"));
            }
            offers[0].title = "MoonTerminal - SOL - 2026-12-27 10:41:09".into();
            offers[1].title = "MoonTerminal - SOL - 2026-12-27 11:06:27".into();
            assert_eq!(
                attachments::chip_label(&offers[0].title, &offers[..1], app),
                t!("problem_report.deal", coin = "SOL").to_string()
            );
            for time in ["10:41:09", "11:06:27", "11:06:27.123"] {
                let title = format!("MoonTerminal - SOL - 2026-12-27 {time}");
                let label = attachments::chip_label(&title, &offers, app);
                assert!(
                    label.contains("SOL") && label.contains(&time[..8]),
                    "{label} for {time}"
                );
            }
            let coin = "XALPHA".repeat(12);
            offers[0].title = format!("MoonTerminal - {coin} - 2026-12-27 11:06:27.123");
            offers[1].title = format!("MoonTerminal - {coin} - 2026-12-27 11:06:27.456");
            let chips = attachments::chip_names(&offers, app);
            assert!(chips[0].0.ends_with(".123") && chips[1].0.ends_with(".456"));
            offers[1].title = format!("MoonTerminal - {coin} - 2026-12-28 11:06:27.123");
            let chips = attachments::chip_names(&offers, app);
            assert!(chips[0].0.ends_with("12-27") && chips[1].0.ends_with("12-28"));
        });
    }
}

/// Reopening a translated card must preserve both the typed draft and the collector's file bytes.
#[gpui::test]
fn language_change_preserves_draft_and_export(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let handle = editor_window(cx, "core", size(px(620.), px(570.)), 1.);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let mut previous = None;
    for lang in ["en", "es"] {
        rust_i18n::set_locale(lang);
        visual.update(|w, app| {
            w.refresh();
            let _ = w.draw(app);
        });
        assert_eq!(
            visual.window_title(),
            Some(t!("problem_report.title").to_string())
        );
        edit(handle, cx, |report, _, app| {
            let state = report.session.borrow();
            assert_eq!(report.input.read(app).value().as_ref(), "XALPHA");
            let title = object(&state.draft).expect("fault").0;
            assert!(title.contains(&*t!("core_status.fault.short.no_response")));
            let text = &state.draft.preview.as_ref().expect("preview").text;
            if let Some((old_title, old_text)) = previous.take() {
                assert_ne!(title, old_title);
                assert!(Arc::ptr_eq(text, &old_text));
            }
            previous = Some((title, text.clone()));
        })
        .expect("report");
    }
    visual.update(|w, _| w.remove_window());
}

/// Zoom must own a display-sized window, leaving the editor or the outgoing preview underneath.
#[gpui::test]
fn enlarged_picture_returns_to_its_opener(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    for preview in [false, true] {
        let handle = editor_window(cx, "default", size(px(620.), px(570.)), 1.);
        let (zoom, work) = edit(handle, cx, |report, w, cx| {
            if preview {
                report.layer(Layer::Preview, w, cx);
            }
            let work = w.display(cx).expect("display").visible_bounds();
            report.layer(
                if preview {
                    Layer::PreviewPicture(Shot(0))
                } else {
                    Layer::Picture(Shot(0))
                },
                w,
                cx,
            );
            (report.enlargement.expect("own window"), work)
        })
        .expect("report");
        assert_ne!(zoom, AnyWindowHandle::from(handle));
        let mut visual = VisualTestContext::from_window(zoom, cx);
        visual.update(|w, app| {
            assert_eq!(w.bounds().size, work.size);
            let _ = w.draw(app);
        });
        let hint = visual.debug_bounds("report-zoom-hint").expect("close hint");
        let image = visual.debug_bounds("report-zoom-picture").expect("image");
        assert!(image.bottom() + px(12.) <= hint.top());
        assert!(image.left() >= px(0.) && image.right() <= work.size.width);
        assert!(hint.bottom() <= work.size.height);
        if preview {
            visual.simulate_keystrokes("escape");
        } else {
            visual.simulate_click(hint.center(), Modifiers::none());
        }
        cx.run_until_parked();
        assert!(!cx.windows().contains(&zoom));
        edit(handle, cx, |report, w, cx| {
            assert_eq!(
                report.session.borrow().layer,
                if preview {
                    Layer::Preview
                } else {
                    Layer::Editor
                }
            );
            assert!(report.enlargement.is_none());
            if preview {
                report.dismiss(w, cx);
            }
            assert_eq!(report.session.borrow().words, "XALPHA");
            w.remove_window();
        })
        .expect("report survives zoom");
    }
}

/// The footer counts only cores until the button takes over on a copy request.
#[gpui::test]
fn progress_counts_only_completed_cores(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let handle = editor_window(cx, "collect", size(px(620.), px(570.)), 1.);
    edit(handle, cx, |report, w, _| {
        let mut state = report.session.borrow_mut();
        let d = &mut state.draft;
        for (done, pending) in [
            (0, vec![Source::Terminal, Source::Core(2), Source::Core(3)]),
            (0, vec![Source::Core(2), Source::Core(3)]),
            (1, vec![Source::Core(3)]),
            (2, vec![]),
        ] {
            let p = d.preview.as_mut().expect("preview");
            p.cores_done = done;
            p.pending = pending;
            assert_eq!(
                footer::status_text(d, false),
                format!("Collecting core logs: {done} of 2")
            );
        }
        d.preview.as_mut().expect("preview").cores_total = 0;
        assert_eq!(
            footer::status_text(d, false),
            t!("problem_report.preparing").to_string()
        );
        w.remove_window();
    })
    .expect("report");
}

/// A wider counter must not move either edge or push a translated caption out of the footer.
#[gpui::test]
fn copy_progress_fits_at_double_zoom(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
            app,
        );
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for width in [320., 547.] {
            let handle = editor_window(cx, "wait", size(px(width * 2.), px(900.)), 2.);
            let mut visual = VisualTestContext::from_window(handle.into(), cx);
            let mut previous = None;
            for done in [9, 10, 32] {
                let ink = edit(handle, cx, |report, _, app| {
                    let mut state = report.session.borrow_mut();
                    let d = &mut state.draft;
                    let p = d.preview.as_mut().unwrap();
                    p.cores_done = done;
                    p.cores_total = 32;
                    let count = footer::copy_count(d).unwrap();
                    assert!(count.contains(&done.to_string()) && count.contains("32"));
                    assert!(footer::status_text(d, false).is_empty());
                    app.notify();
                    let size = design::BODY_TEXT - 0.5;
                    design::ui_text_width_zoomed(app, &t!("problem_report.wait"), size, 600., false)
                        + design::ui_text_width_zoomed(app, &count, size, 600., true)
                })
                .unwrap();
                visual.simulate_frame();
                let action = visual.debug_bounds("report-action").unwrap();
                let footer = visual.debug_bounds("report-footer").unwrap();
                let status = visual.debug_bounds("report-status").unwrap();
                let context = format!("{} {width} {done}: {action:?} {footer:?}", language.code());
                assert!(
                    action.left() >= footer.left() + px(20.)
                        && action.right() <= footer.right() - px(20.),
                    "{context}"
                );
                assert!(
                    action.top() >= footer.top() && action.bottom() <= footer.bottom(),
                    "{context}"
                );
                assert!(
                    status.right() <= action.left() || status.bottom() <= action.top(),
                    "{context}"
                );
                assert_eq!(action.size.height, px(36.), "{context}");
                assert!(
                    action.size.width >= px(ink + 24. + 12.),
                    "{context} ink={ink}"
                );
                assert_eq!(*previous.get_or_insert(action), action, "{context}");
            }
            visual.update(|w, _| w.remove_window());
        }
    }
}

/// Single-core notices name the source. Plural notices count sources and keep fault severity.
#[test]
fn log_folding_and_severity() {
    crate::test_locale::warm();
    let mut preview = Preview {
        file_name: "test.txt".into(),
        cores_total: 57,
        cores_done: 57,
        text: "".into(),
        sections: Arc::from([]),
        pending: vec![],
        incomplete: vec![],
    };
    for (lang, expected) in [
        (
            "ru",
            [
                "Лог ядра 9 вошёл частично",
                "Логи 2 ядер вошли частично",
                "Логи 5 ядер вошли частично",
                "Логи 21 ядра вошли частично",
            ],
        ),
        (
            "uk",
            [
                "Журнал ядра 9 додано частково",
                "Журнали 2 ядер додано частково",
                "Журнали 5 ядер додано частково",
                "Журнали 21 ядра додано частково",
            ],
        ),
        (
            "en",
            [
                "Core 9 log partially included",
                "Logs from 2 cores partially included",
                "Logs from 5 cores partially included",
                "Logs from 21 cores partially included",
            ],
        ),
    ] {
        let _locale = crate::test_locale::force(lang);
        for (n, line) in [1, 2, 5, 21].into_iter().zip(expected) {
            preview.incomplete = (9..9 + n)
                .map(|uid| (Source::Core(uid), LogIssue::Limited))
                .collect();
            assert_eq!(
                super::log_notices(&preview).collect::<Vec<_>>(),
                [(false, line.to_owned())]
            );
            for (_, issue) in &mut preview.incomplete {
                *issue = LogIssue::Warning(CoverageState::Cut);
            }
            assert_eq!(
                super::log_notices(&preview).collect::<Vec<_>>(),
                [(true, line.to_owned())]
            );
        }
        preview.incomplete = [
            CoverageState::Busy,
            CoverageState::StreamOff,
            CoverageState::NoLines,
            CoverageState::NotTaken(moon_core::problem_report::logs::Reason::ReadError),
        ]
        .into_iter()
        .cycle()
        .take(57)
        .enumerate()
        .map(|(i, issue)| (Source::Core(i as u64 + 1), LogIssue::Warning(issue)))
        .collect();
        let lines = super::log_notices(&preview).collect::<Vec<_>>();
        assert_eq!(lines.len(), 3);
        assert!(
            lines
                .iter()
                .all(|(warning, text)| *warning && !text.contains("%{"))
        );
        assert!(lines[2].1.contains("28"));
    }
}
