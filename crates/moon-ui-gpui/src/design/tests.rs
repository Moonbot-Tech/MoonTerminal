//! Regression coverage for exact batched text measurement and for the brand assets.

use super::{
    FontId, FontWeight, MonoGlyphWidthCache, invert_font_scale, unbreakable_units, wrap_text,
};
use std::collections::HashMap;

/// Removing the glyph cache in `design::MonoGlyphWidthCache::text_width` must fail the lookup
/// count: a wide Report would otherwise repeat one text-system call per cell character.
#[test]
fn batched_glyph_cache_matches_uncached_width_with_one_lookup_per_tuple() {
    let normal = (FontId(11), FontWeight::NORMAL);
    let semibold = (FontId(29), FontWeight::SEMIBOLD);
    let samples = [
        (normal, "BTCBTC"),
        (normal, "BTC\u{0416}"),
        (semibold, "BTC"),
        (semibold, "\u{0416}BTC"),
    ];
    let width_of = |font_id: FontId, weight: FontWeight, character: char| {
        font_id.0 as f32 * 0.125 + weight.0 * 0.01 + character as u32 as f32 * 0.0001
    };
    let expected: Vec<f32> = samples
        .iter()
        .map(|((font_id, weight), text)| {
            text.chars()
                .map(|character| width_of(*font_id, *weight, character))
                .sum()
        })
        .collect();

    let mut cache = MonoGlyphWidthCache::default();
    let mut lookups = HashMap::new();
    let actual: Vec<f32> = samples
        .iter()
        .map(|((font_id, weight), text)| {
            cache.text_width(*font_id, *weight, text, |font_id, weight, character| {
                *lookups
                    .entry((font_id, weight.0.to_bits(), character))
                    .or_insert(0usize) += 1;
                width_of(font_id, weight, character)
            })
        })
        .collect();

    assert_eq!(
        actual, expected,
        "cached sums preserve exact uncached widths"
    );
    assert_eq!(
        lookups.len(),
        8,
        "the two weights retain separate Latin and Unicode glyph identities"
    );
    assert!(
        lookups.values().all(|count| *count == 1),
        "each distinct font, weight, and character tuple is looked up once"
    );
}

/// A detect line is prose: it wraps onto the next line instead of losing everything after the cut.
#[test]
fn wrapping_keeps_what_a_cut_would_have_thrown_away() {
    // One unit per character, so a budget IS a character count.
    let measure = |s: &str| s.chars().count() as f32;
    let text = "SpreadDetection: Spread: TD: 40% TD2: 4% dP: 2.3% Vol: 2.3 k Trades: 1";

    let lines = wrap_text(text, 30.0, 3, measure);
    assert!(lines.len() > 1, "{lines:?}");
    for (line, w) in &lines {
        assert!(*w <= 30.0, "line over budget: {line:?} {w}");
        assert!(!line.starts_with(' '), "{line:?}");
    }
    // Every word survives somewhere, in order — that is what wrapping buys over cutting.
    let joined = lines
        .iter()
        .map(|(l, _)| l.trim_end_matches('…'))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(joined.starts_with("SpreadDetection:"), "{joined:?}");
    assert!(joined.contains("dP: 2.3%"), "{joined:?}");

    // What still does not fit is cut into the LAST line, with the ellipsis at the end of the block.
    let short = wrap_text(text, 20.0, 2, measure);
    assert_eq!(short.len(), 2, "{short:?}");
    assert!(short[1].0.ends_with('…'), "{short:?}");

    // Text that fits is one line and is not touched.
    let whole = wrap_text("short", 30.0, 3, measure);
    assert_eq!(whole.len(), 1);
    assert_eq!(whole[0].0, "short");
}

