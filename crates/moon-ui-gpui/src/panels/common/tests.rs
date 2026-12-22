//! Shared panel layout probes and regression coverage for repaint pacing.

use super::{GateStep, RenderGate};
use std::time::{Duration, Instant};

/// Lay out the default dock columns with a synthetic row at the requested width.
///
/// Use full-width element cells like the production Core and Coin cells. The content box
/// of a text cell would only measure its glyphs.
pub(in crate::panels) fn dock_table(
    columns: Vec<moon_ui::MoonDataTableColumn>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, px};
    let count = columns.len();
    gpui::div()
        .debug_selector(|| "dock-table".into())
        .w_full()
        .h(px(150.0))
        .child(
            moon_ui::MoonDataTable::new("dock-table-probe", 1, move |_, _, _| {
                moon_ui::MoonDataRow::new(
                    (0..count)
                        .map(|_| moon_ui::MoonDataCell::element(gpui::div().size_full()))
                        .collect::<Vec<_>>(),
                )
            })
            .columns(columns)
            .style(crate::design::table_style(moon_ui::MoonPalette::active(cx))),
        )
        .into_any_element()
}

/// Admit a subsequent sample without sleeping or weakening the production floor.
fn elapse_floor(gate: &mut RenderGate) {
    gate.last_notify_at = Some(Instant::now() - Duration::from_millis(251));
}

/// A clock-only tick must not request row collection.
#[test]
fn second_rollover_repaints_without_rebuild() {
    let mut gate = RenderGate::default();
    assert_eq!(gate.step(7, 1000.0), GateStep::Rebuild);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(7, 2000.0), GateStep::Repaint);
}

/// Data changes must still rebuild even within the same wall-clock second.
#[test]
fn sig_move_rebuilds() {
    let mut gate = RenderGate::default();
    gate.step(7, 1000.0);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 1100.0), GateStep::Rebuild);
}

/// Rejected samples must remain eligible after the shared floor expires.
#[test]
fn floor_suppresses_both() {
    let mut gate = RenderGate::default();
    gate.step(7, 1000.0);
    assert_eq!(gate.step(7, 2000.0), GateStep::Idle);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Rebuild);
    assert_eq!(gate.step(8, 3000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 3000.0), GateStep::Repaint);
}

/// Hidden samples coalesce and cannot cause a second activation catch-up.
#[test]
fn inactive_gate_defers_then_catches_up_once() {
    let mut gate = RenderGate::default();
    assert!(!gate.set_active(false));
    assert_eq!(gate.step(7, 1000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    assert!(gate.set_active(true));
    assert!(!gate.set_active(true));
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    gate.set_active(false);
    assert!(!gate.set_active(true));
}

/// Detached panels lacking activation events must keep receiving updates.
#[test]
fn default_gate_is_active() {
    let mut gate = RenderGate::default();
    assert_eq!(gate.step(1, 1000.0), GateStep::Rebuild);
}

/// Merely switching an unchanged tab must not collect rows.
#[test]
fn activation_without_pending_is_noop() {
    let mut gate = RenderGate::default();
    assert!(!gate.set_active(true));
    assert!(!gate.set_active(false));
    assert!(!gate.set_active(true));
}

/// The Orders compatibility wrapper must keep the same admission decisions.
#[test]
fn should_notify_matches_step() {
    let mut step = RenderGate::default();
    let mut notify = RenderGate::default();
    for (sig, ms) in [(1, 1000.0), (1, 1000.0), (1, 2000.0), (2, 2100.0)] {
        elapse_floor(&mut step);
        elapse_floor(&mut notify);
        assert_eq!(
            notify.should_notify(sig, ms),
            step.step(sig, ms) != GateStep::Idle
        );
    }
    step.set_active(false);
    notify.set_active(false);
    elapse_floor(&mut step);
    elapse_floor(&mut notify);
    assert_eq!(
        notify.should_notify(3, 3000.0),
        step.step(3, 3000.0) != GateStep::Idle
    );
}

/// Reverting the sound picker to a fixed 94-wide box must fail: every built-in sound, every
/// language, both font steps, shows whole on the shared sound trigger.
#[gpui::test]
fn sound_names_show_whole_on_the_sound_trigger(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};

    let names = crate::media::sound::builtin_names();
    crate::controls::trigger_fit::probe::every_locale(
        cx,
        move |_, cx| {
            let mut col = gpui::div().flex().flex_col();
            for (ix, name) in names.iter().enumerate() {
                col = col.child(
                    gpui::div()
                        .flex_none()
                        .debug_selector(move || format!("snd-{ix}"))
                        .child(super::sound_dropdown(
                            format!("probe-snd-{ix}"),
                            name.to_string(),
                            super::SOUND_TRIGGER_MIN_W,
                            cx,
                        )),
                );
            }
            col.into_any_element()
        },
        |frame| {
            for (ix, name) in names.iter().enumerate() {
                frame.assert_holds(&format!("snd-{ix}"), name);
            }
        },
    );
}
