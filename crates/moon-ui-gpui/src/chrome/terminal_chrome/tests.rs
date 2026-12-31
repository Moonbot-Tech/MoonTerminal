//! Regression coverage for terminal-header geometry helpers.

use super::fit_header_core_trigger;
use moon_core::config::WorkspaceMode;

thread_local! {
    /// Simulate a changing last price when the fixture has no exchange connection.
    pub(crate) static TEST_QUOTE: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// `terminal_chrome.rs:fit_header_core_trigger` must add chrome to the fitted label width, not the
/// maximum label budget. Replacing `label_w` with `max_label_w` recreates the large empty tail for
/// ordinary server names while still passing the overflow cap.
#[test]
fn header_core_trigger_follows_content_until_the_label_cap() {
    let measure = |text: &str| text.chars().count() as f32;

    let short = fit_header_core_trigger("AB", 10.0, 4.0, measure);
    let capped = fit_header_core_trigger("ABCDEFGHIJK", 10.0, 4.0, measure);

    assert_eq!(short, ("AB".to_string(), 6.0));
    // Last eight characters stay. The old prefix cut ended in the ellipsis and hid the tail.
    assert_eq!(capped, ("A…DEFGHIJK".to_string(), 14.0));
    assert!(capped.0.ends_with("DEFGHIJK"));

    let tight = fit_header_core_trigger("ABCDEFGHIJKLMNOP", 9.0, 4.0, measure);
    assert_eq!(tight.0, "…IJKLMNOP");
    let forced = fit_header_core_trigger("ABCDEFGHIJKLMNOP", 4.0, 1.0, measure);
    assert!(forced.0.ends_with("IJKLMNOP"), "{}", forced.0);
}

/// Body of one function, cut at the next item so a later function cannot satisfy the assert.
fn fn_body<'a>(source: &'a str, name: &str) -> &'a str {
    let rest = source
        .split(&format!("fn {name}("))
        .nth(1)
        .unwrap_or_else(|| panic!("{name}"));
    let end = rest
        .find("\nfn ")
        .into_iter()
        .chain(rest.find("\npub"))
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

/// The core pill's caret is the workspace glyph, centered, and absent in Auto.
///
/// MoonUI's built-in caret is an 8px glyph pinned 5px from the top. Auto must stay caret-free.
#[test]
fn header_core_pill_caret_matches_the_workspace_glyph() {
    let source = include_str!("../terminal_chrome.rs");
    let pill = fn_body(source, "header_core_pill");
    let workspace = fn_body(source, "workspace_pill");
    assert!(pill.contains(".caret(false)"));
    assert!(pill.contains("if !auto"));
    assert!(pill.contains("MoonButtonSize::tier_icon_size(MoonSize::Xs)"));
    assert!(workspace.contains("MoonButtonSize::tier_icon_size(MoonSize::Xs)"));
    assert!(pill.contains("MoonDisclosureDirection::DownUp"));
    assert!(workspace.contains("MoonDisclosureDirection::DownUp"));
    assert!(pill.contains("let caret_top = (trigger_h - design::ui_value(cx, caret_size)) / 2.0"));
    assert!(!workspace.contains("fn header_core_pill("));
}

/// A cheap coin keeps its digits instead of reading as zero, and only a dollar market prints «$».
#[test]
fn ticker_price_keeps_its_digits_and_real_currency() {
    use super::ticker_price;
    assert_eq!(ticker_price(0.00001234, "USDT"), "0.00001234$");
    assert_eq!(ticker_price(0.5, "USDC"), "0.5$");
    assert_eq!(ticker_price(65000.0, "USDT"), "65 000$");
    assert_eq!(ticker_price(0.00001234, "BTC"), "0.00001234 BTC");
    assert_eq!(ticker_price(65000.0, "TRY"), "65 000 TRY");
    assert_eq!(
        ticker_price(0.5, ""),
        "0.5",
        "an unknown currency is no dollar"
    );
}

