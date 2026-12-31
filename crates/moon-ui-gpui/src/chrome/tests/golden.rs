//! Freeze the original renderers, including the actual overflow menu, before lists drive them.

use std::{collections::BTreeMap, fmt::Write as _, path::Path};

use gpui::{VisualTestContext, px, size};
use moon_core::{
    config::{Language, UiThemeMode, WorkspaceMode, presets::PresetMode},
    feed::{ExchangeId, FeedMsg},
    venue::CoreVenue,
};

use super::{
    legacy,
    record::{self, Frame, Row},
};
use crate::{
    chrome::lite::LiteSection::{self, ChartStrip, Header, Panels, Toolbar},
    chrome::lite::LiteView,
    presets::builtin::BUILTINS,
    shell::presets::tests::terminal::{self, Terminal},
    test_support::fixtures,
    window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W},
};
use moon_core::config::presets::{
    PresetId,
    edit::spare::{self, Spare, WindowFacts},
    sections::bars::{BarId, Item, RowState, controls::UPDATE},
};

const GROUP: &str = "UNIT_01";
const WIDTHS: [f32; 5] = [GROUP_WINDOW_MIN_W, 960., 1280., 1600., 2560.];

/// Use the existing synthetic window and real picker, including the wide manual-strategy face.
fn open() -> Terminal {
    open_with_cores(2)
}

/// The eleventh synthetic core starts a second real window group.
fn open_with_cores(cores: usize) -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(cores, app));
    backend.update(&mut cx, |b, _| {
        *b.session.store_mut() = fixtures::core_store(cores, 0, 0, 0, 0);
        for id in 1..=cores as u64 {
            b.session
                .seed_venue(id, CoreVenue::from_id(ExchangeId::new(id as _)), "USDT");
            let core = b.session.store_mut().core_mut(id).expect("fixture core");
            core.client_settings = Some(fixtures::client_settings(false, ""));
            let mut strategy = fixtures::strategy_row(0);
            strategy.kind = "Manual".into();
            strategy.kind_ordinal = crate::backend::MANUAL_STRATEGY_KIND;
            core.apply(FeedMsg::Strategies(vec![strategy]));
        }
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        b.auto_dock_automatic_persistence_allowed = true;
    });
    Terminal::open(cx, backend, GROUP, [1600., 900.], None)
}

/// The legacy chart tags the timeframe strip and candle popup with the same Lite key.
fn painted(row: &Row) -> impl Iterator<Item = &'static str> + '_ {
    let mut timeframes = row
        .controls
        .iter()
        .filter(|(k, _)| *k == "chart.candles")
        .count()
        == 2;
    row.controls.iter().map(move |&(key, _)| {
        if key == "chart.candles" && std::mem::take(&mut timeframes) {
            "chart.timeframes"
        } else {
            key
        }
    })
}

/// At full width a missing fixed neighbour or a reordering must fail independently of the fixture.
fn check_wide(t: &Terminal, frame: &Frame, section: LiteSection, auto: bool) {
    let (rows, facts) = t.cx.update(|cx| {
        let b = t.backend.read(cx);
        let view = LiteView::for_group(&b.layout, GROUP);
        let size_core = b.header_chart_core(GROUP).or_else(|| {
            crate::controls::toolbar::effective_chart_display_core(&t.backend, GROUP, cx)
        });
        (
            legacy::project(&view),
            WindowFacts {
                auto_overview: b.is_auto_overview_scope(GROUP),
                detached_charts: b
                    .detached_chart_windows
                    .iter()
                    .any(|(group, _)| group == GROUP),
                has_size_core: size_core.is_some(),
                // The fixture seeds both the base currency and the complete settings.
                has_market: true,
                has_trade_mode: true,
            },
        )
    });
    let inventory = spare::list(&rows, facts, &|id| {
        if *id == BarId::Detects && !auto {
            RowState::Off
        } else {
            RowState::Shown
        }
    });
    let id = match section {
        Header => BarId::Header,
        Toolbar => BarId::Trading,
        ChartStrip => BarId::Chart,
        Panels => BarId::Detects,
    };
    // The test updater never advertises a release. This fixed status has no shelf entry.
    let expected = rows
        .row(&id)
        .unwrap()
        .iter()
        .filter(|item| item.shown() && item.key() != UPDATE)
        .filter(|item| !inventory.outside.contains(&Spare::RowOff(item)))
        .filter(|item| !inventory.unseen.values().any(|items| items.contains(item)))
        .map(Item::key)
        .collect::<Vec<_>>();
    let actual = frame
        .rows
        .get(&section)
        .into_iter()
        .flat_map(painted)
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        expected,
        "{section:?} {facts:?} {}",
        &*rust_i18n::locale()
    );
}