/// A single word longer than the line has nowhere to break: it is cut, and the block ends there.
#[test]
fn an_unbreakable_word_is_cut_rather_than_looped() {
    let measure = |s: &str| s.chars().count() as f32;
    let lines = wrap_text("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 10.0, 3, measure);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].0.ends_with('…'));

    // A line too narrow even for the FIRST word behaves the same way: one cut line, and the block
    // ends there rather than splitting a word — or a figure — down the middle.
    let narrow = wrap_text("SpreadDetection: TD: 40%", 12.0, 3, measure);
    assert_eq!(narrow.len(), 1, "{narrow:?}");

    // And zero lines is a legitimate ask: it prints nothing rather than looping.
    assert!(wrap_text("anything", 10.0, 0, measure).is_empty());
}

/// A Chinese caption has no spaces. Breaking only at spaces cut it to one line with an ellipsis
/// and threw the other lines of the budget away.
#[test]
fn wrap_text_breaks_beside_cjk_characters() {
    let measure = |s: &str| s.chars().count() as f32;
    let lines = wrap_text("成交量加权平均价格偏离", 4.0, 3, measure);
    let texts: Vec<&str> = lines.iter().map(|(line, _)| line.as_str()).collect();
    assert_eq!(texts, ["成交量加", "权平均价", "格偏离"]);
}

/// A comma must not open a line: the break moves one character back instead.
#[test]
fn wrap_text_keeps_closing_punctuation_off_the_line_start() {
    let measure = |s: &str| s.chars().count() as f32;
    let lines = wrap_text("盈利，亏损", 2.0, 3, measure);
    let texts: Vec<&str> = lines.iter().map(|(line, _)| line.as_str()).collect();
    assert_eq!(texts, ["盈", "利，", "亏损"]);
}

/// The width floor of a label is its widest unbreakable piece. A Chinese sentence taken as one
/// word would pin the label to the sentence's full width and stop it wrapping.
#[test]
fn unbreakable_units_end_before_every_cjk_character() {
    let units: Vec<&str> = unbreakable_units("Moonbot 核心 3个 ok").collect();
    assert_eq!(units, ["Moonbot", "核", "心", "3", "个", "ok"]);
    // Latin after a CJK character stays attached: the wrapper breaks before the character only.
    let mixed: Vec<&str> = unbreakable_units("好world").collect();
    assert_eq!(mixed, ["好world"]);
    // Text without CJK keeps the plain whitespace split.
    let latin: Vec<&str> = unbreakable_units("Stop  loss, %").collect();
    assert_eq!(latin, ["Stop", "loss,", "%"]);
}

/// The brand cuts: scheme name, asset source, and the wordmark colour that cut must carry.
const BRAND_CUTS: [(&str, &str, &str); 2] = [
    ("dark", super::LOGO_SVG_DARK, "#E7E7E7"),
    ("light", super::LOGO_SVG_LIGHT, "#17202A"),
];

/// Both cuts must survive [`super::logo_paths`], which splices them into the glow document.
///
/// The extraction is string surgery on an asset nobody rebuilds when they re-export it, and its
/// failure is SILENT at runtime: an empty result draws an aura with no mark, indistinguishable
/// from a decode failure. So the check belongs here rather than in a bug report.
#[test]
fn brand_cuts_survive_the_glow_extraction() {
    for (name, svg, _) in BRAND_CUTS {
        let inner = super::logo_paths(svg);
        assert!(inner.contains("<path"), "{name} cut lost its paths");
        assert!(
            !inner.contains("<svg"),
            "{name} cut kept its root tag, which cannot nest in the glow document"
        );
    }
}

/// Each cut must match the geometry constants that place it and carry its own scheme's wordmark.
///
/// `LOGO_SRC_W`/`LOGO_SRC_H` centre the mark in the glow frame and scale every lockup width, so a
/// re-export at another viewBox leaves them describing the previous drawing — which no compiler
/// and no eye catches until the mark sits off-centre. The colours are the other half of the same
/// contract: picking a FILE per scheme is what keeps a custom palette from repainting the brand,
/// and swapping the two files is invisible until someone looks at the header in one theme.
#[test]
fn brand_cuts_match_their_geometry_and_scheme() {
    for (name, svg, wordmark) in BRAND_CUTS {
        let view_box = svg
            .split_once("viewBox=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(value, _)| value)
            .unwrap_or_else(|| panic!("{name} cut has no viewBox"));
        assert_eq!(
            view_box,
            format!("0 0 {} {}", super::LOGO_SRC_W, super::LOGO_SRC_H),
            "{name} cut was re-exported at a different size than design.rs assumes"
        );
        assert!(
            svg.contains(wordmark),
            "{name} cut lost the wordmark colour its scheme is picked for"
        );
    }
}

/// Rasterize an SVG document at `scale` pixels per source unit.
fn rasterize(svg: &str, scale: f32) -> resvg::tiny_skia::Pixmap {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default())
        .expect("brand document must parse");
    let size = tree.size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    )
    .expect("non-empty brand document");
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
}