/// The compact header must expose the full currency and stale marker on hover.
#[test]
fn compact_balance_keeps_the_total_and_status() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    let total = 123_456_789_012.34;
    let value =
        super::balance_text(Some((super::BalanceState::Stale, 7654.32, total)), false).tooltip;
    assert!(value.contains(&format!(
        "{} / {} USDT",
        super::fmt::usd_grouped(7654.32),
        super::fmt::usd_grouped(total)
    )));
    assert!(
        value
            .lines()
            .next()
            .unwrap()
            .ends_with(&rust_i18n::t!("assets.balance_stale").to_string())
    );
}

/// `terminal_chrome.rs` must keep stale header callbacks passive in Auto and revalidate ticker
/// navigation against the current rail-owned core.
///
/// Mutation: restore `select_auto_workspace_core` in the selector callback or replace the ticker's
/// authorized request with `open_on_main`. Either change lets header chrome bypass the Shell rail.
#[test]
fn header_callbacks_cannot_bypass_auto_rail_authority() {
    let source = include_str!("../terminal_chrome.rs");
    let selector = source
        .split("fn core_selector(")
        .nth(1)
        .expect("core selector must exist");

    assert!(!selector.contains("select_auto_workspace_core"));
    assert!(selector.contains("if b.workspace_mode(&group) == WorkspaceMode::AutoTrading"));
    assert!(source.contains("b.open_on_main_if_authorized(Some(&group), (core, market), false)"));
}

/// Exercise the controlled header picker without opening a session or writing layout.toml.
struct ModeProbe {
    mode: WorkspaceMode,
    open: bool,
    picks: usize,
    root: gpui::FocusHandle,
}

impl gpui::Render for ModeProbe {
    /// Use the same focus recovery and mode callbacks as the shell, with in-memory state.
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled};
        crate::hotkeys::restore_root_focus(&self.root, window, cx);
        let host = cx.entity();
        let target = host.clone();
        moon_ui::h_flex()
            .track_focus(&self.root)
            .h(crate::design::header_height_px(cx))
            .child(super::workspace_mode_picker(
                self.mode,
                self.open.then(|| {
                    crate::shell::lite_popup::picker::Room::new(
                        window.viewport_size().width.into(),
                        window,
                    )
                }),
                move |open, app| {
                    host.update(app, |probe, cx| {
                        probe.open = open;
                        cx.notify();
                    })
                },
                move |mode, app| {
                    target.update(app, |probe, cx| {
                        probe.mode = mode;
                        probe.picks += 1;
                        cx.notify();
                    })
                },
                cx,
            ))
    }
}

/// Measure complete labels independently of wrapping, ellipsis or clipping on the row.
fn mode_text_width(
    visual: &mut gpui::VisualTestContext,
    key: &str,
    weight: gpui::FontWeight,
    text_size: gpui::Pixels,
) -> gpui::Pixels {
    let text = rust_i18n::t!(key).to_string();
    visual.update(|window, _| {
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..gpui::font(crate::design::ui_font())
            },
            ..gpui::TextRun::default()
        }];
        window
            .text_system()
            .shape_line(text.into(), text_size, &runs, None)
            .width
    })
}

/// Fit independently shaped full strings into the preset's space. Reserve two borders,
/// two insets, two gaps, a radio slot and the outer picker padding.
fn expected_mode_size(visual: &mut gpui::VisualTestContext) -> gpui::Pixels {
    use crate::design;
    use gpui::{FontWeight, px};
    let (preset, sizes) = visual.update(|_, app| {
        (
            crate::shell::lite_popup::popup_width(1280., app),
            [
                design::t_body_lg(app),
                design::t_body(app),
                design::t_body_step_px(app, -1.),
            ],
        )
    });
    let room = px(preset - 2. - 4. * 10. - 20. - 26.);
    for size in sizes {
        let name = mode_text_width(visual, "workspace.mode.classic", FontWeight::SEMIBOLD, size);
        let description = [
            "workspace.mode.auto_description",
            "workspace.mode.classic_description",
        ]
        .map(|key| mode_text_width(visual, key, FontWeight::NORMAL, size));
        if name.ceil() + description[0].max(description[1]).ceil() < room {
            return size;
        }
    }
    panic!("mode descriptions no longer fit at the minimum readable size");
}

