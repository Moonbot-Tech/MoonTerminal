//! Layout proof for the optional Updates header at the panel's real 320 px minimum.

use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, WeakEntity, Window,
};
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::super::super::layout_fixture::{self, LOCALES};
use super::super::super::updates_list::VersionShare;
use super::super::super::{CoreStatusView, presentation};
use super::super::latest_facts::{LatestFacts, ReleaseLine, TestBuildLine, TestDisabled};
use super::super::{up_to_date, updates_flow};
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

/// Production Updates content around the optional header, without the backend-owned table state.
struct UpdatesFlowProbe {
    /// Header facts to paint.
    facts: LatestFacts,
    /// Version distribution retained by the production flow.
    shares: Vec<VersionShare>,
}

impl Render for UpdatesFlowProbe {
    /// Paint the same vertical flow as the Updates pane with real sibling components.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let install: InstallTest = Rc::new(|_, _, _| {});
        let p = MoonPalette::active(cx);
        updates_flow(
            &self.facts,
            install,
            &self.shares,
            0,
            0,
            true,
            true,
            false,
            "",
            up_to_date("7.74", p, cx).into_any_element(),
            WeakEntity::<CoreStatusView>::new_invalid(),
            p,
            cx,
        )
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

/// Every locale must keep labels and values inside their rows, the action clear of the value, and
/// the whole header inside a 320 px panel. Body-tier labels may wrap in their 64 px column, and rows
/// beyond the vertical cap remain scrollable content. Horizontal overflow, shrunken rows, clipped
/// values, or an action overlapping its value fail here.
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
            let row_within_header_width = f32::from(row.origin.x) + 0.5
                >= f32::from(header.origin.x)
                && f32::from(row.right()) <= f32::from(header.right()) + 0.5;
            assert!(
                row_within_header_width
                    && layout_fixture::inside(label, row)
                    && layout_fixture::inside(value, row)
                    && layout_fixture::inside(button, row)
                    && !layout_fixture::overlaps(label, value)
                    && !layout_fixture::overlaps(value, button),
                "{code}: test row {index} overflow or overlap: row {row:?}, label {label:?}, value {value:?}, button {button:?}"
            );
            assert!(layout_fixture::height_of(label) > 0.0);
            assert!(layout_fixture::height_of(value) > 0.0);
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

/// Restoring MoonUI's full-size scrollbar wrapper would push every Updates sibling to the bottom
/// and clip the caught-up state. The outer header must instead take only its content height, or the
/// existing cap when five offers overflow, with the real version bar one pane gap below it. A wheel
/// event over the capped header must bring its last install action inside the viewport.
#[gpui::test]
fn latest_header_keeps_updates_flow_in_every_locale(cx: &mut gpui::TestAppContext) {
    layout_fixture::install_light(cx);
    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        for row_count in [1, 5] {
            let facts = LatestFacts {
                release: None,
                tests: (0..row_count)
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
            let mut visual = layout_fixture::open(cx, 640.0, 900.0, move |_, _| UpdatesFlowProbe {
                facts,
                shares: vec![VersionShare {
                    parts: presentation::build_parts(Some(774), None),
                    cores: 1,
                    newest: true,
                }],
            });
            layout_fixture::draw(&mut visual);
            let pane = visual
                .debug_bounds("cs-updates-pane")
                .expect("Updates flow");
            let header = visual.debug_bounds("cs-latest").expect("header");
            let bar = visual
                .debug_bounds("cs-updates-version-bar")
                .expect("version bar");
            let empty = visual
                .debug_bounds("cs-updates-queue")
                .expect("caught-up empty state");
            let empty_title = visual
                .debug_bounds("cs-updates-empty-title")
                .expect("caught-up title");
            let header_height = layout_fixture::height_of(header);
            if row_count == 1 {
                assert!(
                    header_height < 104.0,
                    "{code}: one row consumed the cap instead of its content height: {header:?}"
                );
            } else {
                assert!(
                    (header_height - 104.0).abs() <= 0.5,
                    "{code}: five rows did not settle at the 104px cap: {header:?}"
                );
            }
            let gap = visual.update(|_, app| f32::from(design::ui_px(app, 10.0)));
            let bar_gap = f32::from(bar.origin.y) - f32::from(header.bottom());
            assert!(
                (bar_gap - gap).abs() <= 1.0,
                "{code}, {row_count} rows: version bar does not follow the outer header: header {header:?}, bar {bar:?}, gap {bar_gap}px"
            );
            assert!(
                layout_fixture::inside(header, pane)
                    && layout_fixture::inside(bar, pane)
                    && layout_fixture::inside(empty, pane)
                    && layout_fixture::inside(empty_title, empty)
                    && layout_fixture::height_of(empty) >= 40.0
                    && layout_fixture::height_of(empty_title) > 0.0,
                "{code}, {row_count} rows: empty state or its title is clipped: pane {pane:?}, empty {empty:?}, title {empty_title:?}"
            );
            if row_count == 5 {
                let last_button_before = visual
                    .debug_bounds("cs-latest-test-4-button")
                    .expect("last install button before scrolling");
                assert!(
                    f32::from(last_button_before.bottom()) > f32::from(header.bottom()),
                    "{code}: five-row fixture must overflow the header: header {header:?}, button {last_button_before:?}"
                );
                visual.simulate_event(gpui::ScrollWheelEvent {
                    position: header.center(),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(
                        gpui::px(0.0),
                        gpui::px(-10000.0),
                    )),
                    ..Default::default()
                });
                layout_fixture::draw(&mut visual);
                let last_button_after = visual
                    .debug_bounds("cs-latest-test-4-button")
                    .expect("last install button after scrolling");
                assert!(
                    layout_fixture::inside(last_button_after, header)
                        && last_button_after.origin.y < last_button_before.origin.y,
                    "{code}: last install action is not reachable by scrolling: header {header:?}, before {last_button_before:?}, after {last_button_after:?}"
                );
            }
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
