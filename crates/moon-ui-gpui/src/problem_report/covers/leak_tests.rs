//! Compare the actual painted sprites of private values against physical plates.

mod alerts;
mod analytics;
mod assets;
mod core_status;
mod detached;
mod dock;
mod editor;
mod layers;
mod log;
mod news;
mod own_style;
mod profit_monitor;
mod regions;
mod renderer;
mod report;
mod screener;
pub(in crate::problem_report) mod shell;
mod strategies;
mod tools;
mod trade;
use super::tests::coins;
use super::{Alias, CoverMap, Kind, Plate, Refusal, ReportWindow, arm, covered_name, map, windows};
use crate::{panels::registry, test_support::fixtures};
use gpui::{
    App, AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, Render, Styled,
    Window, div, px, size,
};
use moon_core::feed::{ConnStatus, FeedMsg};
use moon_ui::{MoonTheme, PanelView, Root};
pub(crate) use renderer::Text;
use renderer::{Glyph, Recorder};
use std::{cell::RefCell, collections::HashSet, rc::Rc, sync::Arc};

const DOCK_FIXTURES: &[&str] = &[
    "Orders",
    "Assets",
    "Report",
    "Alerts",
    "News",
    "CoreStatus",
    "Log",
    "BtcMini",
    "Tile",
    "Button",
    "Coins",
    "ExchangeBooks",
    "Buttons",
];

/// ChartTabs is exercised by the full Shell scene, these two by their live content builders.
const DETECT_FIXTURES: &[&str] = &["Detects", "DetectsStrip"];

/// Each frame records the full text of every visible glyph independently of the covers.
struct Draw {
    glyphs: Vec<Glyph>,
    plates: Vec<Plate>,
}

impl Draw {
    /// Compare complete runs so a common prefix is checked even when only the last digit changed.
    fn private_against(&self, other: &Self) -> Vec<&Glyph> {
        let public: HashSet<_> = other.glyphs.iter().collect();
        self.glyphs
            .iter()
            .filter(|glyph| !public.contains(glyph))
            .collect()
    }

    /// Check all four edges of the visible ink, including the descender.
    fn covers(&self, glyph: &Glyph) -> bool {
        let [left, top, right, bottom] = glyph.edges;
        self.plates.iter().any(|plate| {
            plate.left <= left && plate.top <= top && plate.right >= right && plate.bottom >= bottom
        })
    }
}

/// Render a production dock body, or a deliberately vulnerable control for the oracle test.
enum Surface {
    Dock(Rc<dyn PanelView>),
    View(gpui::AnyView),
    Hosted(gpui::AnyView),
    Shell(gpui::Entity<crate::shell::Shell>),
    Sample(&'static str, char, gpui::Entity<crate::Backend>),
    Wallet(gpui::Entity<crate::panels::AssetsView>, char),
    Control(&'static str, bool),
    HistoryBadges(bool),
}

impl Render for Surface {
    /// The frame marker is the last child, as in the group window.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self {
            Self::Dock(panel) => panel.render_panel(window, cx),
            Self::View(view) => view.clone().into_any_element(),
            Self::Hosted(view) => return view.clone().into_any_element(),
            Self::Shell(shell) => return shell.clone().into_any_element(),
            Self::Sample(name, suffix, backend) => sample(name, *suffix, backend, window, cx),
            Self::Wallet(view, suffix) => {
                crate::panels::AssetsView::wallet_fixture(view, assets::wallet(*suffix), cx)
            }
            Self::Control(text, true) => covered_name(Alias::Core(7), *text),
            Self::Control(text, false) => (*text).into_any_element(),
            Self::HistoryBadges(failed) => crate::panels::ChartPanel::history_badges(*failed),
        };
        div()
            .size_full()
            .child(content)
            .children(map::stamp(window, None))
            .into_any_element()
    }
}

