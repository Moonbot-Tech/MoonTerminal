//! The group overview: its model and its layout in every locale.
//!
//! Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
//! shadows the built-in attribute and makes `#[test]` expand recursively.

use std::rc::Rc;

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled,
    VisualTestContext, Window, div, px,
};
use moon_core::config::{Language, UiThemeMode};
use moon_core::feed::StrategyRow;
use moon_core::session::store::CoreData;
use moon_ui::MoonTheme;

use super::{
    OverviewClick, OverviewModel, STOPPED_LISTED, StoppedCore, line, overview_model,
    overview_panel, toggle_quick,
};
use crate::strategies::filter::QuickFilter;
use crate::test_locale::force;

/// A synthetic strategy row; only `id`, `name` and `checked` matter to the overview.
fn row(id: u64, checked: bool) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("UNIT_{id:02}"),
        kind: "Test".to_string(),
        kind_ordinal: 0,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(checked),
        checked,
        is_short: false,
        fields: Vec::new(),
    }
}

/// A core holding `rows`, with its engine state `engine` (confirmed when `Some`).
fn core(rows: Vec<StrategyRow>, engine: Option<bool>) -> CoreData {
    let mut cd = CoreData::default();
    cd.strategies = rows;
    cd.strategies_running = engine;
    cd.strategies_running_confirmed = engine.is_some();
    cd
}

/// Tiles count only CONFIRMED engine states, and totals cover every core that has data.
/// A core that confirmed neither state is in neither tile and still counts toward the totals.
#[test]
fn the_model_counts_confirmed_states_and_lists_stopped_cores() {
    let running = core(vec![row(1, true), row(2, false)], Some(true));
    let stopped = core(vec![row(3, true)], Some(false));
    let unknown = core(vec![row(4, true)], None);
    let cores = vec![
        (1, "CORE_A".to_string()),
        (2, "CORE_B".to_string()),
        (3, "CORE_C".to_string()),
        (4, "CORE_D".to_string()),
    ];
    let model = overview_model(&cores, |id| match id {
        1 => Some(&running),
        2 => Some(&stopped),
        3 => Some(&unknown),
        _ => None,
    });
    assert_eq!(model.cores_running, 1);
    assert_eq!(model.cores_stopped, 1);
    assert_eq!((model.enabled, model.total), (3, 4));
    assert_eq!(model.open_orders, 0);
    assert_eq!(
        model.stopped,
        vec![StoppedCore {
            core: 2,
            name: "CORE_B".into(),
            strategies: 1,
        }]
    );
}

/// Quick filters are exclusive and a second click on the active chip removes it.
#[test]
fn a_quick_chip_toggles_and_replaces() {
    assert_eq!(
        toggle_quick(None, QuickFilter::Stopped),
        Some(QuickFilter::Stopped)
    );
    assert_eq!(
        toggle_quick(Some(QuickFilter::Stopped), QuickFilter::Stopped),
        None
    );
    assert_eq!(
        toggle_quick(Some(QuickFilter::Stopped), QuickFilter::Disabled),
        Some(QuickFilter::Disabled)
    );
}

/// The narrowest right pane the window allows: `params_panel` keeps a 420px minimum with 24px
/// padding on both sides.
const PANE_W: f32 = 420.0;

struct Host {
    model: OverviewModel,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(PANE_W)).px(px(24.0)).child(overview_panel(
            &self.model,
            Some(QuickFilter::Disabled),
            Rc::new(|_, _, _| {}),
            window.scale_factor(),
            cx,
        ))
    }
}

/// A model filling every block past its listed cap, with long synthetic names.
fn full_model() -> OverviewModel {
    OverviewModel {
        cores_running: 123,
        cores_stopped: 45,
        enabled: 12_345,
        activity_unknown: false,
        total: 67_890,
        open_orders: 9_999,
        stopped: (0..STOPPED_LISTED as u64 + 3)
            .map(|core| StoppedCore {
                core,
                name: format!("CORE_{core:02} long synthetic core name"),
                strategies: core as usize,
            })
            .collect(),
    }
}

/// `debug_bounds` keys on `&'static str`; a test-only leak of a few short ids is harmless.
fn leak(id: String) -> &'static str {
    Box::leak(id.into_boxed_str())
}