/// Count the fully opaque pixels of exactly `rgb`: a fill's interior, without anti-aliased edges.
fn opaque_pixels_of(pixmap: &resvg::tiny_skia::Pixmap, rgb: u32) -> usize {
    let [_, r, g, b] = rgb.to_be_bytes();
    pixmap
        .pixels()
        .iter()
        .filter(|px| px.is_opaque() && (px.red(), px.green(), px.blue()) == (r, g, b))
        .count()
}

/// The narrow header's plane icon (#1082) must hold the WHOLE plane and NONE of the wordmark.
///
/// The cut is a hand-picked viewBox window over the lockup, so a re-export that shifts the drawing
/// would silently slice the plane or let the first letter in. The oracle is the lockup itself,
/// rendered at the same scale: every icon fill keeps its pixel count, and no wordmark fill appears.
/// The scale keeps the cut's left edge on a whole pixel, so the two rasters share one grid.
#[test]
fn header_mark_keeps_the_whole_plane_and_none_of_the_wordmark() {
    const ICON_FILLS: [u32; 3] = [0x46C722, 0xFE0032, 0xBECCCF];
    const TERMINAL_FILL: u32 = 0x009DFF;
    const SCALE: f32 = 4.0;
    for (name, svg, wordmark) in BRAND_CUTS {
        let lockup = rasterize(svg, SCALE);
        let mark = rasterize(&super::mark_svg(name == "light"), SCALE);
        for fill in ICON_FILLS {
            let whole = opaque_pixels_of(&lockup, fill);
            assert!(
                whole > 0,
                "{name} lockup no longer draws icon fill #{fill:06X}"
            );
            assert_eq!(
                opaque_pixels_of(&mark, fill),
                whole,
                "{name} mark cut slices icon fill #{fill:06X}"
            );
        }
        let wordmark = u32::from_str_radix(&wordmark[1..], 16).unwrap();
        for fill in [wordmark, TERMINAL_FILL] {
            assert!(
                opaque_pixels_of(&lockup, fill) > 0,
                "{name} lockup no longer draws wordmark fill #{fill:06X}"
            );
            assert_eq!(
                opaque_pixels_of(&mark, fill),
                0,
                "{name} mark cut lets wordmark fill #{fill:06X} in"
            );
        }
    }
}

// --- Goal A: header/toolbar chrome polish -----------------------------------------------------
//
// AUTHOR MODE: the four names below (`CHROME_RULE_H`, `readout_color`, `chrome_toggle_tone`,
// `chrome_toggle_label_color`) do not exist in `design.rs` yet — the implementation is being
// typed in a different worktree while this file is authored. The three tests below use the first
// three of those names and are therefore EXPECTED NOT TO COMPILE against today's tree; that is
// the documented AUTHOR-mode state, not a defect in the test. `chrome_toggle_label_color` has no
// test of its own here because it is not one of the five named contract-level breakages in this
// packet (it is a supporting symbol `chrome/quiet.rs` calls, covered indirectly by the
// `theme_contract` toggle-tone check instead).

use super::{CHROME_RULE_H, HEADER_TOP_H, TOOLBAR_H, chrome_toggle_tone, readout_color};
use moon_core::config::UiThemeMode;
use moon_ui::MoonPalette;

/// `design::readout_color` is the ONE place a toolbar readout decides muted-vs-present.
///
/// Breakage this pins: `readout_color`'s two arms swapped, or a call site reverting to a bare
/// `p.text` regardless of presence — the whole of acceptance item A2. Either turns the bare `–`
/// shown for an unreported leverage, an unknown exchange max order or an unknown manual stop into
/// a colour indistinguishable from a live figure, so a trader reads "no value" as a real one.
#[test]
fn readout_color_is_muted_when_absent_and_full_strength_when_present() {
    let p = MoonPalette::LIGHT;
    assert_eq!(
        readout_color(p, false),
        p.text_muted,
        "an absent readout must render text_muted"
    );
    assert_eq!(
        readout_color(p, true),
        p.text,
        "a present readout must render full text"
    );
    assert_ne!(
        readout_color(p, false),
        readout_color(p, true),
        "the two arms must not collapse onto the same colour"
    );
}

