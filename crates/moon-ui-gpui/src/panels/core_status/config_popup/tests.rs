//! Regression tests for the Core Status alert-configuration popover metrics.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, div, px,
};
use moon_core::config::Language;
use moon_ui::v_flex;
use rust_i18n::t;

use super::{
    COL_CHART, COL_NAME, COL_SOUND, COLS, RowControls, WARN_ROWS, WarnCfgMetrics, WarnRow,
    caption_for, warn_cfg_metrics, warn_row_el,
};
use crate::design;
use crate::test_scale::{DISPLAY_SCALES, bounds_of, draw_at};

/// `config_popup.rs:WarnCfgMetrics::resolve` must retain `ui.max(font_w)` for horizontal sizing;
/// simplifying it to `font_w` lets UI-scaled checkboxes, steppers, and the play button overflow
/// their columns when the UI scale is wider than the font scale.
#[test]
fn ui_scale_controls_set_the_horizontal_extent() {
    let metrics = WarnCfgMetrics::resolve(1.5, 1.0, 9.0, 11.0, 39.0);

    // 676 is the independently specified base row width (eight columns plus seven gaps; the sound column
    // is wide enough for every built-in sound name), and the
    // popover adds 16px of slack before the same UI-or-font scale is applied.
    assert!(
        (metrics.row_w() - 1014.0).abs() < 0.01,
        "the UI-dominant row must be 676 * 1.5 px, not font-width-sized"
    );
    assert!(
        (metrics.content_w() - 1038.0).abs() < 0.01,
        "the popover content must retain its independently specified 16px scaled slack"
    );
}

/// `config_popup.rs:WarnCfgMetrics::resolve` must retain `.max(action_h)` in `ctrl_h`; dropping it
/// clips the 32px Action-sized sound dropdown at Font-slider +6 inside a 28px control band.
#[test]
fn font_deltas_keep_the_control_band_as_tall_as_the_action_dropdown() {
    let cases = [
        // (font-width scale, caption px, body px, Action height, row px, content px, caption band,
        //  control band). These are derived from the published font-slider contract, not from the
        //  metrics implementation: 676px row plus 16px slack at delta 0, then font-width scaling.
        (1.0, 9.0, 11.0, 26.0, 676.0, 692.0, 12.0, 28.0),
        (
            13.0 / 11.0,
            11.0,
            13.0,
            28.0,
            798.9091,
            817.8182,
            14.3,
            28.0,
        ),
        (
            17.0 / 11.0,
            15.0,
            17.0,
            32.0,
            1044.7273,
            1069.4545,
            19.5,
            32.0,
        ),
    ];

    for (font_w, cap_px, body_px, action_h, row_w, content_w, cap_h, ctrl_h) in cases {
        let metrics = WarnCfgMetrics::resolve(1.0, font_w, cap_px, body_px, action_h);

        assert!(
            (metrics.row_w() - row_w).abs() < 0.01,
            "row width must fit its columns"
        );
        assert!(
            (metrics.content_w() - content_w).abs() < 0.01,
            "content width must fit the row and its slack"
        );
        assert!(
            (metrics.cap_h - cap_h).abs() < 0.01,
            "caption band must fit its font line box"
        );
        assert!(
            (metrics.ctrl_h - ctrl_h).abs() < 0.01,
            "control band must fit the Action dropdown at every required font delta"
        );
    }
}

/// Whether a row has a chart checkbox: the two API axes have no per-second history to draw.
fn has_chart(id: &str) -> bool {
    !id.starts_with("api")
}

/// The alert table with stand-ins for its controls.
struct Table;

impl Render for Table {
    /// Draw every production row in the popover's content box and the panel's mono family.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = warn_cfg_metrics(cx);
        let blank = || div().into_any_element();
        let rows = WARN_ROWS.iter().map(|row| {
            let WarnRow { id, name, params } = row;
            let id = *id;
            let controls = RowControls {
                on: blank(),
                chart: has_chart(id).then(blank),
                params: params()
                    .iter()
                    .map(|param| (caption_for(&param.cap, param.unit), blank()))
                    .collect(),
                sound: blank(),
            };
            warn_row_el(m, id, t!(*name).to_string(), id == "cpu", controls, cx)
        });
        v_flex()
            .debug_selector(|| "content".into())
            .w(px(m.content_w()))
            .font_family(design::mono())
            .children(rows)
    }
}

/// Every caption stays over its own control and every row name is whole, a row without a chart
/// checkbox names none, and the popover still fits the narrowest group window.
#[gpui::test]
fn warning_columns_hold_their_captions_in_every_language(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    // The popover's own padding and border around the content.
    let popover_chrome = 14.0;
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for scale in DISPLAY_SCALES {
            let mut visual = draw_at(cx, (1400.0, 800.0), scale, Table);
            let content = bounds_of(&mut visual, "content".into());
            assert!(
                f32::from(content.size.width) + popover_chrome
                    <= crate::window::group_window::GROUP_WINDOW_MIN_W,
                "the popover outgrows the narrowest window: {content:?} ({})",
                language.code()
            );
            for WarnRow { id, name, params } in &WARN_ROWS {
                let at = format!("{} x{scale} {id}", language.code());
                let name =
                    visual.update(|_, cx| design::mono_body_text_width(cx, &t!(*name), 400.0));
                let cell = bounds_of(&mut visual, format!("cs-warn-{id}-ctl{COL_NAME}"));
                assert!(
                    name <= f32::from(cell.size.width),
                    "the row name is cut ({at})"
                );
                let drawn = |col: usize| match col {
                    COL_NAME => false,
                    COL_CHART => has_chart(id),
                    COL_SOUND => true,
                    col if col > COL_CHART => col - COL_CHART - 1 < params().len(),
                    _ => true,
                };
                for col in 0..COLS {
                    let selector = format!("cs-warn-{id}-cap{col}");
                    if !drawn(col) {
                        let selector: &'static str = Box::leak(selector.into_boxed_str());
                        assert!(visual.debug_bounds(selector).is_none(), "{selector} ({at})");
                        continue;
                    }
                    let caption = bounds_of(&mut visual, selector);
                    let cell = bounds_of(&mut visual, format!("cs-warn-{id}-ctl{col}"));
                    assert!(
                        caption.origin.x + px(0.01) >= cell.origin.x
                            && caption.right() <= cell.right() + px(0.01),
                        "caption {col} runs over its neighbour: {caption:?} in {cell:?} ({at})"
                    );
                    assert!(
                        cell.right() <= content.right(),
                        "column {col} left the box ({at})"
                    );
                }
            }
            visual.update(|window, _| window.remove_window());
        }
    }
}