/// Check the actual radio dot, text columns and hit targets in an anchored popover.
fn check_mode_layout(visual: &mut gpui::VisualTestContext, width: f32, mode: WorkspaceMode) {
    use crate::design::COMPACT_HEADER_W;
    use gpui::{FontWeight, px};
    let text_size = expected_mode_size(visual);
    let popup = visual
        .debug_bounds("header-workspace-mode:popup")
        .expect("popup");
    let title = visual.debug_bounds("picker-title").expect("title");
    let close = visual
        .debug_bounds("header-workspace-mode-close")
        .expect("dismiss");
    assert!(
        popup.left() >= px(0.) && popup.right() <= px(width),
        "{}: {popup:?}",
        &*rust_i18n::locale()
    );
    assert!(title.right() <= close.left() && close.right() <= popup.right());
    let wide = width > COMPACT_HEADER_W;
    if wide {
        let preset = visual.update(|_, app| crate::shell::lite_popup::popup_width(width, app));
        assert!(
            popup.size.width < px(preset),
            "{}: {popup:?}",
            &*rust_i18n::locale()
        );
    }
    let mut bottom = title.bottom().max(close.bottom());
    for (row, name, description, label, key, dot, selected) in [
        (
            "preset-row-0",
            "preset-name-0",
            "preset-description-0",
            "workspace.mode.auto",
            "workspace.mode.auto_description",
            "header-workspace-mode-auto:dot",
            WorkspaceMode::AutoTrading,
        ),
        (
            "preset-row-1",
            "preset-name-1",
            "preset-description-1",
            "workspace.mode.classic",
            "workspace.mode.classic_description",
            "header-workspace-mode-manual:dot",
            WorkspaceMode::Classic,
        ),
    ] {
        let row = visual.debug_bounds(row).expect("mode row");
        let name = visual.debug_bounds(name).expect("name");
        let desc = visual.debug_bounds(description).expect("description");
        assert_eq!(visual.debug_bounds(dot).is_some(), mode == selected);
        assert!(
            bottom <= row.top() && row.bottom() <= popup.bottom(),
            "{key} at {width}: after {bottom:?}, row {row:?}, popup {popup:?}, name {name:?}, desc {desc:?}"
        );
        assert!(popup.left() <= row.left() && row.right() <= popup.right());
        assert!(
            row.left() <= name.left()
                && desc.right() <= row.right()
                && desc.bottom() <= row.bottom()
        );
        assert!(
            name.size.width
                >= mode_text_width(visual, label, FontWeight::SEMIBOLD, text_size) - px(0.5),
            "{name:?}"
        );
        if width < COMPACT_HEADER_W {
            assert!(name.bottom() <= desc.top());
        } else {
            assert!(name.top() == desc.top() && name.right() <= desc.left());
        }
        if wide {
            let needed = mode_text_width(visual, key, FontWeight::NORMAL, text_size);
            assert!(
                desc.size.width >= needed - px(0.5) && desc.size.height == name.size.height,
                "{} {key} needs {needed:?}, got {desc:?} beside {name:?}",
                &*rust_i18n::locale()
            );
        }
        bottom = row.bottom();
    }
    assert!(visual.debug_bounds("preset-row-2").is_none());
}

/// A mode change, dismiss and change back must all leave the shell receiving keyboard events.
fn exercise_mode_picker(cx: &mut gpui::TestAppContext, width: f32) {
    use gpui::{Modifiers, px, size};
    let win = cx.open_window(size(px(width), px(480.)), |_, cx| ModeProbe {
        mode: WorkspaceMode::Classic,
        open: false,
        picks: 0,
        root: cx.focus_handle(),
    });
    let mut visual = gpui::VisualTestContext::from_window(win.into(), cx);
    visual.simulate_frame();
    for (mode, click, expected) in [
        (
            WorkspaceMode::Classic,
            "preset-description-0",
            WorkspaceMode::AutoTrading,
        ),
        (
            WorkspaceMode::AutoTrading,
            "header-workspace-mode-close",
            WorkspaceMode::AutoTrading,
        ),
        (
            WorkspaceMode::AutoTrading,
            "preset-name-1",
            WorkspaceMode::Classic,
        ),
    ] {
        let pill = visual
            .debug_bounds("header-workspace-mode-pill")
            .expect("mode chip");
        visual.simulate_click(pill.center(), Modifiers::none());
        visual.simulate_frame();
        check_mode_layout(&mut visual, width, mode);
        let target = visual.debug_bounds(click).expect("selection or dismissal");
        visual.simulate_click(target.center(), Modifiers::none());
        visual.simulate_frame();
        assert!(visual.debug_bounds("header-workspace-mode:popup").is_none());
        win.update(cx, |probe, window, _| {
            assert_eq!(probe.mode, expected);
            assert!(probe.root.is_focused(window), "focus after {click}");
        })
        .expect("mode host");
    }
    visual.update(|window, _| window.remove_window());
}