/// Share the same scene recorder between hover, menu and panel fixtures.
fn recorder(zoom: f32) -> (HeadlessAppContext, Rc<RefCell<Vec<Glyph>>>) {
    let text = Arc::new(Text::default());
    let glyphs = Rc::new(RefCell::new(Vec::new()));
    let output = glyphs.clone();
    let mut app = HeadlessAppContext::with_platform(text.clone(), Arc::new(()), move || {
        Some(Box::new(Recorder {
            text: text.clone(),
            glyphs: output.clone(),
        }))
    });
    app.update(|cx| {
        moon_ui::init(cx);
        super::observe_layers(cx);
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                zoom,
            ),
            cx,
        );
    });
    (app, glyphs)
}

/// The test platform reports 2 device pixels per logical pixel before content zoom.
fn draw(scale: f32, build: impl FnOnce(&mut Window, &mut App) -> Surface) -> Draw {
    draw_scene(scale, 2400., None, build)
}

/// Seed the retained editor buffers without opening suggestion layers or emitting input events.
fn draw_scene(
    scale: f32,
    width: f32,
    query: Option<&'static str>,
    build: impl FnOnce(&mut Window, &mut App) -> Surface,
) -> Draw {
    let zoom = scale / 2.;
    let (mut app, glyphs) = recorder(zoom);
    if let Some(query) = query {
        app.update(|cx| {
            cx.observe_new::<moon_ui::MoonInputState>(move |field, _, cx| {
                if field.value().is_empty() {
                    field.sync_value(query, cx);
                }
            })
            .detach();
        });
    }
    let mut group = false;
    let handle = app
        .open_window(size(px(width * zoom), px(740. * zoom)), |window, cx| {
            let surface = build(window, cx);
            group = matches!(&surface, Surface::Shell(_));
            let host = cx.new(|_| surface);
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(host, window, cx).bordered(false))
            })
        })
        .expect("headless window");
    let plates = app
        .update_window(handle.into(), |_, window, cx| {
            assert_eq!(window.scale_factor(), scale);
            let capture = arm(window, cx).expect("one active capture");
            let _ = window.draw(cx);
            window.render_to_image().expect("record scene");
            let CoverMap { plates, frames, .. } = capture
                .take_union(window, cx)
                .expect("complete stamped frame");
            assert!(!frames.is_empty());
            window.remove_window();
            plates
        })
        .expect("render");
    let glyphs = glyphs.take();
    if group {
        // The inactive custom tab owns a five-second order-book suspension timer.
        app.run_until_parked();
        app.advance_clock(std::time::Duration::from_secs(5));
        app.run_until_parked();
    }
    assert!(!glyphs.is_empty(), "a blank scene cannot prove coverage");
    Draw { glyphs, plates }
}

/// Render private subviews after arming, including the contents of transient chart cards.
fn sample(
    name: &str,
    suffix: char,
    backend: &gpui::Entity<crate::Backend>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    use crate::panels::{AssetsView, BtcMiniPanel, ChartPanel, CoreStatusView, DetectsPanel};
    let core = format!("CORE_{suffix}");
    match name {
        "CoinCells" => coins::row(suffix, cx),
        "Ceiling" => coins::ceiling(suffix, cx),
        "FaultCard" => CoreStatusView::fault_fixture(suffix, cx),
        "updates" => CoreStatusView::history_fixture(backend.clone(), window, cx),
        "Dust" => AssetsView::dust_fixture(1, core, cx).into_any_element(),
        "Trade" => trade::card(suffix, 10., true, cx).into_any_element(),
        "TradeResult" | "PercentOnly" => {
            trade::card('A', report::percent(suffix), name == "TradeResult", cx).into_any_element()
        }
        "Ratios" => crate::panels::tile::Face::ratio_fixture(suffix == 'B', cx),
        "WarningCard" => {
            ChartPanel::warning_fixture(format!("NODE_{suffix}"), backend.read(cx), cx)
        }
        "DetectsStrip" => DetectsPanel::strip_fixture(core, format!("RULE_{suffix}"), cx),
        "Detects" => {
            DetectsPanel::identity_fixture(core, format!("RULE_{suffix}"), cx).into_any_element()
        }
        "BtcMini" => BtcMiniPanel::market_fixture(
            vec![(1_700_000_000_000, 61000.), (1_700_000_001_000, 61234.)],
            window,
            cx,
        ),
        "Warnings" | "Queued" => moon_ui::v_flex()
            .size_full()
            .child(core_status::table(name == "Queued", suffix, window, cx))
            .into_any_element(),
        "Tooltip" => crate::panels::common::text_tooltip(core)(window, cx).into_any_element(),
        _ => panic!("missing sample {name}"),
    }
}