/// `CHROME_RULE_H` must stay strictly under the shorter of the header and toolbar bands, or the
/// seam `design::chrome_divider` draws paints outside the chrome strip and over the dock border
/// below it — and since `chrome_divider` has ~11 consumers app-wide, that lands in every one of
/// them at once.
///
/// Breakage this pins: raising `CHROME_RULE_H` to make the seam more visible without checking the
/// bands (the token is 20; both bands are 35 at the design's font delta).
///
/// Computed directly against `MoonThemeTokens::fit_band` rather than through
/// `design::header_height`/`design::toolbar_height`, because those two need a live `App` this
/// unit test does not have. That is the exact pure token call both adapters delegate to.
#[test]
fn chrome_rule_h_stays_under_both_chrome_bands() {
    let tokens = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0).dark;
    let header = tokens.fit_band(HEADER_TOP_H, 14.0);
    let toolbar = tokens.fit_band(TOOLBAR_H, 13.0);
    assert!(
        CHROME_RULE_H < header.min(toolbar),
        "CHROME_RULE_H {CHROME_RULE_H} must stay under header {header} and toolbar {toolbar}"
    );
}

/// Catches moving the design's fixed size system — `design::CONTROL_TIER`,
/// `design::DESIGN_FONT_DELTA` or the band bases — which would move every table row and both
/// chrome bands away from the reviewed Standard design.
#[test]
fn design_band_tokens_render_the_reviewed_standard_values() {
    let tokens = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0).dark;
    assert_eq!(
        (
            tokens.table_row_height(),
            tokens.table_header_height(),
            tokens.fit_band(HEADER_TOP_H, 14.0),
            tokens.fit_band(TOOLBAR_H, 13.0),
        ),
        (28.0, 29.0, 35.0, 35.0)
    );
}

/// `design::chrome_toggle_tone` is the one truth table every chrome toggle (Sleep, own-trade, SL)
/// must share, so "amber" keeps meaning "this one is a caution state" everywhere it appears — the
/// whole of acceptance item A3.
///
/// Breakage this pins: a fourth chrome toggle hand-passing `.tone(MoonTone::Warning)`, or one of
/// the three existing ones dropping the call and naming a tone itself.
#[test]
fn chrome_toggle_tone_is_warning_only_when_on_and_caution() {
    use moon_ui::MoonTone;

    for roles in [false, true] {
        assert_eq!(
            chrome_toggle_tone(true, true, roles),
            Some(MoonTone::Warning)
        );
    }
}

/// Under colour roles a non-caution chrome toggle must pin NO tone, because MoonUI gives a hover
/// fill to the toggle's own `bg_brand_solid` and none to an explicit tone — pinning `Info` is what
/// left the terminal's toggles unresponsive to the pointer while the gallery's answered it.
///
/// A legacy palette keeps `Info`: its default fill is the theme accent, so dropping the tone there
/// would repaint the toggle amber rather than win it a hover it has no fill to step to.
///
/// Breakage this pins: "simplifying" the helper back to one tone for both theme families, either
/// way round.
#[test]
fn a_non_caution_chrome_toggle_takes_its_own_fill_only_under_colour_roles() {
    use moon_ui::MoonTone;

    for on in [false, true] {
        assert_eq!(chrome_toggle_tone(on, false, true), None);
        assert_eq!(chrome_toggle_tone(on, false, false), Some(MoonTone::Info));
    }
    // An awake sleep toggle is a caution toggle in its non-caution state, so it follows the same
    // rule as the other two rather than the `Warning` arm above.
    assert_eq!(chrome_toggle_tone(false, true, true), None);
    assert_eq!(chrome_toggle_tone(false, true, false), Some(MoonTone::Info));
}

/// A control placed in the room a chart caption reserved has to draw at the caption's OWN size, and
/// MoonUI takes a base value it scales itself. The inverse has to land back on the number asked
/// for, whatever the reader's font slider is set to.
#[test]
fn the_font_inverse_lands_on_the_size_it_was_asked_for() {
    // The forward rule, as the theme states it: `value * scale + delta`, floored at a pixel.
    let forward = |scale: f32, delta: f32, value: f32| (value * scale + delta).max(1.0);
    for (scale, delta) in [
        (1.0, 0.0),
        (1.0, 3.0),
        (1.25, -1.0),
        (0.75, 2.5),
        (2.0, 6.0),
    ] {
        for target in [6.0_f32, 11.0, 14.5, 40.0] {
            let base = invert_font_scale(
                forward(scale, delta, super::PROBE_LOW),
                forward(scale, delta, super::PROBE_HIGH),
                target,
            );
            let rendered = forward(scale, delta, base);
            // A size the theme cannot reach — one below what a single base pixel already renders as
            // — comes out at that floor rather than wrong: the base never goes under a pixel.
            let floor = forward(scale, delta, 1.0);
            let wanted = target.max(floor);
            assert!(
                (rendered - wanted).abs() < 0.01,
                "scale {scale} delta {delta}: asked for {target}, got {rendered}"
            );
        }
    }
}

