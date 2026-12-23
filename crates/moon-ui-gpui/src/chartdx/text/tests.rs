//! Unit tests for chart text values, currency units, and label sizing.
//!
//! Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
//! would shadow the built-in `#[test]` attribute and make it expand recursively (CONTRIBUTING.md).
use crate::chartdx::text::{
    cursor_ref_price, fmt_prospective_order_size, hvol_value_caption, volume_scale_label,
};

/// The price-line colour alone can disappear against a pink or green ladder bar.
#[test]
fn ladder_highlight_reads_on_both_sides_in_every_chart_palette() {
    use crate::chartdx::ChartEngine;
    use crate::contrast::contrast_ratio;
    use moon_core::config::ChartThemeSet;

    let themes = ChartThemeSet::default();
    let mut chart = ChartEngine::new(0., themes.light.clone());
    for theme in [themes.light, themes.dark, themes.obsidian] {
        chart.set_theme(theme.clone());
        let state = chart.state.borrow();
        assert_eq!(state.ladder_volume_ink(Some([12, 34, 56])), 0x0c2238);
        let [_, r, g, b] = state.ladder_volume_ink(None).to_be_bytes();
        let ink = [r, g, b];
        assert_ne!(ink, theme.axis_label);
        for (bid, side) in [(true, theme.book_bg_bid), (false, theme.book_bg_ask)] {
            let level = theme.resolved_book_level(bid);
            for bg in [side, theme.book_bg] {
                let bar = std::array::from_fn(|i| {
                    let base = f32::from(bg[i]);
                    (base + (level[i] * 255. - base) * theme.book_level_alpha).round() as u8
                });
                for ground in [bg, bar] {
                    let ratio = contrast_ratio(ink, ground);
                    assert!(ratio >= 4.5, "{ink:?} on {ground:?}: {ratio}");
                }
            }
        }
    }
}

/// A second duration formatter or a hover-only rectangle label would lose the persisted
/// measurement, whole-second rounding, or the ruler's localized two-unit spelling.
#[test]
fn rectangle_measurements_reuse_ruler_duration_at_rest_and_while_drawing() {
    use moon_chart::figures::{FigureBuffers, FigureView, build_figure_geometry};
    use moon_core::figures::tools::Rect;
    use moon_core::figures::{DrawStyle, FigNode, Figure, FigureKind};

    let _locale = crate::test_locale::force("ru");
    for (span_ms, expected) in [
        (10_900.0, "10с"),
        (60_000.0, "1м 00с"),
        (11_100_000.0, "3ч 05м"),
        (183_600_000.0, "2д 03ч"),
    ] {
        for reverse in [false, true] {
            let (a, b) = if reverse {
                (span_ms, 0.0)
            } else {
                (0.0, span_ms)
            };
            let fig = Figure::new(
                FigureKind::Rect(Rect {
                    a: FigNode::new(a, 100.0),
                    b: FigNode::new(b, 110.0),
                }),
                DrawStyle::default(),
                0.0,
            );
            for draft in [false, true] {
                let mut zones = Vec::new();
                let mut hlines = Vec::new();
                let mut segs = Vec::new();
                let mut markers = Vec::new();
                let mut labels = Vec::new();
                build_figure_geometry(
                    if draft { None } else { Some(&fig) },
                    draft.then_some(&fig),
                    FigureView {
                        epoch_ms: 0.0,
                        hovered: None,
                        selected: None,
                        dragging: None,
                    },
                    &mut FigureBuffers {
                        zones: &mut zones,
                        hlines: &mut hlines,
                        segs: &mut segs,
                        markers: &mut markers,
                        labels: &mut labels,
                    },
                );
                assert_eq!(labels.len(), 1);
                assert!(
                    labels[0].visible(false),
                    "line labels off must keep the measurement"
                );
                let text = super::figure_label_text(&labels[0].text, None).unwrap();
                let expected = if draft {
                    format!("+10.00% · {expected}")
                } else {
                    expected.to_string()
                };
                assert_eq!(text, expected);
            }
        }
    }
    let falling = moon_chart::figures::LabelValue::RectSpan {
        duration_ms: 10_900.0,
        price_move: Some((100.0, 90.0)),
    };
    assert_eq!(
        super::figure_label_text(&falling, None).unwrap(),
        "-10.00% · 10с"
    );
}