/// Use the registry or its typed constructor when the fixture needs a private view model.
fn panel(name: &'static str, scale: f32, suffix: char) -> Draw {
    let second = suffix == 'B';
    draw(scale, |window, cx| {
        let backend = super::tests::dock_backend(second, cx);
        backend.update(cx, |b, cx| {
            let store = b.session.store_mut();
            *store = fixtures::core_store(1, 1, 0, 1, 0);
            let core = store.core_mut(1).expect("synthetic core");
            match name {
                "Assets" | "Position" => assets::seed(core, suffix, name == "Position"),
                "Log" => log::seed(core, suffix),
                "News" => news::seed(core),
                _ => {}
            }
            if name == "Coins" {
                core.apply(FeedMsg::Status(ConnStatus::Disconnected));
            }
            let mut strategy = fixtures::strategy_row(0);
            strategy.name = if second { "UNIT_12" } else { "UNIT_11" }.into();
            let mut order = fixtures::order_row(0, std::slice::from_ref(&strategy));
            order.emulator = false;
            order.size = match suffix {
                'L' => 123_456.78,
                'B' => 23.125,
                _ => 23.124,
            };
            order.remaining_size = order.size;
            core.apply(FeedMsg::Strategies(vec![strategy]));
            core.apply(FeedMsg::Orders(vec![order].into()));
            if matches!(name, "Tile" | "Button") {
                editor::own::seed(b, name, suffix);
            }
            if matches!(name, "by-ip" | "updates" | "problems") {
                core_status::seed(b, name, suffix);
            }
            if matches!(name, "AutoCore" | "AutoServer") {
                core_status::seed(b, "flat", suffix);
                assert!(b.set_workspace_mode(
                    "UNIT_01",
                    moon_core::config::WorkspaceMode::AutoTrading,
                    cx
                ));
                assert!(b.select_auto_workspace_core("UNIT_01", Some(1), cx));
            }
        });
        let dock = match name {
            "by-ip" | "problems" => "CoreStatus",
            "Wallet" | "Position" => "Assets",
            "TradeWindow" => {
                return Surface::Hosted(trade::window(backend, suffix, 10., window, cx));
            }
            "DetachedPanel" => {
                return Surface::Hosted(detached::panel("News", backend, suffix, window, cx));
            }
            "Buttons" => {
                return Surface::Hosted(detached::panel(name, backend, suffix, window, cx));
            }
            "DetachedChart" => {
                return Surface::Hosted(crate::chart_tabs::DetachedChartHost::report_fixture(
                    backend, suffix, window, cx,
                ));
            }
            "FaultCard" | "Dust" | "Trade" | "WarningCard" | "Detects" | "DetectsStrip"
            | "Warnings" | "Queued" | "Tooltip" | "updates" | "CoinCells" | "Ceiling" => {
                return Surface::Sample(name, suffix, backend);
            }
            _ => name,
        };
        use crate::panels::{AlertsPanel, AssetsView, ReportPanel};
        match name {
            "AutoCore" | "AutoServer" => {
                let view = cx.new(|cx| {
                    crate::panels::CoreStatusView::restored_group(
                        backend,
                        "UNIT_01".into(),
                        window,
                        cx,
                    )
                });
                view.set_active(true, window, cx);
                view.update(cx, |panel, cx| {
                    panel.auto_fixture(suffix, name == "AutoServer", window, cx)
                });
                return Surface::Dock(Rc::new(view));
            }
            "Report" => {
                let view = cx.new(|cx| ReportPanel::new(backend, "UNIT_01".into(), window, cx));
                view.set_active(true, window, cx);
                report::seed(view.clone(), suffix, cx);
                return Surface::Dock(Rc::new(view));
            }
            "Alerts" => {
                let view = cx.new(|cx| AlertsPanel::new(backend, "UNIT_01".into(), window, cx));
                view.set_active(true, window, cx);
                alerts::seed(view.clone(), suffix, cx);
                return Surface::Dock(Rc::new(view));
            }
            "Wallet" => {
                let view =
                    cx.new(|cx| AssetsView::restored_group(backend, "UNIT_01".into(), window, cx));
                return Surface::Wallet(view, suffix);
            }
            "BtcMini" => return Surface::Sample(name, suffix, backend),
            "ExchangeBooks" => {
                return Surface::View(crate::panels::ExchangeBooksPanel::books_fixture(
                    suffix,
                    match suffix {
                        'L' => 123_456.78,
                        'B' => 124.,
                        _ => 123.,
                    },
                    cx,
                ));
            }
            _ => {}
        }
        let panel = registry::find(dock)
            .expect("registered dock")
            .build_docked(&backend, "UNIT_01", None, window, cx);
        panel.set_active(true, window, cx);
        Surface::Dock(panel)
    })
}