/// Round only the final logical pixels. A stacked title reads top to bottom, then left to right.
fn line(frame: &mut Frame, section: LiteSection) -> String {
    let Some(row) = frame.rows.get_mut(&section) else {
        return "-".into();
    };
    let bounds = row.bounds.expect("painted row bounds");
    assert!(
        bounds.size.width > px(0.) && bounds.size.height > px(0.),
        "{section:?} {bounds:?}"
    );
    let stacked = section == Header
        && row
            .controls
            .iter()
            .any(|(_, rect)| rect.bottom() <= bounds.center().y);
    row.controls
        .sort_by_key(|(_, rect)| (stacked && rect.center().y > bounds.center().y, rect.left()));
    let mut text = format!("{section:?}");
    for px in [
        bounds.left(),
        bounds.top(),
        bounds.size.width,
        bounds.size.height,
    ] {
        write!(text, " {:.0}", f32::from(px)).unwrap();
    }
    for key in painted(row) {
        let label = key.split_once('.').expect("control key").1;
        match key {
            "toolbar.size_buttons" => write!(text, " sizes({})", row.sizes).unwrap(),
            "toolbar.sell_buttons" => write!(text, " sells({})", row.sells).unwrap(),
            _ => write!(text, " {label}").unwrap(),
        }
    }
    if !row.menu.is_empty() {
        text.push_str(" >");
        for key in &row.menu {
            write!(text, " {}", key.strip_prefix("toolbar-").unwrap_or(key)).unwrap();
        }
    }
    text
}

/// Repeated rectangles and control orders have one human-readable entry in the fixture.
#[derive(Default)]
struct Matrix {
    rows: Vec<String>,
    cases: String,
}

impl Matrix {
    /// A dash is an absent row, distinct from a mounted strip without controls.
    fn index(&mut self, frame: &mut Frame, section: LiteSection) -> String {
        let row = line(frame, section);
        if row == "-" {
            return row;
        }
        if let Some(i) = self.rows.iter().position(|v| v == &row) {
            return i.to_string();
        }
        self.rows.push(row);
        (self.rows.len() - 1).to_string()
    }

    /// The AUTO preset uses one tab strip for Report, Chart and Detects. Measure both foregrounds.
    fn observe(
        &mut self,
        t: &mut Terminal,
        case: &str,
        auto: bool,
        languages: &[Language],
        wide: bool,
    ) {
        let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
        let mut detects = BTreeMap::new();
        if auto {
            assert!(t.activate_panel("Detects"));
            for language in languages {
                rust_i18n::set_locale(language.code());
                let mut frame = record::capture(&mut visual);
                detects.insert(language.code(), self.index(&mut frame, Panels));
                if wide {
                    check_wide(t, &frame, Panels, auto);
                }
            }
        }
        assert!(t.activate_panel("ChartTabs"));
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for language in languages {
            rust_i18n::set_locale(language.code());
            // The strip folds from the preceding frame's measured space.
            visual.update(|window, app| {
                window.refresh();
                let _ = window.draw(app);
            });
            let mut frame = record::capture(&mut visual);
            let mut indices =
                [Header, Toolbar, ChartStrip, Panels].map(|row| self.index(&mut frame, row));
            if wide {
                for row in [Header, Toolbar, ChartStrip] {
                    check_wide(t, &frame, row, auto);
                }
                if !auto {
                    check_wide(t, &frame, Panels, auto);
                }
            }
            if let Some(d) = detects.get(language.code()) {
                indices[3].clone_from(d);
            }
            assert!(indices[..3].iter().all(|i| i != "-"), "{case} {indices:?}");
            groups.entry(indices).or_default().push(language.code());
        }
        for (indices, languages) in groups {
            writeln!(
                self.cases,
                "{case} {} {}",
                languages.join(","),
                indices.join(" ")
            )
            .unwrap();
        }
    }

