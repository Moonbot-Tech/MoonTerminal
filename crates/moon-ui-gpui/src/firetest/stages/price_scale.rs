//! Stages `price_scale_50` … `price_scale_verify_auto`: a toolbar scale choice reaches the active
//! chart's state.
//!
//! The request is written the way the toolbar writes it, and the check reads the resulting chart
//! spec back — not the field that was just set. Two fixed steps plus `Auto` catch both a scale that
//! never arrives and one that arrives but cannot be cleared.

use gpui::Context;
use moon_core::config::ChartBucket;

use crate::Backend;

use crate::firetest::Runtime;
use crate::firetest::logging::firetest_info;
use crate::firetest::plan::StageStep;

/// Stage `price_scale_50`: send the first scale. Each later stage checks the previous request
/// landed before sending its own, so one stage's settling pause is the next one's evidence.
pub(in crate::firetest) fn request_50(
    runtime: &mut Runtime,
    backend: &mut Backend,
    cx: &mut Context<Backend>,
) -> StageStep {
    let Some(handle) = runtime
        .opened_group
        .as_ref()
        .and_then(|group| backend.group_windows.get(group))
        .copied()
    else {
        return StageStep::Fail("scale hotkey requires the normal group window".into());
    };
    // Start at Auto; the real Shell action must publish the 50% step to ChartTabs itself.
    runtime.request_price_scale(backend, None, cx);
    cx.defer(move |cx| {
        let _ = handle.update(cx, |root, window, cx| {
            if let Ok(shell) = root.view().clone().downcast::<crate::shell::Shell>() {
                shell.update(cx, |shell, cx| {
                    shell.dispatch_hotkey(
                        crate::hotkeys::HotkeyAction::ScaleMinus,
                        crate::hotkeys::HotkeyPress::POINTER,
                        window,
                        cx,
                    );
                });
            }
        });
    });
    StageStep::Next
}

/// Stage `price_scale_20`.
pub(in crate::firetest) fn verify_50_then_request_20(
    runtime: &mut Runtime,
    backend: &mut Backend,
    cx: &mut Context<Backend>,
) -> StageStep {
    match runtime.verify_price_scale(backend, Some(0.50)) {
        Ok(()) => {
            runtime.request_price_scale(backend, Some(0.20), cx);
            StageStep::Next
        }
        Err(error) => StageStep::Fail(error),
    }
}

/// Stage `price_scale_auto`.
pub(in crate::firetest) fn verify_20_then_request_auto(
    runtime: &mut Runtime,
    backend: &mut Backend,
    cx: &mut Context<Backend>,
) -> StageStep {
    match runtime.verify_price_scale(backend, Some(0.20)) {
        Ok(()) => {
            runtime.request_price_scale(backend, None, cx);
            StageStep::Next
        }
        Err(error) => StageStep::Fail(error),
    }
}

/// Stage `price_scale_verify_auto`: the fixed scale must also be clearable, not just settable.
pub(in crate::firetest) fn verify_auto(
    runtime: &mut Runtime,
    backend: &mut Backend,
    cx: &mut Context<Backend>,
) -> StageStep {
    match runtime.verify_price_scale(backend, None) {
        Ok(()) => {
            runtime.start_core_status_probe(backend, cx);
            runtime.application_probe = Some(crate::firetest::application::start(
                backend,
                runtime.opened_group.clone().unwrap_or_default(),
                cx,
            ));
            StageStep::Next
        }
        Err(error) => StageStep::Fail(error),
    }
}

impl Runtime {
    /// Write a scale request for the opened group, as the chart toolbar does.
    pub(in crate::firetest) fn request_price_scale(
        &self,
        backend: &mut Backend,
        scale: Option<f32>,
        cx: &mut Context<Backend>,
    ) {
        let tabs = self
            .opened_group
            .as_ref()
            .and_then(|group| backend.preset_charts.get(group))
            .and_then(|hosts| hosts.first_weak());
        cx.defer(move |cx| {
            if let Some(tabs) = tabs {
                let _ = tabs.update(cx, |tabs, cx| tabs.pick_active_scale(scale, cx));
            }
        });
        firetest_info(&format!(
            "[firetest] price_scale_request value={}",
            scale_label(scale)
        ));
    }

    /// Require that the main shared chart of the opened group now carries `expected`.
    pub(in crate::firetest) fn verify_price_scale(
        &self,
        backend: &Backend,
        expected: Option<f32>,
    ) -> Result<(), String> {
        let group = self
            .opened_group
            .as_ref()
            .ok_or_else(|| "price scale contract has no opened chart group".to_string())?;
        let actual = backend
            .chart_specs
            .iter()
            .find(|spec| {
                spec.matches(
                    group,
                    crate::persistence::chart_persist::FIRST_HOST,
                    0,
                    &ChartBucket::Shared,
                )
            })
            .and_then(|spec| spec.scale);
        if actual != expected {
            return Err(format!(
                "price scale did not reach active chart: expected {}, got {}",
                scale_label(expected),
                scale_label(actual)
            ));
        }
        firetest_info(&format!(
            "[firetest] price_scale_verify {} value={}",
            moon_core::feed::group_label(group),
            scale_label(actual)
        ));
        Ok(())
    }
}

/// The toolbar label for a scale value, used in the stage log lines.
fn scale_label(scale: Option<f32>) -> &'static str {
    if scale.is_none() {
        "Auto"
    } else if scale == Some(0.50) {
        "50%"
    } else if scale == Some(0.20) {
        "20%"
    } else if scale == Some(0.10) {
        "10%"
    } else if scale == Some(0.05) {
        "5%"
    } else if scale == Some(0.02) {
        "2%"
    } else {
        "custom"
    }
}