/// A figure's price must read like the axis beside it: a magnitude-based format printed
/// `0.0000` on a small-price market, and narrowing to `f32` would misprint a large price's last
/// tick (`150000.13` is `150000.125` in `f32`).
#[test]
fn figure_price_label_follows_the_axis_format() {
    use moon_chart::figures::LabelValue::Price;

    for (price, tick, expected) in [
        (0.000_001_23, Some(0.000_000_01), "123 sat"),
        (0.000_001_23, None, "123.0 sat"),
        (150_000.13, Some(0.01), "150000.13"),
    ] {
        assert_eq!(
            super::figure_label_text(&Price(price), tick).unwrap(),
            expected
        );
    }
}

/// Removing the suffix would again present quote turnover as a bare coin count (issue #486).
/// The figure is the scale's own tiered format (issue #579): lowercase `k` after a space, one
/// place in the `1–9.99 k` tier, and the `$` right after the suffix.
#[test]
fn volume_scale_label_identifies_dollar_turnover() {
    assert_eq!(
        volume_scale_label(1_600.0, "USDT", 200.0, |_| 48.0).as_deref(),
        Some("1.6 k$")
    );
    assert_eq!(
        volume_scale_label(1_600.0, "USDC", 200.0, |_| 48.0).as_deref(),
        Some("1.6 k$")
    );
    assert_eq!(
        volume_scale_label(1_600.0, "USD", 200.0, |_| 48.0).as_deref(),
        Some("1.6 k$")
    );
}

/// Hard-coding dollars would mislabel BTC and EUR markets, including small BTC turnover — which
/// prints bare: under five units the scale format would have rounded the `k` figure to `0.00`.
#[test]
fn volume_scale_label_preserves_the_markets_non_dollar_unit() {
    assert_eq!(
        volume_scale_label(0.125, "BTC", 200.0, |_| 72.0).as_deref(),
        Some("0.125 BTC")
    );
    assert_eq!(
        volume_scale_label(93_200.0, "EUR", 200.0, |_| 72.0).as_deref(),
        Some("93 k EUR")
    );
}

/// Measuring only the number would clip a long quote; never truncate its currency identity.
#[test]
fn volume_scale_label_requires_room_for_the_complete_currency() {
    let measure = |text: &str| {
        assert_eq!(text, "1.8 k LONGQUOTE");
        112.0
    };
    assert_eq!(
        volume_scale_label(1_800.0, "LONGQUOTE", 112.0, measure).as_deref(),
        Some("1.8 k LONGQUOTE")
    );
    assert!(volume_scale_label(1_800.0, "LONGQUOTE", 111.0, measure).is_none());
    assert!(volume_scale_label(1_800.0, "", 200.0, |_| 0.0).is_none());
}

/// An 80px zone used to offer the caption only 40px. `23 k$` fits in that half and `0.50 k$`
/// does not, which is the bare line on the quieter stretches. Restoring the half-zone width
/// argument on `volume_scale_label` drops this caption again.
#[test]
fn hvol_value_on_a_narrow_zone_still_names_the_longer_tier() {
    let caption = hvol_value_caption([0.0, 10.0, 80.0, 400.0], 200.0, 500.0, "USDT", true, |_| {
        panic!("a left-edge readout must not consult width")
    })
    .expect("the longer tier is still a value");
    assert_eq!(caption.text, "0.50 k$");
    assert_eq!((caption.x, caption.ax), (4.0, 0.0));
    assert_eq!((caption.y, caption.ay), (199.0, 1.0));
}

/// The tier the trader could already read stays just above the line, on the edge they picked.
#[test]
fn hvol_value_short_tier_stays_above_the_line() {
    let caption = hvol_value_caption(
        [0.0, 10.0, 80.0, 400.0],
        200.0,
        23_000.0,
        "USDT",
        true,
        |_| panic!("a left-edge readout must not consult width"),
    )
    .expect("23 k$");
    assert_eq!(caption.text, "23 k$");
    assert_eq!(
        (caption.x, caption.y, caption.ax, caption.ay),
        (4.0, 199.0, 0.0, 1.0)
    );
}