/// The test process has a single data root. Require the actual busy path and every
/// visible failure glyph under a plate, with both ordinary badges still readable.
fn chart_history_badges() {
    let path = moon_core::config::paths::db_dir_path()
        .display()
        .to_string();
    for scale in [1., 1.5, 2.] {
        let failed = draw_scene(scale, 4800., None, |_, _| Surface::HistoryBadges(true));
        assert!(
            failed.glyphs.iter().any(|g| g.text.contains(&path)),
            "missing busy path at {scale}"
        );
        assert!(
            failed.glyphs.iter().all(|g| failed.covers(g)),
            "uncovered chart failure at {scale}"
        );
        let public = draw(scale, |_, _| Surface::HistoryBadges(false));
        for label in [
            rust_i18n::t!("chart.trade_history.loading"),
            rust_i18n::t!("chart.trade_history.not_ready"),
        ] {
            assert!(public.glyphs.iter().any(|g| g.text.contains(&*label)));
        }
        assert!(public.glyphs.iter().all(|g| !public.covers(g)));
    }
}

/// Exercise resting fields with no matching rows and both kinds of in-panel database alert.
fn private_controls() {
    chart_history_badges();
    for name in [
        "Orders",
        "Alerts",
        "Report",
        "News",
        "ChartTabs",
        "DetachedChart",
        "Busy",
        "Recovered",
    ] {
        let notice = matches!(name, "Busy" | "Recovered");
        let scene = draw_scene(1.5, 2400., (!notice).then_some("QZX"), |window, cx| {
            let backend = super::tests::dock_backend(false, cx);
            match name {
                "ChartTabs" => Surface::View(
                    cx.new(|cx| {
                        crate::chart_tabs::ChartTabs::new(
                            backend,
                            "UNIT_01".into(),
                            None,
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    })
                    .into(),
                ),
                "DetachedChart" => Surface::Hosted(
                    crate::chart_tabs::DetachedChartHost::report_fixture(backend, 'A', window, cx),
                ),
                "Busy" | "Recovered" => {
                    let view = cx.new(|cx| {
                        crate::panels::ReportPanel::new(backend, "UNIT_01".into(), window, cx)
                    });
                    view.set_active(true, window, cx);
                    report::seed(view.clone(), 'A', cx);
                    view.update(cx, |panel, _| panel.report_notice_fixture(name == "Busy"));
                    Surface::Dock(Rc::new(view))
                }
                _ => {
                    let dock = registry::find(name)
                        .expect("registered dock")
                        .build_docked(&backend, "UNIT_01", None, window, cx);
                    dock.set_active(true, window, cx);
                    Surface::Dock(dock)
                }
            }
        });
        let tokens: &[&str] = match name {
            "Busy" => &["PROFILE_BUSY", "DRIVER_DETAIL"],
            "Recovered" => &["PROFILE_SNAPSHOT"],
            _ => &["QZX"],
        };
        for token in tokens {
            let mut found = false;
            for glyph in scene.glyphs.iter().filter(|g| g.text.contains(*token)) {
                found = true;
                assert!(scene.covers(glyph), "{name}: uncovered {glyph:?}");
            }
            assert!(found, "{name} did not draw {token}");
        }
    }
}

/// Exercise both the narrow viewport and an actual horizontal move of unknown replica columns.
fn scrolled_report() {
    let mut positions = Vec::new();
    for offset in [0., 120.] {
        let scene = draw_scene(1.5, 900., None, |window, cx| {
            let backend = super::tests::dock_backend(false, cx);
            let view =
                cx.new(|cx| crate::panels::ReportPanel::new(backend, "UNIT_01".into(), window, cx));
            view.set_active(true, window, cx);
            report::seed(view.clone(), 'A', cx);
            view.read(cx).scroll_report_fixture(offset, cx);
            Surface::Dock(Rc::new(view))
        });
        for token in ["FILE_", "REF_", "EXTRA_", "37.25"] {
            let mut glyphs = scene
                .glyphs
                .iter()
                .filter(|g| g.text.contains(token))
                .peekable();
            let first = glyphs.peek().expect("private Report column");
            if token == "FILE_" {
                positions.push(first.edges[0]);
            }
            assert!(
                glyphs.all(|g| scene.covers(g)),
                "exposed {token} at {offset}"
            );
        }
        assert!(
            scene
                .glyphs
                .iter()
                .any(|g| g.text.contains("4.50%") && scene.covers(g))
        );
    }
    assert!(positions[1] < positions[0], "Report table did not scroll");
}

/// A lost wrapper, truncated plate or missing cached child must expose its exact text and position.
#[test]
fn no_private_glyph_survives_outside_the_covers() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::no_private_glyph_survives_outside_the_covers"
        ),
        || {
            fixtures::on_visual_stack(|| {
                crate::test_locale::warm();
                private_controls();
                scrolled_report();
                let mut failed = Vec::new();
                let extra = [
                    "CoinCells",
                    "Ceiling",
                    "AutoCore",
                    "AutoServer",
                    "Dust",
                    "Position",
                    "Wallet",
                    "Trade",
                    "TradeWindow",
                    "DetachedPanel",
                    "DetachedChart",
                    "FaultCard",
                    "WarningCard",
                    "Warnings",
                    "Queued",
                    "Tooltip",
                    "by-ip",
                    "updates",
                    "problems",
                ];
                for name in DOCK_FIXTURES.iter().chain(DETECT_FIXTURES).chain(&extra) {
                    // Report every broken surface in the same run. Each pair gets fresh windows.
                    let result = std::panic::catch_unwind(|| {
                        for scale in [1., 1.5, 2.] {
                            let a = panel(name, scale, 'A');
                            let b = panel(name, scale, 'B');
                            if matches!(
                                *name,
                                "Orders"
                                    | "Report"
                                    | "Assets"
                                    | "Wallet"
                                    | "Trade"
                                    | "TradeWindow"
                                    | "ExchangeBooks"
                            ) {
                                let long = panel(name, scale, 'L');
                                let sums = |draw: &Draw| {
                                    draw.plates
                                        .iter()
                                        .filter(|p| p.kind == Kind::Sum)
                                        .copied()
                                        .collect::<HashSet<_>>()
                                };
                                assert!(!sums(&a).is_empty(), "{name} missing amounts");
                                assert_eq!(
                                    sums(&a),
                                    sums(&long),
                                    "{name} at {scale} leaked amount length"
                                );
                            }
                            for (here, other) in [(&a, &b), (&b, &a)] {
                                let private = here.private_against(other);
                                assert_fixture(name, scale, here, &private);
                                eprintln!(
                                    "{name} at {scale}: {} changed-run glyphs, {} plates",
                                    private.len(),
                                    here.plates.len()
                                );
                                for glyph in &private {
                                    assert!(
                                        here.covers(glyph),
                                        "{name} at {scale}: {glyph:?} outside {:?}",
                                        here.plates
                                    );
                                }
                                if matches!(*name, "Orders" | "Assets" | "CoreStatus" | "Coins") {
                                    assert!(
                                        private.iter().any(|g| g.text.contains("CORE_")),
                                        "{name} at {scale} did not paint its core: {:?}",
                                        here.glyphs.iter().map(|g| &g.text).collect::<HashSet<_>>()
                                    );
                                }
                                if *name == "Assets" {
                                    assert!(
                                        private
                                            .iter()
                                            .any(|g| matches!(&*g.text, "41.25" | "42.25")),
                                        "missing quantity in Assets: {:?}",
                                        private.iter().map(|g| &g.text).collect::<HashSet<_>>()
                                    );
                                }
                                if *name == "Orders" {
                                    assert!(
                                        private.iter().any(|g| g.text.starts_with("UNIT_1")),
                                        "missing strategy in Orders"
                                    );
                                    assert!(
                                        private.iter().any(|g| g.text.starts_with("23.12")),
                                        "missing size in Orders"
                                    );
                                    assert!(
                                        here.plates
                                            .iter()
                                            .any(|p| p.kind == Kind::Name(Alias::Strategy(1, 1)))
                                    );
                                    assert!(
                                        here.glyphs
                                            .iter()
                                            .any(|g| g.text.contains("XALPHA") && !here.covers(g))
                                    );
                                }
                                if *name == "Log" {
                                    assert!(
                                        here.glyphs.iter().all(|glyph| here.covers(glyph)),
                                        "Log must be opaque"
                                    );
                                }
                            }
                        }
                    });
                    if result.is_err() {
                        failed.push(*name);
                    }
                }
                if std::panic::catch_unwind(shell::check).is_err() {
                    failed.push("Shell");
                }
                assert!(failed.is_empty(), "failed leak fixtures: {failed:?}");
            });
        },
    );
}