    /// A presenter zoom changes the logical viewport as well as the theme.
    fn measure(&mut self, t: &mut Terminal, preset: &str, scope: &str, auto: bool) {
        let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
        for lite in [false, true] {
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(GROUP, |cfg| cfg.on = lite, cx)
            });
            let choice = if lite { "lite" } else { "full" };
            for zoom in [1., 2.] {
                visual.update(|window, app| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        app,
                    );
                    window.set_content_zoom(zoom, app);
                });
                for width in WIDTHS {
                    let height = if width == GROUP_WINDOW_MIN_W {
                        GROUP_WINDOW_MIN_H
                    } else {
                        900.
                    };
                    visual.simulate_resize(size(px(width), px(height)));
                    t.settle();
                    let viewport = visual.update(|window, _| window.viewport_size());
                    assert_eq!(viewport.width, px(width / zoom));
                    let case = format!("{preset} {scope} {choice} {width} {:.0}", zoom * 100.);
                    self.observe(t, &case, auto, &Language::ALL, width == 2560. && zoom == 1.);
                }
            }
        }
    }

    /// Store the independent row catalogue before the width and locale matrix.
    fn finish(self) -> String {
        let mut text = String::from("# id row x y width height controls > menu\n");
        for (i, row) in self.rows.iter().enumerate() {
            writeln!(text, "{i} {row}").unwrap();
        }
        text.push_str("# preset scope choice width zoom languages header trading chart detects\n");
        text.push_str(&self.cases);
        text
    }
}

/// All languages cover the longest label even where different controls have different winners.
fn measurements() -> String {
    let _locale = crate::test_locale::force("en");
    let mut matrix = Matrix::default();
    for preset in BUILTINS.iter() {
        let mut t = open();
        let auto = preset.mode == PresetMode::Auto;
        if auto {
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
            });
            t.settle();
        }
        t.choose(&preset.id);
        let name = preset.id.0.strip_prefix("builtin.").unwrap();
        if auto {
            for core in [None, Some(1)] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.select_auto_workspace_core(GROUP, core, cx);
                    assert_eq!(b.is_auto_overview_scope(GROUP), core.is_none());
                });
                let scope = if core.is_some() { "core" } else { "overview" };
                matrix.measure(&mut t, name, scope, true);
            }
        } else {
            matrix.measure(&mut t, name, "manual", false);
        }
    }
    matrix.finish()
}

/// Resolve the checked-in text next to this module, independently of the test runner's cwd.
fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chrome/tests/rows.txt")
}

/// Reordering a face, changing a fold or losing a strip must change the observed frame.
#[test]
fn legacy_rows_match_painted_frames() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::legacy_rows_match_painted_frames"),
        || {
            fixtures::on_visual_stack(|| {
                let expected = std::fs::read_to_string(fixture()).expect("frozen row measurements");
                let actual = measurements();
                for (i, (a, b)) in actual.lines().zip(expected.lines()).enumerate() {
                    assert_eq!(a, b, "row fixture line {}", i + 1);
                }
                assert_eq!(
                    actual.lines().count(),
                    expected.lines().count(),
                    "row coverage"
                );
            });
        },
    );
}

/// Count a specific layout pass independently of any other controls that also changed.
fn measured_once(samples: &[&str], name: &str) {
    assert_eq!(
        samples.iter().filter(|&&s| s == name).count(),
        1,
        "{name} in {samples:?}"
    );
}

/// A new selector or style must be measured once. Repeating the frame is free.
fn changed(
    visual: &mut VisualTestContext,
    what: &str,
    required: &[&str],
    change: impl FnOnce(&mut gpui::Window, &mut gpui::App),
) {
    let samples = record::trace(visual, change).measurements;
    for sample in required {
        assert!(
            samples.contains(sample),
            "{what} missing {sample} in {samples:?}"
        );
    }
    let repeat = record::capture(visual).measurements;
    assert!(repeat.is_empty(), "{what} repeated {repeat:?}");
}