/// A right-edge readout that fits the zone stays on that edge. One wider than the zone moves
/// to the left edge: anchored on the right it would run off the pane and the digits would clip.
#[test]
fn hvol_value_right_edge_moves_inside_when_wider_than_the_zone() {
    let fits = hvol_value_caption(
        [0.0, 10.0, 80.0, 400.0],
        200.0,
        23_000.0,
        "USDT",
        false,
        |text| {
            assert_eq!(text, "23 k$");
            20.0
        },
    )
    .expect("fits");
    assert_eq!((fits.x, fits.ax), (76.0, 1.0));

    let wide = hvol_value_caption(
        [0.0, 10.0, 80.0, 400.0],
        200.0,
        500.0,
        "USDT",
        false,
        |text| {
            assert_eq!(text, "0.50 k$");
            90.0
        },
    )
    .expect("wider than the zone, still shown");
    assert_eq!(wide.text, "0.50 k$");
    assert_eq!((wide.x, wide.ax), (4.0, 0.0));
}

/// The zone top is the pane top, and chart text is clipped to the pane. A caption placed above
/// a line on that edge used to land entirely outside the clip. Scale line box is 17px
/// (`11.5 + 1.5 + 4`); room above needs `level - 1 - 17 >= zone top`.
#[test]
fn hvol_value_on_the_zone_top_stays_inside_the_zone() {
    let zone = [12.0, 100.0, 160.0, 400.0];
    let on_the_edge = hvol_value_caption(zone, 100.0, 23_000.0, "USDT", true, |_| {
        panic!("a left-edge readout must not consult width")
    })
    .expect("top level");
    assert_eq!(on_the_edge.text, "23 k$");
    assert_eq!((on_the_edge.y, on_the_edge.ay), (101.0, 0.0));

    // Boundary: 118 leaves the 17px box touching the zone top from inside; 117 does not.
    let still_above =
        hvol_value_caption(zone, 118.0, 23_000.0, "USDT", true, |_| 0.0).expect("above");
    assert_eq!((still_above.y, still_above.ay), (117.0, 1.0));
    let flips = hvol_value_caption(zone, 117.0, 23_000.0, "USDT", true, |_| 0.0).expect("below");
    assert_eq!((flips.y, flips.ay), (118.0, 0.0));
}

/// Carved, the zone is the pane's left strip. Overlaid, it is the plot's left strip, inset by
/// whatever the axis gutter took. Both are the same caption decision on different boxes.
#[test]
fn hvol_value_carved_and_overlay_zones_both_name_the_level() {
    let level = 250.0;
    let carved = hvol_value_caption(
        [0.0, 0.0, 160.0, 500.0],
        level,
        875_300_000.0,
        "USDT",
        true,
        |_| panic!("a left-edge readout must not consult width"),
    )
    .expect("carved");
    let overlay = hvol_value_caption(
        [48.0, 0.0, 160.0, 500.0],
        level,
        875_300_000.0,
        "USDT",
        true,
        |_| panic!("a left-edge readout must not consult width"),
    )
    .expect("overlay");
    assert_eq!(carved.text, "875.3 m$");
    assert_eq!(overlay.text, carved.text);
    assert_eq!(carved.x, 4.0);
    assert_eq!(overlay.x, 52.0);
    assert_eq!((carved.y, carved.ay), (249.0, 1.0));
    assert_eq!(overlay.y, carved.y);
}

/// No zone, a line that does not cross it, a non-finite turnover, or a quote that cannot name
/// a unit: there is nothing honest to print. An empty quote stays blank rather than a unitless
/// number; that is not the bare-line bug, which had a unit and dropped the longer spelling.
#[test]
fn hvol_value_without_a_zone_or_a_unit_has_no_caption() {
    let refuse = |_: &str| panic!("no caption is measured");
    assert!(
        hvol_value_caption([0.0, 0.0, 0.0, 400.0], 10.0, 23_000.0, "USDT", true, refuse).is_none()
    );
    assert!(
        hvol_value_caption(
            [0.0, 40.0, 80.0, 100.0],
            10.0,
            23_000.0,
            "USDT",
            true,
            refuse
        )
        .is_none()
    );
    assert!(
        hvol_value_caption(
            [0.0, 0.0, 80.0, 100.0],
            50.0,
            f32::NAN,
            "USDT",
            true,
            refuse
        )
        .is_none()
    );
    assert!(
        hvol_value_caption([0.0, 0.0, 80.0, 100.0], 50.0, 23_000.0, "", true, refuse).is_none()
    );
}

const LAST: f32 = 100.0;
const BOOK: Option<(f32, f32)> = Some((99.5, 100.5));

#[test]
fn above_the_last_price_measures_from_the_best_ask() {
    assert_eq!(cursor_ref_price(BOOK, LAST, 110.0), 100.5);
}

#[test]
fn below_the_last_price_measures_from_the_best_bid() {
    assert_eq!(cursor_ref_price(BOOK, LAST, 90.0), 99.5);
}