/// A theme that scales every size to one number cannot be inverted; the target is the honest answer.
#[test]
fn a_degenerate_scale_answers_the_target_itself() {
    assert_eq!(invert_font_scale(12.0, 12.0, 14.0), 14.0);
}

// --- Dense strips vs ordinary rows -------------------------------------------------------------

/// `design::micro_control_h_value` is PINNED to `MoonSize::Xs` while `design::action_control_h_value`
/// reads [`super::CONTROL_TIER`] — the whole point of splitting a dense strip's height from an
/// ordinary control row's.
///
/// Breakage this pins: swapping the two helpers' bodies, or moving `CONTROL_TIER` off `Sm`. That
/// inversion — dense strips as tall as ordinary rows — is the single most damaging way this split
/// can be silently undone, and nothing else in either repo catches it.
#[gpui::test]
fn micro_control_h_value_stays_below_the_control_row(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let (micro, action) = cx.update(|cx| {
        (
            super::micro_control_h_value(cx),
            super::action_control_h_value(cx),
        )
    });
    assert_eq!(
        micro, 20.0,
        "micro_control_h_value must stay pinned to MoonSize::Xs, got {micro}"
    );
    assert_eq!(
        action, 24.0,
        "action_control_h_value must read CONTROL_TIER (Sm), got {action}"
    );
}

// --- One size system ---------------------------------------------------------------------------

use super::{body_font_base, font_w, line_px, t_body, t_body_lg, t_caption, t_title, ui_px};
use gpui::px;

/// `design/scale.rs:t_body` and its siblings must render what MoonUI's font channel rendered for the
/// reviewed design: the text sizes the rest of the interface was measured against.
///
/// Breakage: changing `BODY_TEXT`, `DESIGN_FONT_DELTA` or the caption/body/title steps shifts
/// roughly 400 text call sites away from the design.
#[gpui::test]
fn body_text_matches_the_legacy_font_channel_at_the_design(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let (body, caption, body_lg, title, line, legacy) = cx.update(|cx| {
        let tokens = moon_ui::MoonTheme::active_tokens(cx);
        (
            t_body(cx),
            t_caption(cx),
            t_body_lg(cx),
            t_title(cx),
            line_px(cx, 14.0),
            (
                px(tokens.font(11.0)),
                px(tokens.font(9.0)),
                px(tokens.font(12.0)),
                px(tokens.font(14.0)),
                px(tokens.line_height(14.0)),
            ),
        )
    });
    assert_eq!((body, caption, body_lg, title, line), legacy);
}

/// `design/scale.rs:BODY_TEXT` is the control tier's own font, and the `t_*` helpers and `font_w` derive
/// from it, so text sits on the same size system as the controls beside it.
///
/// Breakage: pinning a `t_*` helper to a literal, or leaving `font_w` on another width scale,
/// makes text disagree with the controls it sits beside.
#[gpui::test]
fn t_body_is_the_control_tiers_font(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let (body, caption, title, width, expected) = cx.update(|cx| {
        (
            t_body(cx),
            t_caption(cx),
            t_title(cx),
            font_w(cx, 11.0),
            (ui_px(cx, 14.0), ui_px(cx, 12.0), ui_px(cx, 17.0)),
        )
    });
    assert_eq!(body, expected.0, "body");
    assert_eq!(caption, expected.1, "caption");
    assert_eq!(title, expected.2, "title");
    assert_eq!(width, f32::from(body), "body width");
}

/// `design/scale.rs:body_font_base` must invert MoonUI's font channel.
///
/// Breakage: clamping MoonUI's font transform or dropping the helper's UI-value wrapping puts
/// table cells and header pills off the body size without changing their call sites.
#[gpui::test]
fn body_font_base_round_trips_through_the_font_channel(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let (rendered, body) = cx.update(|cx| {
        (
            moon_ui::MoonTheme::active_tokens(cx).font(body_font_base(cx, 0.0)),
            f32::from(t_body(cx)),
        )
    });
    assert!((rendered - body).abs() < 0.01, "{rendered} != {body}");
}

