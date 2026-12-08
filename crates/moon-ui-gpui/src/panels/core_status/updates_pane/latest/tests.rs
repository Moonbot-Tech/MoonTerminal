//! Layout proof for the optional Updates header at the panel's real 320 px minimum.

use std::rc::Rc;

use gpui::{Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window};
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::super::super::layout_fixture::{self, LOCALES};
use super::super::super::presentation;
use super::super::latest_facts::{LatestFacts, ReleaseLine, TestBuildLine, TestDisabled};
use super::{InstallTest, latest_header};
use crate::design;

/// Production facts with a wrapping release note and two test-build rows.
struct LatestProbe {
    /// Header facts to paint.
    facts: LatestFacts,
}

impl Render for LatestProbe {
    /// Paint the production header with no-op install callbacks; the test reads only geometry.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let install: InstallTest = Rc::new(|_, _, _| {});
        v_flex()
            .debug_selector(|| "cs-latest-probe".into())
            .size_full()
            .p(design::ui_px(cx, 12.0))
            .children(latest_header(
                &self.facts,
                install,
                MoonPalette::active(cx),
                cx,
            ))
    }
}

/// Assert every word can fit the wrap column in its real font; a word wider than the column would
/// be clipped even when the wrapper's own bounds look valid.
fn assert_words_fit(
    visual: &mut gpui::VisualTestContext,
    text: &str,
    max_width: f32,
    font_size: f32,
    weight: f32,
    mono: bool,
    at: &str,
) {
    for word in text.split_whitespace() {
        let measured =
            visual.update(|_, app| design::ui_text_width(app, word, font_size, weight, mono));
        assert!(
            measured <= max_width + 0.5,
            "{at}: word {word:?} measures {measured}px, wider than its {max_width}px wrap column"
        );
    }
}

/// Every locale must keep the value inside its row, the action clear of the value, and the whole
/// header inside a 320 px panel. A fixed-height or non-wrapping value fails this test by clipping
/// the downloaded note or pushing the install button over it.
#[gpui::test]
fn latest_header_fits_320px_in_every_locale(cx: &mut gpui::TestAppContext) {
    layout_fixture::install_light(cx);
    let facts = LatestFacts {
        release: Some(ReleaseLine {
            version: 774,
            downloaded: 4,
        }),
        tests: vec![
            TestBuildLine {
                version: 774,
                suffix: "N8".to_string(),
                display: "7.74 N8".to_string(),
                install_name: "MoonBot-N8".to_string(),
                cores: Rc::from([1, 2, 3]),
                disabled: None,
            },
            TestBuildLine {
                version: 774,
                suffix: "N7".to_string(),
                display: "7.74 N7".to_string(),
                install_name: "MoonBot-N7".to_string(),
                cores: Rc::from([]),
                disabled: Some(TestDisabled::NotSelected),
            },
        ],
    };
    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        let mut visual = layout_fixture::open(cx, 320.0, 260.0, {
            let facts = facts.clone();
            move |_, _| LatestProbe { facts }
        });
        layout_fixture::draw(&mut visual);
        let probe = visual.debug_bounds("cs-latest-probe").expect("probe");
        let header = visual.debug_bounds("cs-latest").expect("header");
        assert!(
            layout_fixture::inside(header, probe),
            "{code}: header left the 320px probe: {header:?} / {probe:?}"
        );
        let release = visual
            .debug_bounds("cs-latest-release")
            .expect("release row");
        let release_value = visual
            .debug_bounds("cs-latest-release-value")
            .expect("release value");
        let release_label = visual
            .debug_bounds("cs-latest-release-label")
            .expect("release label");
        let release_note = visual
            .debug_bounds("cs-latest-release-note")
            .expect("release note");
        assert!(
            layout_fixture::inside(release, header)
                && layout_fixture::inside(release_label, release)
                && layout_fixture::inside(release_value, release)
                && layout_fixture::inside(release_note, release_value)
                && !layout_fixture::overlaps(release_label, release_value),
            "{code}: release text clipped or overlapping: row {release:?}, label {release_label:?}, value {release_value:?}, note {release_note:?}"
        );
        assert!(layout_fixture::height_of(release_label) > 0.0);
        assert!(layout_fixture::height_of(release_note) > 0.0);
        assert_words_fit(
            &mut visual,
            &t!("core_status.updates.latest.release"),
            64.0,
            10.0,
            400.0,
            false,
            code,
        );
        let note = t!(
            presentation::plural_key("core_status.updates.latest.downloaded", 4),
            n = 4
        );
        assert_words_fit(
            &mut visual,
            &note,
            layout_fixture::width_of(release_value),
            10.5,
            400.0,
            false,
            code,
        );
        for index in 0..2 {
            let row = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-latest-test-{index}"
                )))
                .expect("test row");
            let value = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-latest-test-{index}-value"
                )))
                .expect("test value");
            let label = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-latest-test-{index}-label"
                )))
                .expect("test label");
            let button = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-latest-test-{index}-button"
                )))
                .expect("test button");
            assert!(
                layout_fixture::inside(row, header)
                    && layout_fixture::inside(label, row)
                    && layout_fixture::inside(value, row)
                    && layout_fixture::inside(button, row)
                    && !layout_fixture::overlaps(label, value)
                    && !layout_fixture::overlaps(value, button),
                "{code}: test row {index} overflow or overlap: row {row:?}, label {label:?}, value {value:?}, button {button:?}"
            );
            assert!(layout_fixture::height_of(label) > 0.0);
            assert!(layout_fixture::height_of(value) > 0.0);
            if index == 0 {
                assert_words_fit(
                    &mut visual,
                    &t!("core_status.updates.latest.test"),
                    64.0,
                    10.0,
                    400.0,
                    false,
                    code,
                );
            }
            assert_words_fit(
                &mut visual,
                &facts.tests[index].display,
                layout_fixture::width_of(value),
                10.5,
                600.0,
                true,
                code,
            );
        }
    }
}

/// A long offer list must scroll within a bounded header instead of pushing the distribution and
/// fleet controls outside the panel. The cap is asserted in production pixels at zoom 1.
#[gpui::test]
fn latest_header_caps_tall_offer_lists(cx: &mut gpui::TestAppContext) {
    layout_fixture::install_light(cx);
    let facts = LatestFacts {
        release: None,
        tests: (0..12)
            .map(|index| TestBuildLine {
                version: 774,
                suffix: format!("N{index}"),
                display: format!("7.74 N{index}"),
                install_name: format!("MoonBot-N{index}"),
                cores: Rc::from([index as u64 + 1]),
                disabled: None,
            })
            .collect(),
    };
    let mut visual = layout_fixture::open(cx, 320.0, 260.0, move |_, _| LatestProbe { facts });
    layout_fixture::draw(&mut visual);
    let probe = visual.debug_bounds("cs-latest-probe").expect("probe");
    let header = visual.debug_bounds("cs-latest").expect("header");
    assert!(
        layout_fixture::height_of(header) <= 104.5,
        "header exceeded its scroll cap: {header:?}"
    );
    assert!(
        layout_fixture::inside(header, probe),
        "bounded header left its probe: {header:?} / {probe:?}"
    );
}