#[test]
fn the_last_price_itself_counts_as_above() {
    // The boundary must land on one side deterministically; matching the cursor block's own
    // `price >= last`, it takes the ask.
    assert_eq!(cursor_ref_price(BOOK, LAST, LAST), 100.5);
}

#[test]
fn without_a_book_the_reference_is_the_last_price() {
    // No book for the market yet, or the order book switched off for the window: `market.rs`
    // clears `book_best` in both cases rather than leaving a frozen bid/ask behind.
    assert_eq!(cursor_ref_price(None, LAST, 110.0), LAST);
    assert_eq!(cursor_ref_price(None, LAST, 90.0), LAST);
}

#[test]
fn a_one_sided_book_reads_the_same_from_either_direction() {
    // `best_bid_ask` reports the single populated side in both positions, so both directions
    // measure from it rather than one of them silently reverting to the last price.
    let one_sided = Some((100.5, 100.5));
    assert_eq!(cursor_ref_price(one_sided, LAST, 110.0), 100.5);
    assert_eq!(cursor_ref_price(one_sided, LAST, 90.0), 100.5);
}

/// The chart-specific order-size helper must preserve meaningful fractions without fixed zeros.
///
/// Replacing the shared formatter with fixed hundredths makes these literal display contracts red.
#[test]
fn prospective_order_size_label_uses_shared_compact_formatter() {
    assert_eq!(fmt_prospective_order_size(1_500.0), "1.5 k");
    assert_eq!(fmt_prospective_order_size(10_000.0), "10 k");
    assert_eq!(fmt_prospective_order_size(1_000_000.0), "1 m");
    assert_eq!(fmt_prospective_order_size(50.0), "50");
}

/// The retained chart render path must call the chart-specific compact order-size helper.
///
/// Restoring the former fixed-hundredths expression fails this source-wiring oracle even when the
/// helper's direct tests remain green. The value now reaches the crosshair through
/// `text::cursor_labels`, which places it, so the wiring is the order-size field's formatter.
#[test]
fn prepare_wires_prospective_order_size_label() {
    let source = include_str!("prepare.rs");

    assert!(source.contains("order_size: prospective_usd.map(fmt_prospective_order_size)"));
    assert!(!source.contains("format!(\"{usd:.2}\")"));
}

/// The chart time step must be fitted to the plot width and the captions measured in the font.
///
/// Breakage this pins: feeding the step a fixed caption count, or literal widths, makes the axis
/// sparse on wide plots or lets captions overlap once their real width differs, even though the
/// pure helper's direct tests remain green.
#[test]
fn prepare_fits_the_time_step_to_measured_captions() {
    let source = include_str!("prepare.rs");
    let compact: String = source.split_whitespace().collect();

    assert!(
        compact.contains("moon_chart::axes::time_step(window_ms/1000.0,plot_w,&widths)"),
        "prepared time steps must receive the plot width and the measured caption widths"
    );
    assert!(
        compact.contains("self.measure_text(ctx,&label).width.as_f32()"),
        "caption widths must be measured in the axis font"
    );
}

/// The cursor's volume readout is drawn larger than an order-line label at every slider setting.
///
/// Breakage this pins: routing the readout back through the plain label size — the shape it had
/// before — makes the two equal again, and the extra clamp keeps the bump from pushing the largest
/// setting past the bound the label size is held to.
#[test]
fn the_volume_readout_sits_above_the_label_size_and_stays_clamped() {
    use crate::chartdx::text::{READOUT_FONT_BUMP, label_font_px, readout_font_px};

    for delta in [-6.0, -2.0, 0.0, 3.0, 12.0] {
        assert_eq!(
            readout_font_px(delta),
            label_font_px(delta) + READOUT_FONT_BUMP,
            "the readout follows the slider, one fixed step above the label"
        );
    }
    // Both ends stay inside the bound `label_font_px` exists to hold.
    assert_eq!(readout_font_px(1_000.0), 40.0);
    assert_eq!(readout_font_px(-1_000.0), 6.0 + READOUT_FONT_BUMP);
}

