//! Exercise the real key routes, pointer dispatch and channel with two independent windows.

use gpui::{
    AnyWindowHandle, KeyDownEvent, Keystroke, PlatformInput, VisualTestContext, WindowHandle,
};
use moon_core::config::{KeySlot, WorkspaceMode, paths};
use moon_core::session::take_sent_core_commands;
use moon_ui::Root;
use serde_json::{Value, json};

use crate::Backend;
use crate::hotkeys::{HotkeyAction, HotkeyPress};
use crate::shell::editor::gate;
use crate::shell::presets::tests::{copies, terminal::Terminal};
use crate::test_support::HOVERED;
use crate::test_support::fixtures;

mod books;
mod desktop;
mod detached;
mod dialogs;
mod figures;
mod keys;
mod pointer;
mod resizes;
mod rows;
mod transitions;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const CHART: &str = "XALPHAUSDT";
const FIXED: &str = "XBETAUSDT";
const BINDING: &str = "ctrl-alt-shift-f12";
const WIDTH: [f32; 2] = [1920., 960.];

/// The eleventh synthetic core is the first in the second group.
fn run(test: &str, peer: bool, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend =
                cx.update(|app| fixtures::backend_with_cores(if peer { 11 } else { 3 }, app));
            cx.update(|app| crate::startup::boot::install_key_interceptor(&backend, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                if peer {
                    let store = b.session.store_mut();
                    store.ensure(11);
                    store
                        .core_mut(11)
                        .unwrap()
                        .apply(moon_core::feed::FeedMsg::Status(
                            moon_core::feed::ConnStatus::Ready,
                        ));
                    copies::seed_markets(b, 11);
                }
                for group in [GROUP, PEER] {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::Classic);
                    b.presets.group_mut(group);
                }
                b.presets_writable = true;
                b.auto_dock_automatic_persistence_allowed = true;
            });
            let mut terminal = Terminal::open(cx, backend, GROUP, WIDTH, Some((1, CHART.into())));
            if peer {
                terminal.open_peer(PEER, WIDTH);
                terminal.backend.update(&mut terminal.cx, |b, cx| {
                    assert!(b.open_on_main_if_authorized(Some(PEER), (11, CHART.into()), false));
                    cx.notify();
                });
                terminal.settle();
            }
            HOVERED.set(None);
            take_sent_core_commands();
            check(&mut terminal);
            HOVERED.set(None);
        })
    });
}

/// Switch the lock without reaching into any popup or key listener.
fn edit(t: &mut Terminal, handle: WindowHandle<Root>, lock: bool) {
    AnyWindowHandle::from(handle)
        .update(&mut t.cx, |_, window, cx| {
            if lock {
                gate::begin(&t.backend, window, cx, None);
            } else {
                gate::end(&t.backend, window, cx);
            }
        })
        .unwrap();
    t.settle();
    let mut view = visual(t, handle);
    view.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    view.simulate_frame();
}

/// Dispatch to the real focus path and report whether any later listener can still act.
fn key(t: &mut Terminal, handle: WindowHandle<Root>, raw: &str, is_held: bool) -> bool {
    AnyWindowHandle::from(handle)
        .update(&mut t.cx, |_, window, cx| {
            let result = window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(raw).unwrap(),
                    is_held,
                    prefer_character_input: false,
                }),
                cx,
            );
            !result.propagate
        })
        .unwrap()
}

/// Assign a fresh binding, including slots which ship without a key.
fn bind(t: &mut Terminal, slot: KeySlot, raw: &str) {
    t.backend.update(&mut t.cx, |b, _| {
        let hk = &mut b.config.hotkeys;
        for other in KeySlot::all() {
            if hk.key(other) == raw {
                hk.set_key(other, String::new());
            }
        }
        hk.set_key(slot, raw.into());
        assert_eq!(hk.key(slot), raw);
    });
}

/// Include the files a toolbar edit, order or chart gesture could leave behind.
fn profile() -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut dirs = vec![paths::cfg_dir()];
    while let Some(dir) = dirs.pop() {
        if !dir.exists() {
            continue;
        }
        for item in std::fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    files
}

