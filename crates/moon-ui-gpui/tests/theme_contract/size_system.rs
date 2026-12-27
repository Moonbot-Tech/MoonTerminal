//! Static contracts for the terminal's one size system.
//!
//! The terminal renders one design: ordinary controls on `design::CONTROL_TIER`, text on
//! `design::BODY_TEXT` plus a local step, scaled as a whole by the window content zoom. These
//! contracts keep a surface from forking that system back into a second one.

use super::support::{
    Path, braced_body, code_only, read_module_tree, read_src, read_unsplit, rust_sources,
};

/// Removing the minutes suffix must fail even when the compact wrapper keeps its old width.
/// This binary-only contract supplements the rendered tape-page geometry regression.
#[test]
fn station_tape_compact_number_keeps_its_localized_minutes_suffix() {
    let block = read_src("settings/telegram/server_tape/block.rs");
    let control = braced_body(&block, "pub(super) fn long_control(");
    assert!(control.contains("t!(\"storage.unit_min\")"));
    assert!(
        control.contains("Some(unit)"),
        "the actual number field must receive its suffix"
    );
    let page = read_src("settings/telegram/server_tape.rs");
    assert!(page.contains("block::long_control(input, !locked, cx)"));
}

/// Reversing slider bound setters crashes Settings when a range starts above MoonUI's default 100.
///
/// MoonUI clamps the thumb after each setter, so all constructor chains must install the maximum
/// before the minimum. Scan every source, including fixtures, to keep one initialization rule.
#[test]
fn slider_constructors_set_max_before_min() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    for path in sources {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let code: String = code_only(&source)
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        for after in code.split("MoonSliderState::new()").skip(1) {
            let chain = after.split([';', '}']).next().expect("constructor suffix");
            if let Some(min) = chain.find(".min(") {
                assert!(
                    chain.find(".max(").is_some_and(|max| max < min),
                    "{}: slider constructor must set max before min to avoid a thumb-clamp panic",
                    path.display()
                );
            }
        }
    }
}

/// Terminal production code must not return to MoonUI's legacy font channel outside its one mirror.
///
/// Breakage: adding `tokens.font(` or `design::font_value(` to a terminal surface sizes that text
/// on `font_delta` instead of the body size, so it stops agreeing with the controls beside it.
#[test]
fn terminal_text_uses_no_legacy_font_channel_outside_documented_mirrors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    let violations: Vec<String> = sources
        .iter()
        .filter(|path| path.file_name().is_some_and(|name| name != "tests.rs"))
        .filter_map(|path| {
            let rel = path
                .strip_prefix(&root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            let code = code_only(&std::fs::read_to_string(path).ok()?);
            (!(rel == "design.rs" || rel.starts_with("design/"))
                && (code.contains("tokens.font(") || code.contains("design::font_value(")))
            .then_some(rel)
        })
        .collect();
    assert!(
        violations.is_empty(),
        "legacy font-channel calls outside documented mirrors: {violations:?}"
    );
}

/// Settings and Analytics tabs must use the control tier instead of custom pixel metrics.
///
/// Breakage: restoring `MoonButtonSize::Custom` pins a tab's text and height while its neighbours
/// follow the tier, so the rows stop aligning.
#[test]
fn settings_and_analytics_tabs_do_not_pin_custom_button_metrics() {
    // The Settings buttons live in the page header, the save bar and the sidebar, not in render.rs.
    for path in [
        "settings/render.rs",
        "settings/frame.rs",
        "settings/nav.rs",
        "analytics/toolbar.rs",
    ] {
        assert!(
            !code_only(&read_src(path)).contains("MoonButtonSize::Custom {"),
            "{path} must use the control tier instead of a custom button size"
        );
    }
}

/// Ordinary controls must read the tier through `design::CONTROL_TIER`, never as a literal.
///
/// Breakage: a literal `MoonSize::Sm` in a chrome or toolbar control is a second spelling of the
/// one size system; the day the constant moves, that control stays behind.
#[test]
fn ordinary_controls_do_not_spell_the_control_tier_as_a_literal() {
    for path in [
        "controls/metric.rs",
        "controls/toolbar.rs",
        "chrome/terminal_chrome.rs",
    ] {
        assert!(
            !code_only(&read_module_tree(path)).contains("MoonSize::Sm"),
            "{path} must read design::CONTROL_TIER instead of spelling MoonSize::Sm"
        );
    }
}

/// Toolbar strip text must carry the body text's rendered metrics rather than a font-channel label.
///
/// Breakage: removing `rendered_metrics(design::text_metrics(` makes the Size and Sell captions
/// use a legacy size, so their row no longer aligns with the preset controls.
#[test]
fn toolbar_strip_text_uses_rendered_text_metrics() {
    let toolbar = read_unsplit("controls/toolbar.rs");
    let strip_text = code_only(braced_body(&toolbar, "fn strip_text("));
    assert!(
        strip_text.contains(".rendered_metrics(design::text_metrics("),
        "controls/toolbar.rs:strip_text must use rendered text metrics"
    );
}

/// Settings sliders keep a bounded track so a wide window does not stretch them edge to edge.
///
/// Breakage: dropping `.max_w(` or `flex_1()` either fills the window again or refuses to shrink
/// on a narrow Settings pane; a bare `.width(px(N))` reintroduces the hard-coded pixel regression.
#[test]
fn settings_slider_field_caps_the_track_through_tier_adapters() {
    let common = read_src("settings/common.rs");
    let body = code_only(braced_body(&common, "pub(super) fn slider_field("));
    for needle in [
        ".flex_1()",
        ".min_w(px(scale_w))",
        ".max_w(px(track_max))",
        ".max_w_full()",
        "slider_track_max_w(",
        "design::ui_text_width_zoomed(",
        "design::ui_value(cx, 22.0)",
        "design::ui_value(cx, 10.0)",
        "design::font_w(cx, 76.0)",
        "design::fit_h_px(cx, 28.0, 14.0, 7.0)",
    ] {
        assert!(
            body.contains(needle),
            "slider_field must keep {needle:?} so the track stays tier-derived and shrinks"
        );
    }
    assert!(
        !body.contains(".width("),
        "slider_field must not pin a hard-coded .width("
    );
}