/// A headless host drawing a caption text line beside a grid cell with the dense input and one
/// with the ordinary small input, so their laid-out heights can be read back.
struct InputProbe {
    dense: Option<gpui::Entity<moon_ui::MoonInputState>>,
    small: Option<gpui::Entity<moon_ui::MoonInputState>>,
}

impl gpui::Render for InputProbe {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{AppContext, InteractiveElement, ParentElement, Styled, div, px};
        let mut state = |slot: &mut Option<gpui::Entity<moon_ui::MoonInputState>>| {
            slot.get_or_insert_with(|| {
                cx.new(|cx| moon_ui::MoonInputState::new(window, cx).default_value("0.1"))
            })
            .clone()
        };
        let dense = state(&mut self.dense);
        let small = state(&mut self.small);
        let cell = |id: &'static str, input: moon_ui::MoonInput| {
            div()
                .debug_selector(move || id.into())
                .w(px(60.0))
                .flex_none()
                .child(input)
        };
        moon_ui::h_flex()
            .items_center()
            .child(
                div()
                    .debug_selector(|| "caption".into())
                    .flex_none()
                    .text_size(super::t_caption(cx))
                    .child("SellShotDelay"),
            )
            .child(cell(
                "dense",
                moon_ui::MoonInput::new("dense")
                    .state(&dense)
                    .size(super::dense_input_size(cx)),
            ))
            .child(cell(
                "small",
                moon_ui::MoonInput::new("small")
                    .state(&small)
                    .size(super::INPUT_SIZE),
            ))
    }
}

/// `design::dense_input_size` must lay out as tall as a caption text line: the tuner's
/// Entry/Exit grid puts it in rows beside text-only rows. `MoonInputSize::Custom`'s `height`
/// reaches only the size the input computes its box from — its own `h` goes to the multi-line
/// height — so `height: 0` drew a 3 px strip (2026-09-24) while every unit read of the code said
/// 19 px.
#[gpui::test]
fn the_dense_input_stands_as_tall_as_a_caption_line(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let window = cx.add_window(|_, _| InputProbe {
        dense: None,
        small: None,
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let mut height = |id| f32::from(visual.debug_bounds(id).expect("laid out").size.height);
    let (caption, dense, small) = (height("caption"), height("dense"), height("small"));
    assert!(
        (dense - caption).abs() <= 1.0,
        "dense input {dense}px against a caption line of {caption}px"
    );
    assert!(
        dense < small,
        "dense {dense}px is no denser than small {small}px"
    );
}

// --- Facet skin --------------------------------------------------------------------------------

use super::{facet_lit, is_facet};

/// `design/skin.rs:is_facet` must answer `true` for Obsidian and `false` for every theme that
/// existed before skins did.
///
/// Every surface the terminal paints by hand forks on this one answer. Breakage: a second theme
/// file naming the Facet skin, or `startup::moon_theme_config_for_mode` routing an older mode to
/// the Obsidian config, would hand that theme gradient chrome, unfilled panel bodies and fading
/// rules it was never designed with; Obsidian losing its skin would leave it flat.
#[gpui::test]
fn only_obsidian_paints_the_terminal_surfaces_faceted(cx: &mut gpui::TestAppContext) {
    for (mode, faceted) in [
        (UiThemeMode::Dark, false),
        (UiThemeMode::Graphite, false),
        (UiThemeMode::Light, false),
        (UiThemeMode::DarkExperimental, false),
        (UiThemeMode::LightExperimental, false),
        (UiThemeMode::Obsidian, true),
    ] {
        cx.update(|cx| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                cx,
            );
        });
        assert_eq!(
            cx.update(|cx| is_facet(cx)),
            faceted,
            "{mode:?} must {} the Facet skin",
            if faceted { "draw with" } else { "stay off" }
        );
    }
}