/// Public news, the market strip and the BTC plot should have no private ink.
fn assert_fixture(name: &str, scale: f32, here: &Draw, private: &[&Glyph]) {
    let runs = || here.glyphs.iter().map(|g| &*g.text).collect::<HashSet<_>>();
    if matches!(name, "News" | "BtcMini" | "DetectsStrip") {
        if name == "News" {
            let placeholder = rust_i18n::t!("news.search");
            assert!(
                here.glyphs
                    .iter()
                    .any(|g| g.text.contains(&*placeholder) && !here.covers(g)),
                "empty search placeholder hidden"
            );
        }
        let expected = match name {
            "News" => "bulletin",
            "DetectsStrip" => "XALPHA",
            _ => "BTC",
        };
        assert!(
            private.is_empty(),
            "{name} exposed differing text: {private:?}"
        );
        assert!(
            here.glyphs
                .iter()
                .any(|g| g.text.contains(expected) && !here.covers(g)),
            "{name}: {:?}",
            runs()
        );
        return;
    }
    let required: &[&str] = match name {
        "Tile" => &["TILE_", ".25"],
        "Button" => &["BTN_"],
        "Report" => &[
            "FILE_", "REF_", "EXTRA_", "37.", "CORE_", "EXIT_", "SIGN_", "NOTE_", "CHAN_", "31.",
            "32.", "33.", "34.", "35.", "36.",
        ],
        "AutoCore" => &["CORE_", "FIND_"],
        "AutoServer" => &["CORE_", "HOST_", "FIND_"],
        "Alerts" => &["CORE_", "RULE_"],
        "Detects" => &["CORE_", "RULE_", "ZX"],
        "CoinCells" => &["CORE_", "71.", "72.", "73."],
        "Ceiling" => &["74"],
        "Log" => &["LINE_"],
        "by-ip" => &["HOST_", "192.0.2.", "CORE_", "LINUX_"],
        "updates" => &["HOST_", "PAST_", "ERR_", "B_"],
        "Queued" => &["HOST_", "CORE_", "Q_"],
        "Warnings" => &["HOST_", "CORE_"],
        "FaultCard" => &["CORE_", "STAGE_"],
        "WarningCard" => &["NODE_", "CORE_"],
        "ExchangeBooks" => &["C0"],
        "Wallet" => &[".25", "COMPACT_", "78"],
        "Trade" => &["CORE_"],
        "TradeWindow" => &["CORE_", "RULE_", ".25 USDT"],
        "DetachedPanel" => &["GROUP_"],
        "Buttons" => &["GROUP_", "PANEL_"],
        "DetachedChart" => &["TAB_"],
        "problems" => &["HOST_", "Paging", "CORE_"],
        _ => &["CORE_"],
    };
    for token in required {
        assert!(
            private.iter().any(|g| g.text.contains(token)),
            "{name} at {scale} missing {token}: {:?}",
            runs()
        );
    }
    let public = match name {
        "Detects" => Some("DRP"),
        "Ceiling" => Some("888"),
        "updates" => Some("7.70"),
        _ => None,
    };
    if let Some(token) = public {
        assert!(
            here.glyphs
                .iter()
                .any(|g| g.text.contains(token) && !here.covers(g)),
            "{name} hid public {token}: {:?}",
            runs()
        );
    }
    if name == "CoinCells" {
        assert!(
            private.iter().any(|g| g.text.starts_with("EX_")),
            "missing exchange: {:?}",
            runs()
        );
        assert!(
            here.plates
                .iter()
                .any(|p| p.kind == Kind::Name(Alias::Core(7)))
        );
    }
    if name == "Wallet" {
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("61.25") || g.text.contains("62.25")),
            "wallet amount missing: {:?}",
            runs()
        );
    }
    if name == "updates" {
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("7.73") && g.text.contains('X')),
            "missing named legend: {:?}",
            runs()
        );
        assert!(
            private.iter().any(|g| matches!(&*g.text, "XA" | "XB")),
            "missing named badge: {:?}",
            runs()
        );
        assert!(
            here.glyphs
                .iter()
                .any(|g| &*g.text == "7.74" && !here.covers(g)),
            "plain version hidden"
        );
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("7.71") && g.text.contains("B_")),
            "named build missing from the version column: {:?}",
            runs()
        );
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("B_") && !g.text.contains("7.71")),
            "named build missing from the target column: {:?}",
            runs()
        );
    }
    if matches!(name, "AutoCore" | "AutoServer") {
        let subject = if name == "AutoCore" { "CORE_" } else { "HOST_" };
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("CORE_") && g.edges[1] < (150. * scale) as u32),
            "missing pinned chip"
        );
        assert!(
            private
                .iter()
                .any(|g| g.text.contains(subject) && g.edges[1] > (400. * scale) as u32),
            "missing {subject} legend"
        );
    }
    if name == "TradeWindow" {
        for caption in [
            rust_i18n::t!("trade_window.traces.drawn", own = 17, inherited = 3),
            rust_i18n::t!("trade_window.source.candles_ticks_disabled", min = 1),
        ] {
            assert!(
                here.glyphs.iter().any(|g| g.text.contains(&*caption)),
                "missing {caption}: {:?}",
                runs()
            );
        }
        assert!(
            private
                .iter()
                .any(|g| matches!(&*g.text, "202.0" | "204.0")),
            "missing trade quantity: {:?}",
            runs()
        );
        trade::check_mutations(here, private);
    }
    if name == "ExchangeBooks" {
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("623") || g.text.contains("624")),
            "missing header size: {:?}",
            runs()
        );
        assert!(
            private
                .iter()
                .any(|g| g.text.contains("123") || g.text.contains("124")),
            "missing own size: {:?}",
            runs()
        );
    }
    // The private part has a fixed advance during capture. Check the actual quantities,
    // proceeds and public suffixes independently of how the font shapes them.
    if name == "Trade" {
        for amounts in [["101", "102"], ["+202", "+204"]] {
            assert!(
                private.iter().any(|g| amounts.contains(&g.text.as_ref())),
                "missing {amounts:?}: {:?}",
                runs()
            );
        }
        for token in ["50%", "USDT"] {
            assert!(
                here.glyphs
                    .iter()
                    .any(|g| g.text.contains(token) && !here.covers(g)),
                "hidden {token}: {:?}",
                runs()
            );
        }
    }
    assert!(
        !private.is_empty(),
        "{name} at {scale} painted no private text"
    );
    if matches!(name, "Coins" | "Dust") {
        assert!(
            here.glyphs.iter().any(|g| {
                let text = &*g.text;
                (text.starts_with(": ") || text.starts_with(" · "))
                    && g.index > 2
                    && !here.covers(g)
            }),
            "{name} at {scale}: public context hidden: {:?}",
            runs()
        );
    }
}