/// The laid-out bounds of a debug selector, panicking with the case when it is missing.
fn bounds(visual: &mut VisualTestContext, id: impl Into<String>, at: &str) -> Bounds<Pixels> {
    let id = id.into();
    visual
        .debug_bounds(leak(id.clone()))
        .unwrap_or_else(|| panic!("{id} not laid out ({at})"))
}

/// Whether the complete child rectangle is contained, allowing subpixel rounding.
fn inside(child: Bounds<Pixels>, parent: Bounds<Pixels>) -> bool {
    child.origin.x + px(0.5) >= parent.origin.x
        && child.right() <= parent.right() + px(0.5)
        && child.origin.y + px(0.5) >= parent.origin.y
        && child.bottom() <= parent.bottom() + px(0.5)
}

/// Every locale, full and empty: tiles, figures, blocks and chips stay inside the minimum pane.
/// Reintroducing truncation on stopped metadata must fail: each short trailing fact
/// needs enough laid-out width for its real text.
#[gpui::test]
fn the_overview_fits_the_narrowest_pane_in_every_locale(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    for language in Language::ALL {
        let _locale = force(language.code());
        for full in [true, false] {
            let model = if full {
                full_model()
            } else {
                OverviewModel::default()
            };
            let window = cx.open_window(gpui::size(px(PANE_W), px(2000.0)), |_, _| Host { model });
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            let at = format!("{} full={full}", language.code());
            let root = bounds(&mut visual, "ov-root", &at);
            assert!(
                f32::from(root.size.width) <= PANE_W - 48.0 + 0.5,
                "overview wider than its pane ({at})"
            );
            for id in ["ov-tiles", "ov-blocks", "ov-chips"] {
                assert!(
                    inside(bounds(&mut visual, id, &at), root),
                    "{id} escaped the pane ({at})"
                );
            }
            for index in 0..4 {
                let tile = bounds(&mut visual, format!("ov-tile-{index}"), &at);
                let value = bounds(&mut visual, format!("ov-tile-value-{index}"), &at);
                assert!(inside(tile, root), "tile {index} escaped ({at})");
                assert!(inside(value, tile), "tile {index} figure clipped ({at})");
            }
            let blocks_row = bounds(&mut visual, "ov-blocks", &at);
            let stopped = bounds(&mut visual, "ov-block-stopped", &at);
            assert!(
                inside(stopped, root),
                "ov-block-stopped escaped ({at}): block={stopped:?} root={root:?}"
            );
            assert!(
                (f32::from(stopped.size.width) - f32::from(blocks_row.size.width)).abs() <= 1.0,
                "stopped card must span the row ({at}): card={stopped:?} row={blocks_row:?}"
            );
            let none = visual.debug_bounds(leak("ov-block-stopped-none".into()));
            assert_eq!(none.is_some(), !full, "ov-block-stopped empty state ({at})");
            assert!(
                visual
                    .debug_bounds(leak("ov-block-pending".into()))
                    .is_none(),
                "pending card still laid out ({at})"
            );
            assert!(
                visual
                    .debug_bounds(leak("ov-chip-unconfirmed".into()))
                    .is_none(),
                "unconfirmed chip still laid out ({at})"
            );
            if full {
                for core in 0..STOPPED_LISTED {
                    let meta = bounds(&mut visual, format!("ov-stopped:{core}-meta"), &at);
                    let text = match core {
                        0 => rust_i18n::t!("strat.overview_core_empty").to_string(),
                        n => rust_i18n::t!("strat.overview_core_strats", n = n).to_string(),
                    };
                    let required = visual
                        .update(|_, cx| crate::design::mono_body_text_width(cx, &text, 400.0));
                    assert!(
                        meta.size.width + px(0.5) >= px(required),
                        "stopped metadata truncated ({at}): {text}"
                    );
                    assert!(inside(meta, root), "stopped metadata escaped ({at})");
                }
            }
            for filter in QuickFilter::ALL {
                let chip = bounds(&mut visual, format!("ov-chip-{}", filter.key()), &at);
                assert!(inside(chip, root), "chip {} escaped ({at})", filter.key());
            }
        }
    }
}

/// Production rows beside independent, explicitly wrapping text references.
struct LineHost {
    width: f32,
    name: String,
    meta: String,
}