/// Exercise compact content widths and a wide window.
#[gpui::test]
fn workspace_mode_picker_layout_and_switch(cx: &mut gpui::TestAppContext) {
    use crate::design::COMPACT_HEADER_W;
    use moon_core::config::{Language, UiThemeMode};
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
        UiThemeMode::Dark,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.),
                app,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for width in [COMPACT_HEADER_W / 2., COMPACT_HEADER_W, 1280.] {
                exercise_mode_picker(cx, width);
            }
        }
    }
}

/// Mount an open picker in the light theme. `width` is what the scale leaves for the content.
fn open_mode_picker(
    cx: &mut gpui::TestAppContext,
    width: f32,
    zoom: f32,
) -> (gpui::WindowHandle<ModeProbe>, gpui::VisualTestContext) {
    use gpui::{px, size};
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        )
    });
    let win = cx.open_window(size(px(width * zoom), px(480. * zoom)), |_, cx| ModeProbe {
        mode: WorkspaceMode::Classic,
        open: true,
        picks: 0,
        root: cx.focus_handle(),
    });
    let mut visual = gpui::VisualTestContext::from_window(win.into(), cx);
    visual.update(|window, app| window.set_content_zoom(zoom, app));
    visual.simulate_frame();
    visual.simulate_frame();
    (win, visual)
}

/// The circle is part of its row: a press on it picks the mode once and closes the list, and it
/// adds no keyboard stop of its own.
#[gpui::test]
fn mode_circle_switches_exactly_once(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let (win, mut visual) = open_mode_picker(cx, 1280., 1.);
    let stops = visual.update(|window, app| {
        let mut seen = Vec::new();
        loop {
            window.focus_next(app);
            let focused = window.focused(app).expect("a keyboard stop");
            if seen.contains(&focused) {
                break seen.len();
            }
            seen.push(focused);
        }
    });
    assert_eq!(stops, 3, "both rows and the dismiss button");
    let circle = visual
        .debug_bounds("header-workspace-mode-auto:box")
        .expect("circle");
    visual.simulate_click(circle.center(), gpui::Modifiers::none());
    visual.simulate_frame();
    assert!(visual.debug_bounds("header-workspace-mode:popup").is_none());
    win.update(&mut visual, |probe, window, _| {
        assert_eq!((probe.mode, probe.picks), (WorkspaceMode::AutoTrading, 1));
        assert!(probe.root.is_focused(window));
    })
    .expect("mode host");
}

/// A fractional scale must not shave the name column below the word it was measured for.
#[gpui::test]
fn mode_names_stay_on_one_line_at_every_scale(cx: &mut gpui::TestAppContext) {
    use crate::design::COMPACT_HEADER_W;
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for zoom in [1., 1.15, 1.25, 1.3, 1.5, 2.] {
            for width in [COMPACT_HEADER_W / 2., COMPACT_HEADER_W, 1280.] {
                let (_, mut visual) = open_mode_picker(cx, width, zoom);
                let line = visual.debug_bounds("preset-name-0").expect("AUTO");
                let manual = visual.debug_bounds("preset-name-1").expect("MANUAL");
                assert_eq!(
                    manual.size.height, line.size.height,
                    "{language:?} at {width} x{zoom}: {manual:?}"
                );
                visual.update(|window, _| window.remove_window());
            }
        }
    }
}