/// A missing cover must fail on the common prefix as well as the differing final character.
#[test]
fn deliberately_broken_wrapper_exposes_the_entire_run() {
    crate::test_support::fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let broken = draw(1.5, |_, _| Surface::Control("CORE_A", false));
        let protected = draw(1.5, |_, _| Surface::Control("CORE_B", true));
        let leaked = broken.private_against(&protected);
        assert_eq!(leaked.len(), 6);
        assert!(leaked.iter().all(|g| !broken.covers(g)));
        assert!(
            protected
                .private_against(&broken)
                .iter()
                .all(|g| protected.covers(g))
        );
    });
}

/// The dock-only chart stack is drawn in the Shell fixture, the two Detects modes separately.
#[test]
fn every_surface_has_a_leak_fixture() {
    let docks: Vec<_> = registry::DOCK_PANELS.iter().map(|kind| kind.name).collect();
    assert_eq!(docks, DOCK_FIXTURES);
    let mut fixtures = DOCK_FIXTURES.to_vec();
    fixtures.push("ChartTabs");
    fixtures.extend_from_slice(DETECT_FIXTURES);
    assert_eq!(windows::PROVEN_PANELS, fixtures);
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::every_surface_has_a_leak_fixture"),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                app.update(super::observe_layers);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let handle = app.open_window(size(px(1600.), px(800.)), |window, cx| {
                    let shell = cx.new(|cx| {
                        crate::shell::Shell::new(
                            backend.clone(),
                            "UNIT_01".into(),
                            None,
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    crate::window::windowing::frame(Root::new(shell, window, cx))
                });
                app.update(|cx| {
                    use crate::panels::{ReportScope, open_scoped_report};
                    let single = ReportScope::for_coin(1, "XALPHA");
                    let many =
                        ReportScope::for_coins(vec![1], vec!["XALPHA".into(), "XBETA".into()])
                            .unwrap();
                    open_scoped_report(backend.clone(), single, None, None, cx);
                    let singleton = backend.read(cx).report_window.expect("single Report");
                    let before = cx.windows();
                    open_scoped_report(backend.clone(), many, None, None, cx);
                    let independent = cx
                        .windows()
                        .into_iter()
                        .find(|window| !before.contains(window))
                        .expect("independent Report");
                    let b = backend.read(cx);
                    assert_eq!(b.report_window, Some(singleton));
                    assert_eq!(windows::kind_of(b, singleton.into()), ReportWindow::Panel);
                    assert_eq!(windows::kind_of(b, independent), ReportWindow::Panel);
                    assert_eq!(b.multi_coin_windows[0].window_id(), independent.window_id());
                });
                app.update_window(handle.into(), |_, window, cx| {
                    assert_eq!(
                        windows::kind_of(backend.read(cx), handle.into()),
                        ReportWindow::Never
                    );
                    backend.update(cx, |b, _| {
                        b.assets_window = Some(handle);
                        assert_eq!(windows::kind_of(b, handle.into()), ReportWindow::Panel);
                        b.assets_window = None;
                        b.group_windows.insert("UNIT_01".into(), handle);
                    });
                    assert_eq!(
                        windows::kind_of(backend.read(cx), handle.into()),
                        ReportWindow::Group
                    );
                    let capture = arm(window, cx).expect("arm group");
                    let _ = window.draw(cx);
                    let map = capture.take_union(window, cx).expect("proven group");
                    assert!(!map.frames.is_empty());
                    window.remove_window();
                })
                .expect("group");
                for window in app.windows() {
                    app.update_window(window, |_, w, _| w.remove_window())
                        .expect("close Report");
                }
                app.run_until_parked();
                drop(backend);
                app.run_until_parked();
            });
        },
    );
}