/// Catch writes which are waiting for the persistence tick and cannot yet appear on disk.
fn live(b: &Backend) -> Value {
    let orders: Vec<_> = b
        .session
        .sessions()
        .iter()
        .filter_map(|s| {
            let data = b.session.store().core(s.id)?;
            Some((s.id, format!("{:?}", data.orders)))
        })
        .collect();
    json!({
        "orders": orders,
        "stored_groups": b.config.groups.iter().map(|group|&group.trade).collect::<Vec<_>>(),
        "stored_cores": b.config.servers.iter().map(|core|&core.trade).collect::<Vec<_>>(),
        "sizes": b.write_aligned_order_sizes(GROUP),
        "exit": b.write_aligned_group_exit(GROUP),
        "toolbar": b.order_size_rev,
        "strategies": [b.manual_strat_state(1), b.manual_strat_state(11)],
        "figures": [b.figures.borrow().rev(), b.fig_selected, format!("{:?}", b.fig_selected_host), b.fig_draw_mode,
                    format!("{:?}", b.fig_tool), b.sells_zone_armed()],
        "views": [b.super_zoom_rev, b.center_chart_rev, b.switch_charts_rev, b.follow,
                  b.close_active_chart_rev, b.close_all_charts_rev, b.chart_specs],
        "target": b.main_chart_target(GROUP),
        "layout": b.layout,
        "presets": b.presets,
    })
}

/// The channel and the live/stored values are independent oracles.
fn inert(t: &mut Terminal, drive: impl FnOnce(&mut Terminal)) {
    let before = t.backend.read_with(&t.cx, |b, _| live(b));
    let files = profile();
    take_sent_core_commands();
    drive(t);
    t.settle();
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "unexpected commands: {sent:?}");
    assert_eq!(t.backend.read_with(&t.cx, |b, _| live(b)), before);
    assert_eq!(profile(), files);
}

impl Terminal {
    /// Spend the live hit even before the first locked repaint removes an open menu.
    /// The file and command checks also see deferred handlers, after the next frame.
    pub(in crate::shell) fn check_locked_control(
        &mut self,
        view: &mut VisualTestContext,
        at: gpui::Point<gpui::Pixels>,
        label: &str,
    ) {
        let own = self.window;
        inert(self, |t| {
            view.update(|w, cx| gate::begin(&t.backend, w, cx, None));
            pointer::gestures(view, at, label);
            for stroke in ["f6", "space", "enter"] {
                assert!(key(t, own, stroke, false), "{label} leaked {stroke}");
                view.simulate_event(gpui::KeyUpEvent {
                    keystroke: Keystroke::parse(stroke).unwrap(),
                });
            }
            assert!(route(t, HotkeyAction::OrderSize(5)));
            assert!(route(t, HotkeyAction::SellPreset(4)));
        });
        view.update(|w, cx| gate::end(&self.backend, w, cx));
        self.settle();
    }
}

/// Check the recipient and the wire request, including the selected coin.
fn accepted(core: u64, market: &str, command: &str) {
    let sent = take_sent_core_commands();
    assert_eq!(sent.len(), 1, "{command}: {sent:?}");
    assert_eq!(sent[0].core, core, "{command}: {sent:?}");
    assert!(sent[0].command.contains(command), "{command}: {sent:?}");
    assert!(sent[0].command.contains(market), "{market}: {sent:?}");
}

/// Route a resolved command as a deferred activation would, bypassing the keyboard listener.
fn route(t: &mut Terminal, action: HotkeyAction) -> bool {
    t.with_shell(|s, w, cx| s.dispatch_hotkey(action, HotkeyPress::POINTER, w, cx))
}

/// Set the platform's pointer owner independently of the keyboard's destination.
fn hover(t: &Terminal, handle: WindowHandle<Root>) {
    HOVERED.set(Some(AnyWindowHandle::from(handle).window_id()));
    visual(t, handle).simulate_mouse_move(
        gpui::point(gpui::px(30.), gpui::px(15.)),
        None,
        gpui::Modifiers::none(),
    );
}

/// Give tests access to a real window's draw and input helpers.
fn visual(t: &Terminal, handle: WindowHandle<Root>) -> VisualTestContext {
    VisualTestContext::from_window(handle.into(), &t.cx)
}