/// The Sells-to-zone cursor badge is larger than the neighbouring readout at every slider
/// setting that still has room under the shared 40 px cap.
///
/// Breakage this pins: routing the badge back through `readout_font_px` or `label_font_px`
/// (issue #675 — a mode marker that inherited the readout style) makes the two equal again.
#[test]
fn the_mode_badge_sits_above_the_readout_and_the_control_tier() {
    use crate::chartdx::text::{cursor_badge_font_px, readout_font_px};
    use crate::design::BODY_TEXT;

    for delta in [-6.0, -2.0, 0.0, 3.0, 12.0] {
        let badge = cursor_badge_font_px(delta);
        let readout = readout_font_px(delta);
        assert!(
            badge > readout,
            "the mode badge must read larger than the neighbouring readout at delta {delta}"
        );
        assert!(
            badge >= BODY_TEXT,
            "the mode badge must not fall below the control-tier body at delta {delta}"
        );
    }
    assert_eq!(cursor_badge_font_px(1_000.0), 40.0);
}

/// The bottom-volume scale labels are larger and heavier than ordinary axis text.
///
/// Breakage this pins: restoring the axis size or the regular face for the two reference-line
/// labels, which are read against the bars rather than against an empty gutter.
#[test]
fn volume_scale_labels_are_larger_and_bolder_than_the_axis() {
    let source = include_str!("mod.rs");

    assert!(source.contains("const VOLUME_SCALE_FONT_SIZE: f32 = FONT_SIZE + 1.5;"));
    assert!(source.contains("const VOLUME_SCALE_WEIGHT: FontWeight = FontWeight::SEMIBOLD;"));

    let prepare: String = include_str!("prepare.rs")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        prepare.contains("self.draw_volume_scale_text(ctx,&label,label_x,y,label_ax,0.5,ink,)?")
            || prepare
                .contains("self.draw_volume_scale_text(ctx,&label,label_x,y,label_ax,0.5,ink)?"),
        "the band's scale labels must take the volume-scale face, not the axis one"
    );
    // The labels hang off the bracket's ticks, and the bracket stands where the shaders stand
    // it: one rule in `moon_chart::volume_bars`, read here for the text and carried to the GPU
    // as the uniform's signed inset. A label placed from an edge of its own would part from the
    // stem the moment either rule moved.
    assert!(
        prepare.contains(
            "letbracket_x=plot_left+moon_chart::volume_bars::scale_bracket_offset(plot_w,volume_scale_right);"
        ),
        "the scale labels must place from the shared bracket rule"
    );
    assert!(
        prepare.contains(
            "letlabel_x=bracket_x+moon_chart::volume_bars::VOLUME_SCALE_TICK_PX+moon_chart::volume_bars::VOLUME_SCALE_LABEL_GAP_PX;"
        ),
        "a label prints after the tick at its level"
    );
}

/// With the captions-over-volume switch on, the caption pass is told the band is not there while
/// the band's own scale labels keep the real height.
///
/// Breakage this pins: zeroing the shared `volume_band_h` instead of the caption input, which
/// would drop the max/avg labels onto the plot floor; or forgetting the switch on the caption
/// input, which is the whole feature.
#[test]
fn captions_over_volume_hide_the_band_from_the_caption_pass_only() {
    let prepare: String = include_str!("prepare.rs")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        prepare.contains("volume_band_h:iflabels_over_volume{0.0}else{volume_band_h},"),
        "the caption input alone must lose the band under the switch"
    );
    // The scale labels are placed from the real band, before the caption input is built.
    let scale_at = prepare
        .find("lety=plot_bottom-band*frac;")
        .expect("the scale labels place from the band height");
    let captions_at = prepare
        .find("volume_band_h:iflabels_over_volume")
        .expect("the caption input applies the switch");
    assert!(scale_at < captions_at);
}

/// A reference line too close to the band floor keeps its label off the plot's bottom edge.
///
/// Breakage this pins: the former fixed 6px threshold, which was already under half the axis line
/// height and would let the larger scale face hang past the plot once it grew.
#[test]
fn a_scale_label_is_skipped_rather_than_hung_past_the_band_floor() {
    use crate::chartdx::text::volume_scale_label_fits;

    // The max line sits at the band's own top, so it fits as soon as the band is tall enough.
    assert!(volume_scale_label_fits(72.0, 1.0));
    // The average line rides low on a shallow band: no room, so no label.
    assert!(!volume_scale_label_fits(40.0, 0.1));
    assert!(!volume_scale_label_fits(0.0, 1.0));
    // The boundary is the label's own half line height, not a constant.
    let half = (11.5 + 1.5 + 4.0) * 0.5;
    assert!(volume_scale_label_fits(half, 1.0));
    assert!(!volume_scale_label_fits(half - 0.01, 1.0));
}