/// Install a per-window choice and collect the first frame, before any observer can repaint it.
fn presentation(visual: &mut VisualTestContext, mode: UiThemeMode, zoom: f32) {
    use moon_ui::{MoonPalette, MoonTheme};
    let config = crate::startup::moon_theme_config_for_presentation(mode, zoom);
    let expected = MoonTheme::from_config(config.clone()).palette;
    let read = |visual: &mut VisualTestContext| {
        visual.update(|w, c| (MoonPalette::active(c), w.content_zoom()))
    };
    let before = read(visual);
    assert_ne!(before, (expected, zoom));
    changed(
        visual,
        "presentation",
        &["measure-selectors", "launcher"],
        |w, c| {
            MoonTheme::set_window_config(w, Some(config), c);
        },
    );
    assert_eq!(read(visual), (expected, zoom));
}

/// Real preset, account and row changes with an unchanged price and presentation.
fn header_values(t: &mut Terminal, visual: &mut VisualTestContext) {
    use moon_core::config::{
        paths,
        presets::{PresetName, Sections, sections::bars, user},
    };

    let mode = PresetMode::Manual;
    let id = t.backend.update(&mut t.cx, |b, _| {
        let copy = user::snapshot("Example", mode, Sections::new()).unwrap();
        b.presets
            .add_user(&paths::user_presets_dir(), copy, &[], false)
            .unwrap()
    });
    t.choose(&id);
    t.backend.update(&mut t.cx, |b, cx| {
        b.edit_lite(GROUP, |cfg| cfg.on = false, cx);
        b.set_active_trade_core(GROUP, 1);
    });
    t.settle();
    record::capture(visual);
    changed(visual, "rename", &["measure-selectors"], |_, app| {
        t.backend.update(app, |b, _| {
            assert_eq!(b.presets.active(GROUP, mode), id);
            b.presets
                .users
                .iter_mut()
                .find(|p| p.id == id)
                .unwrap()
                .name = PresetName::Text("Example with a much longer name".into());
        });
    });
    changed(visual, "core", &["measure-fixed"], |_, app| {
        t.backend.update(app, |b, _| {
            assert_eq!(b.active_trade_core(GROUP), Some(1));
            b.set_active_trade_core(GROUP, 2);
            assert_eq!(b.active_trade_core(GROUP), Some(2));
        });
    });
    changed(visual, "currency", &["measure-market"], |_, app| {
        t.backend.update(app, |b, _| {
            b.session
                .seed_venue(2, CoreVenue::from_id(ExchangeId::new(2)), "USDC");
        });
    });
    for amount in [12., 1234567.] {
        let samples = record::trace(visual, |_, app| {
            t.backend.update(app, |b, _| {
                let core = b.session.store_mut().core_mut(2).unwrap();
                let balance = &mut core.assets.global;
                balance.usd_rate_known = true;
                balance.free_usdt = amount;
                balance.total_usdt = amount + 5.;
                core.assets_rev += 1;
            });
        })
        .measurements;
        assert_eq!(samples, ["measure-free", "measure-total"]);
        assert!(record::capture(visual).measurements.is_empty());
    }
    // Storing the native order alone leaves the native fit in place. Add a second clock
    // through the editor so the same labels now need separate slot widths.
    let arranged = record::trace(visual, |_, app| {
        t.backend.update(app, |b, cx| {
            use moon_core::config::presets::edit::bars::{self as edit, BarOp, Source};
            let mut rows = bars::derive(&|_| true, 6, 6);
            let before_frame = rows.row(&BarId::Header).unwrap().len() - 1;
            edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Add("header.clock"),
                    row: BarId::Header,
                    index: before_frame,
                },
                42,
            )
            .unwrap();
            assert!(b.install_bars(GROUP, mode, Some(rows), cx));
            assert!(!b.bars(GROUP).is_native(&BarId::Header));
        });
    })
    .measurements;
    assert!(arranged.contains(&"measure-core"), "{arranged:?}");
    measured_once(&arranged, "measure-mark");
    assert!(record::capture(visual).measurements.is_empty());
    let zoomed = record::trace(visual, |w, cx| {
        let config = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.25);
        moon_ui::MoonTheme::set_window_config(w, Some(config), cx);
    });
    measured_once(&zoomed.measurements, "measure-mark");
    measured_once(&zoomed.measurements, "measure-timeframes");
    assert!(record::capture(visual).measurements.is_empty());
    changed(visual, "native", &["measure-fixed"], |_, app| {
        t.backend.update(app, |b, cx| {
            assert!(b.install_bars(GROUP, mode, None, cx));
        });
    });
}