impl Render for LineHost {
    /// Draw the real row and full-text oracles in the same font and available content width.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reference = |id: &'static str, text: &str| {
            let natural = crate::design::mono_body_text_width(cx, text, 400.0).ceil();
            div()
                .debug_selector(move || id.into())
                .w(px(natural.min(self.width - 24.0)))
                .font_family(crate::design::mono())
                .text_size(crate::design::t_body(cx))
                .whitespace_normal()
                .child(text.to_string())
        };
        div()
            .w(px(self.width))
            .child(line(
                "ov-test".into(),
                self.name.clone(),
                self.meta.clone(),
                OverviewClick::Core(1),
                Rc::new(|_, _, _| {}),
                window.scale_factor(),
                cx,
            ))
            .child(reference("name-reference", &self.name))
            .child(reference("meta-reference", &self.meta))
    }
}

/// An equal split or ellipsis would hide distinguishing last tokens; compare the production
/// cells with complete text at natural width and wrapped width, in every locale and row state.
#[gpui::test]
fn list_names_and_facts_remain_complete(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    for language in Language::ALL {
        let _locale = force(language.code());
        for width in [240.0, PANE_W - 48.0, 800.0] {
            for tail in ["LLM", "API"] {
                for meta in [
                    rust_i18n::t!("strat.overview_core_empty").to_string(),
                    rust_i18n::t!("strat.overview_core_strats", n = 12345).to_string(),
                ] {
                    let name = format!("CORE_ALPHA$18 ~ EX-XX / UNIT_LONG ACC # 46 {tail}");
                    let at = format!("{} width={width} tail={tail} meta={meta}", language.code());
                    let natural =
                        cx.update(|cx| crate::design::mono_body_text_width(cx, &name, 400.0));
                    let window = cx.open_window(gpui::size(px(width), px(1000.0)), |_, _| {
                        LineHost { width, name, meta }
                    });
                    let mut visual = VisualTestContext::from_window(window.into(), cx);
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let name = bounds(&mut visual, "ov-test-name", &at);
                    let meta = bounds(&mut visual, "ov-test-meta", &at);
                    for (actual, reference) in [(name, "name-reference"), (meta, "meta-reference")]
                    {
                        let expected = bounds(&mut visual, reference, &at);
                        assert!(
                            (f32::from(actual.size.width - expected.size.width)).abs() <= 1.0
                                && (f32::from(actual.size.height - expected.size.height)).abs()
                                    <= 0.5,
                            "incomplete text: {reference} actual={actual:?} expected={expected:?} ({at})"
                        );
                        assert!(
                            actual.origin.x >= px(12.0) && actual.right() <= px(width - 12.0 + 0.5),
                            "text outside row content ({at})"
                        );
                    }
                    assert!(
                        meta.origin.y >= name.bottom() || meta.origin.x >= name.right(),
                        "name and fact overlap ({at})"
                    );
                    if natural <= width - 24.0 {
                        assert!(
                            (f32::from(name.size.width) - natural).abs() <= 1.0,
                            "name lost its natural width ({at})"
                        );
                    } else {
                        assert!(name.size.height > px(20.0), "long name did not wrap ({at})");
                    }
                }
            }
        }
    }
}

/// A core name and its fact that fit on one line stay on it at every display scale: rounding their
/// width down to a device pixel drops the last letter to a second line.
#[gpui::test]
fn short_names_and_facts_stay_on_one_line_at_every_scale(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    for language in Language::ALL {
        let _locale = force(language.code());
        for scale in crate::test_scale::DISPLAY_SCALES {
            for letters in 1..=12 {
                let host = LineHost {
                    width: 800.0,
                    name: "X".repeat(letters),
                    meta: rust_i18n::t!("strat.overview_core_empty").to_string(),
                };
                let mut visual = crate::test_scale::draw_at(cx, (800.0, 300.0), scale, host);
                let at = format!("{} x{scale} {letters} letters", language.code());
                let line = visual.update(|_, cx| crate::design::t_body(cx));
                for selector in ["ov-test-name", "ov-test-meta"] {
                    let cell = bounds(&mut visual, selector, &at);
                    assert!(
                        cell.size.height < line * 2.0,
                        "{selector} wrapped: {cell:?} ({at})"
                    );
                }
                visual.update(|window, _| window.remove_window());
            }
        }
    }
}
