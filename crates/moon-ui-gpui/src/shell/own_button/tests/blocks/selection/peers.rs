//! An AUTO reset changes the shared dock even if there are no shared columns to replay.

use super::*;
use crate::shell::{Shell, presets::DockReset};

const OWNER: &str = "UNIT_02";

/// The second window edits the layout. Orders are always placed in the untouched first window.
fn owner<R>(
    t: &mut Terminal,
    f: impl FnOnce(&mut Shell, &mut Window, &mut gpui::Context<Shell>) -> R,
) -> R {
    let (shell, window) = t.peer.as_ref().unwrap();
    let result = window
        .update(&mut t.cx, |_, w, c| shell.update(c, |s, c| f(s, w, c)))
        .unwrap();
    t.settle();
    result
}

/// Enter AUTO through the window reconciliation path so that the local Lite section is installed.
fn enter_auto(t: &mut Terminal, group: &str) {
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, cx));
        if group == GROUP {
            b.select_auto_workspace_core(group, Some(3), cx);
        }
    });
    t.settle();
}

/// Start from two real docks with one shared placement. Undo also covers a late AUTO peer.
fn close_size(t: &mut Terminal, late: bool) -> PresetId {
    let id = t.backend.update(&mut t.cx, |b, _| {
        b.config.group_mut(GROUP).trade.order_sizes_usd = [11., 22., 33., 44., 155.5, 66.];
        let lib = Arc::make_mut(&mut b.presets.library);
        let size = lib
            .add(definition(ButtonAction::Key(K::OrderSize(4))))
            .unwrap();
        let long = lib.add(definition(ButtonAction::Key(K::NewLong))).unwrap();
        add_preset(b, "Shared sizes", PresetMode::Auto, 3, Some(size), long)
    });
    enter_auto(t, OWNER);
    if !late {
        enter_auto(t, GROUP);
    }
    assert!(owner(t, |s, w, c| s.switch_preset(
        PresetMode::Auto,
        &id,
        w,
        c
    )));
    if !late {
        assert!(shown(t, "Button").enabled());
    }
    owner(t, |s, _, cx| {
        s.dock.update(cx, |_, app| {
            app.emit(moon_ui::DockEvent::PanelCloseRequested {
                panel_name: "Button".into(),
            })
        })
    });
    if !late {
        let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
        assert!(v.debug_bounds(BUTTON).is_none());
    }
    id
}

/// Run the same selection bound as the startup tick before testing the actual send.
fn order_after_tick(t: &mut Terminal, expected: &str) {
    t.backend.update(&mut t.cx, |b, _| {
        assert!(b.layout.lite_silences(GROUP));
        assert_eq!(b.lite_cfg(GROUP).size_buttons, 3);
        b.bound_lite_selection();
    });
    t.settle();
    tap(t, "own-block-Button~long");
    let order = accepted(3, A_MARKET, "PlaceOrder");
    assert!(order.contains(expected), "{order}");
}

/// The peer may click the returned size before any further preset notification arrives.
#[test]
fn reset_restores_the_peer_size_for_the_next_order() {
    terminal_with_peer(
        concat!(
            module_path!(),
            "::reset_restores_the_peer_size_for_the_next_order"
        ),
        Some(OWNER),
        |t| {
            let id = close_size(t, false);
            assert!(owner(t, |s, w, c| s.reset_preset(
                PresetMode::Auto,
                &id,
                w,
                c
            )));
            tap(t, BUTTON);
            order_after_tick(t, "size: 155.5,");
        },
    );
}

/// A dock-only reset has no Lite or block settings to trigger a second update.
#[test]
fn dock_reset_restores_the_peer_size_for_the_next_order() {
    terminal_with_peer(
        concat!(
            module_path!(),
            "::dock_reset_restores_the_peer_size_for_the_next_order"
        ),
        Some(OWNER),
        |t| {
            close_size(t, false);
            assert_eq!(
                owner(t, |s, w, c| s.reset_preset_dock(w, c)),
                DockReset::Done
            );
            tap(t, BUTTON);
            order_after_tick(t, "size: 155.5,");
        },
    );
}

/// The peer joins after Reset, so it starts with B5 even if the original Reset missed its peers.
#[test]
fn undo_removes_the_peer_size_before_the_next_order() {
    terminal_with_peer(
        concat!(
            module_path!(),
            "::undo_removes_the_peer_size_before_the_next_order"
        ),
        Some(OWNER),
        |t| {
            let id = close_size(t, true);
            assert!(owner(t, |s, w, c| s.reset_preset(
                PresetMode::Auto,
                &id,
                w,
                c
            )));
            let generation = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.reset_generation);
            enter_auto(t, GROUP);
            tap(t, BUTTON);
            t.backend.update(&mut t.cx, |b, _| check_slot(b));
            assert!(owner(t, |s, w, c| s.undo_preset_reset(generation, w, c)));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            assert!(v.debug_bounds(BUTTON).is_none());
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.config.group_ref(GROUP).unwrap().trade.order_size_sel, 2);
            });
            order_after_tick(t, "size: 33.0,");
        },
    );
}