/// Repaint alternating windows. The second zoom must never evict the first window's widths.
fn two_presentations(t: &mut Terminal, first: &mut VisualTestContext) {
    const PEER: &str = "UNIT_02";
    t.backend.update(&mut t.cx, |b, _| {
        b.presets.group_mut(PEER);
        b.layout
            .workspace_mode_by_group
            .insert(PEER.into(), WorkspaceMode::Classic);
    });
    t.open_peer(PEER, [2560., 1000.]);
    let handle = t.backend.read_with(&t.cx, |b, _| b.group_windows[PEER]);
    let mut second = VisualTestContext::from_window(handle.into(), &t.cx);
    record::capture(first);
    record::capture(&mut second);
    presentation(&mut second, UiThemeMode::Light, 1.5);
    // Zoom alone scales the finished row. Change the measured font too so a
    // shared single-entry cache cannot pass by returning identical metrics.
    let config = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.5)
        .with_font_delta(crate::design::DESIGN_FONT_DELTA + 1.);
    let resized = record::trace(&mut second, |w, cx| {
        moon_ui::MoonTheme::set_window_config(w, Some(config), cx);
    })
    .measurements;
    measured_once(&resized, "measure-timeframes");
    assert_eq!(first.update(|w, _| w.content_zoom()), 1.25);
    for window in [first, &mut second] {
        let samples = record::capture(window).measurements;
        assert!(samples.is_empty(), "cross-window {samples:?}");
    }
}

/// Count real GPUI samples on forced redraws and require the new price to reach paint.
#[test]
fn native_rows_remeasure_only_changed_labels() {
    use crate::chrome::terminal_chrome::TEST_QUOTE;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::native_rows_remeasure_only_changed_labels"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut t = open_with_cores(11);
                t.choose(&PresetId::builtin("scalping"));
                t.backend.update(&mut t.cx, |b, cx| {
                    b.edit_lite(GROUP, |cfg| cfg.on = false, cx)
                });
                let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
                visual.simulate_resize(size(px(2560.), px(900.)));
                TEST_QUOTE.set(Some(100.));
                t.settle();
                record::capture(&mut visual);
                assert!(visual.debug_bounds("header-quote:100").is_some());
                let unchanged = record::capture(&mut visual);
                assert!(
                    unchanged.measurements.is_empty(),
                    "unchanged row measured {:?}",
                    unchanged.measurements
                );
                TEST_QUOTE.set(Some(12345.));
                let price = record::capture(&mut visual);
                assert!(visual.debug_bounds("header-quote:12345").is_some());
                assert_eq!(price.measurements, ["measure-price", "measure-deltas"]);
                rust_i18n::set_locale("ru");
                let translated = record::capture(&mut visual);
                for sample in [
                    "measure-selectors",
                    "measure-fixed",
                    "measure-deltas",
                    "measure-timeframes",
                    "launcher",
                ] {
                    assert!(translated.measurements.contains(&sample), "{sample}");
                }
                assert!(record::capture(&mut visual).measurements.is_empty());
                crate::chrome::terminal_chrome::HeaderWidths::check_each_input(&mut t.cx);
                header_values(&mut t, &mut visual);
                let next = if visual.update(|_, cx| moon_ui::MoonPalette::active(cx).is_light()) {
                    UiThemeMode::Obsidian
                } else {
                    UiThemeMode::Light
                };
                presentation(&mut visual, next, 1.);
                presentation(&mut visual, next, 1.25);
                two_presentations(&mut t, &mut visual);
                TEST_QUOTE.set(None);
            });
        },
    );
}