/// The open list follows a language change without being reopened.
#[gpui::test]
fn open_mode_list_follows_the_language(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let (_, mut visual) = open_mode_picker(cx, 1280., 1.);
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        visual.update(|window, _| window.refresh());
        visual.simulate_frame();
        check_mode_layout(&mut visual, 1280., WorkspaceMode::Classic);
        let size = expected_mode_size(&mut visual);
        let longest = [
            "workspace.mode.auto_description",
            "workspace.mode.classic_description",
        ]
        .map(|key| mode_text_width(&mut visual, key, gpui::FontWeight::NORMAL, size))
        .into_iter()
        .fold(gpui::px(0.), gpui::Pixels::max);
        let drawn = visual
            .debug_bounds("preset-description-1")
            .expect("description");
        assert!(
            drawn.size.width < longest + gpui::px(24.),
            "{language:?}: the list kept the width of the previous language"
        );
    }
}

/// A real view gives passive controls the GPUI identity they use during layout.
struct WidthProbe {
    widths: super::HeaderWidths,
    change: fn(&mut super::widths::Labels),
}

impl gpui::Render for WidthProbe {
    /// Hold all unrelated inputs constant to distinguish one isolated change per draw.
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use super::{CoreFace, Ticker, widths::Labels};
        use crate::{chrome::MeasureStyle, update::UpdateState};

        let ticker = Ticker {
            base: "XALPHA".into(),
            currency: "USDT".into(),
            quote: None,
        };
        let mut labels = Labels {
            style: MeasureStyle::read(window, cx),
            width: 1600.,
            mode: WorkspaceMode::Classic,
            preset: "Example".into(),
            core: CoreFace {
                placeholder: false,
                auto: false,
                name: "CORE_A".into(),
                dot: 0,
            },
            trade_emu: Some(false),
            update: UpdateState::Hidden,
            market: Some(("USDT".into(), false)),
            overview: false,
            edited: false,
        };
        (self.change)(&mut labels);
        self.widths
            .measure(labels, Some(None), &ticker, 32., window, cx);
        gpui::div()
    }
}

impl super::HeaderWidths {
    /// The test display has a fixed DPI and folds zoom into it. Vary one input at a time
    /// so changing both in the same frame cannot hide a missing invalidation.
    pub(in crate::chrome) fn check_each_input(cx: &mut gpui::TestAppContext) {
        use super::widths::Labels;
        use crate::{chrome::tests::record, update::UpdateState};
        use moon_core::update::ReleaseVersion;

        type Change = fn(&mut Labels);
        let cases: &[(&str, Change)] = &[
            ("DPI", |l| l.style.presentation.scale *= 1.5),
            ("zoom", |l| l.style.presentation.zoom *= 1.25),
            ("rem", |l| l.style.presentation.rem += gpui::px(1.)),
            ("theme", |l| l.style.presentation.theme.palette.text ^= 1),
            ("language", |l| l.style.presentation.locale = "zh".into()),
            ("font", |l| l.style.fonts[0] ^= 1),
            ("mono", |l| l.style.fonts[1] ^= 1),
            ("width", |l| l.width -= 200.),
            ("mode", |l| l.mode = WorkspaceMode::AutoTrading),
            ("preset", |l| l.preset.push_str(" renamed")),
            ("core", |l| l.core.name.push_str(" second")),
            ("trade mode", |l| l.trade_emu = Some(true)),
            ("update", |l| {
                l.update = UpdateState::Available(ReleaseVersion::parse("v1.2.3").unwrap())
            }),
            ("currency", |l| l.market = Some(("USDC".into(), false))),
            ("currency picker", |l| {
                l.market = Some(("USDT".into(), true))
            }),
            ("overview", |l| l.overview = true),
            ("arranged", |l| l.edited = true),
        ];
        let handle = cx.add_window(|_, _| WidthProbe {
            widths: Self::default(),
            change: |_| {},
        });
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
        let mut sample = |change: Change| {
            handle
                .update(cx, |probe, _, _| probe.change = change)
                .unwrap();
            record::samples(&mut visual)
        };
        let _ = sample(|_| {});
        for &(name, change) in cases {
            assert!(sample(|_| {}).is_empty(), "{name} before");
            let changed = sample(change);
            assert!(changed.contains(&"measure-selectors"), "{name} {changed:?}");
            assert!(sample(change).is_empty(), "{name} repeated");
            assert!(
                sample(|_| {}).contains(&"measure-selectors"),
                "{name} reset"
            );
        }
    }
}