/// `design/skin.rs:facet_lit` must layer the highlight ink OVER the base and come back opaque.
///
/// Breakage: blending the other way round returns the base untouched, because an opaque colour
/// laid over anything hides it — the two chrome rows would then lose their top light and render
/// as one flat band of `shell`. The expected value is the plain mix of black and Obsidian's white
/// `overlay` at the ink's alpha, worked out here rather than read back from the helper.
#[test]
fn facet_lit_layers_the_ink_over_an_opaque_base() {
    let p = MoonPalette::OBSIDIAN;
    assert_eq!(p.overlay, 0xFFFFFF, "the oracle below assumes a white ink");
    let lit = gpui::Rgba::from(facet_lit(p, 0x000000, 0.5));
    // `rgba_from` stores the alpha in eight bits, so one half arrives as 128/255.
    let expected = 128.0 / 255.0;
    for (name, channel) in [("red", lit.r), ("green", lit.g), ("blue", lit.b)] {
        assert!(
            (channel - expected).abs() < 0.01,
            "{name} is {channel}, expected black lit half way to white ({expected})"
        );
    }
    assert_eq!(
        lit.a, 1.0,
        "a lit colour fills a row over a no-fill window root"
    );
}

/// Returning the opening ground on Facet exit leaves an Obsidian-started window on its old colour.
/// Flat-only transitions follow the palette too, since the chart gutters show the clear colour.
#[test]
fn facet_ground_follows_every_palette_change() {
    let (opened, obsidian) = (0xF4F4F4, MoonPalette::OBSIDIAN.shell);
    let mut ground = super::FacetGround::new(opened);
    assert_eq!(ground.update(0x202020), Some(0x202020));
    assert_eq!(ground.update(obsidian), Some(obsidian));
    assert_eq!(ground.update(obsidian), None);
    assert_eq!(ground.update(opened), Some(opened));
    assert_eq!(ground.update(0x202020), Some(0x202020));
    let mut ground = super::FacetGround::new(obsidian);
    assert_eq!(ground.update(opened), Some(opened));
    assert_eq!(ground.update(opened), None);
}

/// A Flat-to-Flat switch on an open window leaves the price and time gutters, which only the
/// clear colour paints, on the previous theme's ground (#1491).
#[test]
fn facet_ground_follows_a_flat_to_flat_theme_switch() {
    // The Dark theme's shell, the band the report's frame showed.
    let (dark, light) = (0x131416, MoonPalette::LIGHT.shell);
    assert_ne!(dark, light, "the oracle assumes two grounds");
    let mut ground = super::FacetGround::new(dark);
    assert_eq!(ground.update(light), Some(light));
}

use super::{hsla_to_rgb8, rgb_bytes_to_hsla};
use gpui::Hsla;

/// `design::hsla_to_rgb8` is the one picker-to-bytes conversion the Settings colour rows and the
/// colour controls store: a byte triple must survive the picker round trip unchanged, alpha must
/// not leak into the bytes, and a channel sitting on a half step must round up — otherwise a saved
/// colour drifts by one step every time the user reopens its picker.
#[test]
fn hsla_to_rgb8_round_trips_bytes_drops_alpha_and_rounds_half_up() {
    let edges = [0u8, 1, 127, 128, 254, 255];
    for r in edges {
        for g in edges {
            for b in edges {
                assert_eq!(hsla_to_rgb8(rgb_bytes_to_hsla([r, g, b])), [r, g, b]);
            }
        }
    }
    for c in [[0xF4, 0x7B, 0x7B], [0xA0, 0x0D, 0x0D], [0x13, 0x14, 0x16]] {
        let opaque = rgb_bytes_to_hsla(c);
        let faded = Hsla { a: 0.25, ..opaque };
        assert_eq!(hsla_to_rgb8(faded), c, "alpha changed the bytes of {c:?}");
    }
    let mid_grey = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.5,
        a: 1.0,
    };
    assert_eq!(hsla_to_rgb8(mid_grey), [128, 128, 128]);
    let black = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0,
        a: 1.0,
    };
    let white = Hsla {
        h: 0.0,
        s: 0.0,
        l: 1.0,
        a: 1.0,
    };
    assert_eq!(hsla_to_rgb8(black), [0, 0, 0]);
    assert_eq!(hsla_to_rgb8(white), [255, 255, 255]);
}

/// An explicit width is laid out on the nearest device pixel, so the helper's answer must already
/// be a whole one and never less than the text it was measured from.
#[test]
fn whole_device_px_never_rounds_below_the_measured_width() {
    for scale in crate::test_scale::DISPLAY_SCALES {
        for step in 0..400 {
            let width = 30.0 + step as f32 * 0.13;
            let device = f32::from(super::whole_device_px(width, scale)) * scale;
            assert!((device - device.round()).abs() < 0.01, "{width} x{scale}");
            assert!(device.round() + 0.01 >= width * scale, "{width} x{scale}");
            assert!(device < width * scale + 1.01, "{width} x{scale}");
        }
    }
}
