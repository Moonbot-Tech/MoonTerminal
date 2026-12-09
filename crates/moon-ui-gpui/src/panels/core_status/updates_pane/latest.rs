//! Native GPUI view for the optional release and test-build lines above Updates.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::latest_facts::{LatestFacts, ReleaseLine, TestBuildLine, TestDisabled};
use crate::design;
use crate::panels::core_status::presentation;

/// Callback that opens the existing named-update dialog for one test-build line.
pub(super) type InstallTest = Rc<dyn Fn(TestBuildLine, &mut Window, &mut App)>;

/// Maximum visible header height: a release plus three rows; longer offer lists scroll in place.
const LATEST_MAX_H: f32 = 104.0;

/// Draw the optional header, or nothing when neither source has a line to show.
///
/// Args:
///     facts: Release and test rows already resolved for the current selection.
///     install: Opens the existing named-update dialog with the line's name and exact scope.
///     p: Active Moon palette.
///     cx: Application context for density-scaled geometry and text.
///
/// Returns:
///     The separated header block, or `None` for the unchanged no-source Updates page.
pub(super) fn latest_header(
    facts: &LatestFacts,
    install: InstallTest,
    p: MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    if facts.release.is_none() && facts.tests.is_empty() {
        return None;
    }
    Some(
        v_flex()
            .id("core-status-latest")
            .debug_selector(|| "cs-latest".into())
            .w_full()
            .min_w_0()
            .flex_none()
            .max_h(design::ui_px(cx, LATEST_MAX_H))
            // MoonUI's scrollbar wrapper is full-height and leaves this cap and flex_none behind.
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 4.0))
            .pb(design::ui_px(cx, 10.0))
            .border_b_1()
            .border_color(rgb(p.border))
            .text_color(rgb(p.text_muted))
            .children(
                facts
                    .release
                    .as_ref()
                    .map(|release| release_row(release, p, cx).into_any_element()),
            )
            .children(facts.tests.iter().enumerate().map(|(index, line)| {
                test_row(index, line, index == 0, install.clone(), p, cx).into_any_element()
            }))
            .into_any_element(),
    )
}

/// Build one three-column row: muted 64 px label, wrapping value, optional right-aligned action.
/// Both text columns may wrap; the row grows around them instead of clipping a longer locale label.
///
/// Args:
///     selector: Debug selector used by the narrow-layout test.
///     label: Translated row label; only the first test row carries one.
///     value: Flexible value element, already styled.
///     action: Optional right-aligned install control.
///     cx: Application context for density-scaled geometry.
///
/// Returns:
///     One row whose value can grow vertically without covering the action.
fn latest_row(
    selector: String,
    label: Option<String>,
    value: AnyElement,
    action: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let label_selector = format!("{selector}-label");
    h_flex()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .flex_none()
        .min_h(design::ui_px(cx, 26.0))
        .items_start()
        .gap(design::ui_px(cx, 8.0))
        .child(
            div()
                .debug_selector(move || label_selector.clone())
                .w(design::ui_px(cx, 64.0))
                .flex_none()
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .child(label.unwrap_or_default()),
        )
        .child(value)
        .children(action)
        .into_any_element()
}

/// Build the release's mono version and amber downloaded-count note.
///
/// Args:
///     release: Highest own-newer prepared release and its core count.
///     p: Active Moon palette.
///     cx: Application context for text tiers and localization.
///
/// Returns:
///     The release row, with no install action of its own.
fn release_row(release: &ReleaseLine, p: MoonPalette, cx: &App) -> impl IntoElement {
    let value_selector = "cs-latest-release-value";
    let value = h_flex()
        .debug_selector(|| value_selector.into())
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap_x(design::ui_px(cx, 6.0))
        .child(
            div()
                .font_family(design::mono())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(moon_core::util::fmt::core_build(release.version)),
        )
        .child(
            div()
                .debug_selector(|| "cs-latest-release-note".into())
                .min_w_0()
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.amber))
                .child(
                    t!(
                        presentation::plural_key(
                            "core_status.updates.latest.downloaded",
                            release.downloaded as u64
                        ),
                        n = release.downloaded
                    )
                    .to_string(),
                ),
        )
        .text_color(rgb(p.text_muted))
        .into_any_element();
    latest_row(
        "cs-latest-release".to_string(),
        Some(t!("core_status.updates.latest.release").to_string()),
        value,
        None,
        cx,
    )
}

/// Build one test-build row and its Panel-variant install button.
///
/// Args:
///     index: Stable row index used in element and debug ids.
///     line: Build display, prefill name, exact install scope, and disabled reason.
///     first: Whether this is the first test row and carries the «Тестовая» label.
///     install: Existing named-update dialog opener.
///     p: Active Moon palette.
///     cx: Application context for text tiers and localization.
///
/// Returns:
///     The test-build row with an enabled or reason-tooltip disabled action.
fn test_row(
    index: usize,
    line: &TestBuildLine,
    first: bool,
    install: InstallTest,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let value_selector = format!("cs-latest-test-{index}-value");
    let value = div()
        .debug_selector(move || value_selector.clone())
        .flex_1()
        .min_w_0()
        .font_family(design::mono())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.text))
        .child(line.display.clone())
        .into_any_element();
    let line = line.clone();
    let count = line.cores.len();
    let disabled = line.disabled;
    let button_selector = format!("cs-latest-test-{index}-button");
    let button = MoonButton::new(SharedString::from(format!(
        "core-status-install-test-{index}"
    )))
    .label(t!("core_status.updates.latest.install", n = count).to_string())
    .variant(MoonButtonVariant::Panel)
    .disabled(disabled.is_some())
    .when_some(disabled, |button, reason| {
        button.tooltip(t!(disabled_key(reason)).to_string())
    })
    .on_click(move |_, window, app| install(line.clone(), window, app))
    .render();
    let action = div()
        .debug_selector(move || button_selector.clone())
        .flex_none()
        .child(button)
        .into_any_element();
    latest_row(
        format!("cs-latest-test-{index}"),
        first.then(|| t!("core_status.updates.latest.test").to_string()),
        value,
        Some(action),
        cx,
    )
}

/// Locale key explaining one zero-count install button.
///
/// Args:
///     reason: Why no suitable selected core is free to update.
///
/// Returns:
///     The localized tooltip's dictionary key.
fn disabled_key(reason: TestDisabled) -> &'static str {
    match reason {
        TestDisabled::Updating => "core_status.updates.latest.disabled.updating",
        TestDisabled::Offline => "core_status.updates.latest.disabled.offline",
        TestDisabled::NotSelected => "core_status.updates.latest.disabled.not_selected",
    }
}

#[cfg(test)]
mod tests;