/// Exercise the localized renderer once on a cold dictionary without repeating the full matrix.
#[test]
fn localized_row_on_a_cold_stack() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::localized_row_on_a_cold_stack"),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("ru");
                let mut t = open();
                t.choose(&PresetId::builtin("arbitrage"));
                let visual = VisualTestContext::from_window(t.window.into(), &t.cx);
                visual.simulate_resize(size(px(2560.), px(900.)));
                t.settle();
                Matrix::default().observe(
                    &mut t,
                    "arbitrage manual full 2560 100",
                    false,
                    &[Language::Ru],
                    true,
                );
            });
        },
    );
}

/// Check each overlay against a face painted before the tour began, with no placement
/// observers running during navigation. A missing target must also shorten the progress.
#[test]
fn native_tour_tracks_every_step_with_only_two_popup_anchors() {
    use crate::chrome::{controls::PopupAnchor, lite::LiteControl};
    use crate::tour::{self, TourTarget};
    use gpui::Modifiers;
    use moon_core::config::presets::sections::bars::controls::{PRESET, STOP};

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::native_tour_tracks_every_step_with_only_two_popup_anchors"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut t = open();
                t.choose(&PresetId::builtin("scalping"));
                t.backend.update(&mut t.cx, |b, cx| {
                    b.edit_lite(GROUP, |cfg| cfg.on = false, cx);
                    let rows = b.bars(GROUP);
                    for bar in [BarId::Header, BarId::Trading, BarId::Chart] {
                        assert!(rows.is_native(&bar), "{bar:?}");
                    }
                });
                let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
                visual.simulate_resize(size(px(2560.), px(900.)));
                t.settle();
                let frame = record::capture(&mut visual);
                let anchors = PopupAnchor::tracked(&mut visual);
                let targets = [
                    TourTarget::Presets,
                    TourTarget::Lite(LiteControl::WorkspaceMode),
                    TourTarget::Lite(LiteControl::ChartCoinSearch),
                    TourTarget::Lite(LiteControl::SizeButtons),
                    TourTarget::StopLoss,
                    TourTarget::Lite(LiteControl::SellButtons),
                    TourTarget::Lite(LiteControl::Live),
                    TourTarget::Lite(LiteControl::Strategies),
                    TourTarget::Lite(LiteControl::Screener),
                    TourTarget::Lite(LiteControl::Settings),
                ];
                visual.update(|w, c| tour::start(&t.backend, w, c));
                t.settle();
                for (i, target) in targets.into_iter().enumerate() {
                    let (section, key) = match target {
                        TourTarget::Lite(control) => (control.section(), control.key()),
                        TourTarget::Presets => (Header, PRESET),
                        TourTarget::StopLoss => (Toolbar, STOP),
                        TourTarget::Screener(_) => unreachable!(),
                    };
                    let face = frame.rows[&section]
                        .controls
                        .iter()
                        .find(|(k, _)| *k == key)
                        .unwrap_or_else(|| panic!("missing {key}"))
                        .1;
                    let (anchor, progress) = visual.update(|w, c| {
                        assert_eq!(tour::hold_in(w.window_handle(), c).unwrap().target, target);
                        tour::tests::anchor(w, c)
                    });
                    assert_eq!(progress, (i + 1, targets.len()), "{key}");
                    assert!(
                        anchor.unwrap().contains(&face.center()),
                        "{key}: {anchor:?} vs {face:?}"
                    );
                    let next = visual
                        .debug_bounds("tour-next")
                        .expect("tour button")
                        .center();
                    visual.simulate_mouse_move(next, None, Modifiers::none());
                    visual.simulate_click(next, Modifiers::none());
                    t.settle();
                }
                assert!(visual.update(|w, c| tour::hold_in(w.window_handle(), c).is_none()));
                let mut places: Vec<_> = anchors
                    .keys()
                    .map(|key| key.rsplit(':').next().unwrap())
                    .collect();
                places.sort_unstable();
                assert_eq!(
                    places,
                    [
                        LiteControl::ChartCoinSearch.key(),
                        LiteControl::Ticker.key()
                    ]
                );
            });
        },
    );
}

/// Explicit regeneration uses a clean synthetic profile, separate from the comparison run.
#[test]
#[ignore = "writes the original renderer measurements for review"]
fn write_legacy_row_baseline() {
    terminal::ignored(
        concat!(module_path!(), "::write_legacy_row_baseline"),
        || {
            std::fs::write(fixture(), measurements()).expect("write rows");
        },
    );
}
