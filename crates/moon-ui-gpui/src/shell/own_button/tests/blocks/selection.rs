//! The selected size must survive the actual startup boundary before any window can grant a slot.

use std::{cell::RefCell, rc::Rc};

use moon_core::config::{
    self, DetectViewFile, LiteCfg, WindowLayout, paths,
    presets::{PresetId, Sections, sections::lite::LiteSectionPayload, user},
};
use serde_json::json;

use super::*;
use crate::{
    persistence::{
        auto_dock_persist, chart_persist, coordinator::PersistenceCoordinator, dock_persist,
        window_state_persist,
    },
    startup::boot,
};

const LONG: &str = "Button~long";

mod peers;

/// The built-in row hides the fifth slot. An optional own size button must be
/// installed before applying this preset's different Lite count.
fn add_preset(
    b: &mut crate::Backend,
    name: &str,
    mode: PresetMode,
    count: u8,
    size: Option<LibraryId>,
    long: LibraryId,
) -> PresetId {
    let (layout, settings) = match mode {
        PresetMode::Manual => ("manual_dock", "blocks"),
        PresetMode::Auto => ("auto_dock", "auto_blocks"),
    };
    let mut blocks = copies::charts(mode);
    blocks.entries.remove(OTHER);
    blocks.entries.insert(LONG.into(), link(long));
    let tree = if let Some(size) = size {
        blocks.entries.insert("Button".into(), link(size));
        copies::row(&["ChartTabs", "Button", LONG])
    } else {
        copies::row(&["ChartTabs", LONG])
    };
    let lite = LiteSectionPayload {
        cfg: LiteCfg {
            on: true,
            size_buttons: count.into(),
            ..Default::default()
        },
        silence_hidden_hotkeys: true,
    };
    let preset = user::snapshot(
        name,
        mode,
        Sections::from([
            (layout.into(), json!(tree)),
            (settings.into(), json!(blocks)),
            ("lite".into(), json!(lite)),
        ]),
    )
    .unwrap();
    b.presets
        .add_user(&paths::user_presets_dir(), preset, &[], false)
        .unwrap()
}

/// Save the workspace and serialize only the groups. A full config save uses the OS keyring.
fn save(t: &mut Terminal) -> Vec<u8> {
    assert!(paths::has_data_dir_override());
    let groups = t.backend.update(&mut t.cx, |b, _| {
        b.finish_pending_persistence();
        assert!(b.config.servers.iter().all(|server| server.synthetic));
        config::write_file_atomic(
            &paths::blocks_path(),
            b.presets.library.to_json().unwrap().as_bytes(),
            "test blocks",
        )
        .unwrap();
        serde_json::to_vec(&b.config.groups).unwrap()
    });
    copies::profile::save(t);
    assert!(!paths::servers_path().exists());
    groups
}

/// Restore the saved group choices into fresh synthetic sessions before preset startup.
fn restart(groups: &[u8]) -> Terminal {
    assert!(paths::has_data_dir_override());
    let mut cfg = fixtures::app_config(3);
    cfg.groups = serde_json::from_slice(groups).unwrap();
    cfg.charts_split_by_core = false;
    for server in &mut cfg.servers {
        server.synthetic = true;
    }
    let mut layout = WindowLayout::load(config::profile_age());
    let chart_specs = chart_persist::load_all();
    let (dock_states, detached) = window_state_persist::load_all();
    let auto_dock_startup = auto_dock_persist::load().into_startup_state();
    let detects_view = DetectViewFile::load();
    let loaded = boot::load_presets(
        &[GROUP.into()],
        &mut layout,
        &dock_states,
        auto_dock_startup.topology.as_ref().map(|s| &s.topology),
        &detects_view,
        &chart_specs,
        &detached,
        true,
    );
    assert!(loaded.writable);
    let parts = boot::BackendParts {
        cfg,
        layout,
        layout_dirty: loaded.policy_changed,
        epoch: 0.,
        persistence: Rc::new(RefCell::new(PersistenceCoordinator::start())),
        reports: None,
        valuation: None,
        crowd_live: false,
        detects_view,
        presets: loaded.state,
        presets_dirty: loaded.dirty,
        presets_writable: loaded.writable,
        dock_states,
        auto_dock_startup,
        firetest: None,
        detached,
        chart_specs,
        figures: Default::default(),
    };
    let mut cx = Terminal::app();
    let backend = cx.update(|app| boot::new_backend(parts, app).0);
    backend.update(&mut cx, |b, _| {
        // This is the first tick. A registered dock must not be needed to protect the size.
        check_slot(b);
        copies::seed(b);
        b.session.seed_venue(
            1,
            moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(4)),
            "USDT",
        );
    });
    cx.update(|app| {
        let names = dock_persist::instance_names(backend.read(app));
        dock_persist::register_instances(app, &backend, 0., names);
    });
    Terminal::open(cx, backend, GROUP, [1600., 900.], None)
}

/// An unpublished slot set is deliberately permissive. Check both the publication and the result.
fn check_slot(b: &mut crate::Backend) {
    assert_eq!(
        b.own_button_slots
            .for_group(GROUP, b.workspace_mode(GROUP))
            .cloned(),
        Some([K::OrderSize(4)].into())
    );
    assert!(b.layout.lite_silences(GROUP));
    assert!(b.lite_cfg(GROUP).on && b.lite_cfg(GROUP).size_buttons < 5);
    b.bound_lite_selection();
    assert_eq!(b.config.group_ref(GROUP).unwrap().trade.order_size_sel, 4);
}

/// The fifth size must reach the channel, not merely stay highlighted in the header.
fn long_order(t: &mut Terminal, core: u64) {
    t.backend.update(&mut t.cx, |b, _| check_slot(b));
    let size = shown(t, "Button");
    assert!(size.pressed, "{size:?}");
    let long = shown(t, LONG);
    assert!(long.enabled(), "{long:?}");
    assert_eq!(long.reach, "XALPHA");
    assert!(long.tooltip.contains("155.5 USDT eq."), "{long:?}");
    let account = if core == 1 { "CORE_A" } else { "CORE_C" };
    assert!(long.tooltip.contains(account), "{long:?}");
    tap(t, "own-block-Button~long");
    let command = accepted(core, A_MARKET, "PlaceOrder");
    assert!(
        command.contains("size: 155.5,") && command.contains("short: false"),
        "{command}"
    );
}

/// The destination may have the same Lite policy. The very next order must already use B1.
#[test]
fn identical_lite_limits_drop_the_old_slot_before_an_immediate_order() {
    terminal(
        concat!(
            module_path!(),
            "::identical_lite_limits_drop_the_old_slot_before_an_immediate_order"
        ),
        |t| {
            let (with, without) = t.backend.update(&mut t.cx, |b, _| {
                let trade = &mut b.config.group_mut(GROUP).trade;
                trade.order_sizes_usd = [11., 22., 33., 44., 155.5, 66.];
                let lib = Arc::make_mut(&mut b.presets.library);
                let size = lib
                    .add(definition(ButtonAction::Key(K::OrderSize(4))))
                    .unwrap();
                let long = lib.add(definition(ButtonAction::Key(K::NewLong))).unwrap();
                (
                    add_preset(b, "With extra", PresetMode::Manual, 1, Some(size), long),
                    add_preset(b, "Without extra", PresetMode::Manual, 1, None, long),
                )
            });
            t.choose(&with);
            tap(t, BUTTON);
            t.settle();
            long_order(t, 1);
            t.choose(&without);
            tap(t, "own-block-Button~long");
            let order = accepted(1, A_MARKET, "PlaceOrder");
            assert!(order.contains("size: 11.0,"), "{order}");
        },
    );
}

/// Closing the last extra slot through the dock, without switching presets, must retire it now.
#[test]
fn native_tab_close_retires_a_size_and_a_sell_in_both_modes() {
    terminal(
        concat!(
            module_path!(),
            "::native_tab_close_retires_a_size_and_a_sell_in_both_modes"
        ),
        |t| {
            let (manual, auto) = t.backend.update(&mut t.cx, |b, _| {
                b.config.group_mut(GROUP).trade.order_size_sel = 0;
                let lib = Arc::make_mut(&mut b.presets.library);
                let size = lib
                    .add(definition(ButtonAction::Key(K::OrderSize(4))))
                    .unwrap();
                let sell = lib
                    .add(definition(ButtonAction::Key(K::SellPreset(5))))
                    .unwrap();
                let long = lib.add(definition(ButtonAction::Key(K::NewLong))).unwrap();
                (
                    add_preset(b, "Extra size", PresetMode::Manual, 1, Some(size), long),
                    add_preset(b, "Extra sell", PresetMode::Auto, 1, Some(sell), long),
                )
            });
            t.choose(&manual);
            for (mode, key) in [
                (WorkspaceMode::Classic, K::OrderSize(4)),
                (WorkspaceMode::AutoTrading, K::SellPreset(5)),
            ] {
                if mode == WorkspaceMode::AutoTrading {
                    t.backend.update(&mut t.cx, |b, cx| {
                        b.presets.active_auto = auto.clone();
                        b.presets.pending_auto_apply = true;
                        assert!(b.set_workspace_mode(GROUP, mode, cx));
                        b.select_auto_workspace_core(GROUP, Some(3), cx);
                    });
                    t.settle();
                }
                t.backend.update(&mut t.cx, |b, cx| {
                    b.edit_lite(GROUP, |cfg| cfg.sell_buttons = 1, cx);
                    assert!(
                        b.own_button_slots
                            .for_group(GROUP, mode)
                            .unwrap()
                            .contains(&key)
                    );
                });
                t.settle();
                assert!(shown(t, "Button").enabled(), "{mode:?}");
                tap(t, BUTTON);
                t.settle();
                assert!(shown(t, "Button").pressed);
                t.act(|shell, _, cx| {
                    shell.dock.update(cx, |_, app| {
                        app.emit(moon_ui::DockEvent::PanelCloseRequested {
                            panel_name: "Button".into(),
                        })
                    })
                });
                t.backend.read_with(&t.cx, |b, _| {
                    let trade = &b.config.group_ref(GROUP).unwrap().trade;
                    assert_eq!(trade.order_size_sel, 0, "{mode:?}");
                    assert_eq!(trade.exit.fixed_sell_slot, None, "{mode:?}");
                    assert!(
                        b.own_button_slots
                            .for_group(GROUP, mode)
                            .unwrap()
                            .is_empty()
                    );
                });
            }
        },
    );
}

/// Opening a group after startup must install a real empty set even without a writable journal.
#[test]
fn late_group_in_a_read_only_profile_bounds_both_controls() {
    terminal(
        concat!(
            module_path!(),
            "::late_group_in_a_read_only_profile_bounds_both_controls"
        ),
        |t| {
            let name = "UNIT_LATE";
            t.backend.update(&mut t.cx, |b, _| {
                b.presets_writable = false;
                b.config.servers[2].group = name.into();
                let trade = &mut b.config.group_mut(name).trade;
                trade.order_size_sel = 5;
                trade.exit.fixed_sell_slot = Some(6);
                b.layout
                    .workspace_mode_by_group
                    .insert(name.into(), WorkspaceMode::Classic);
                b.layout.lite_silence_by_group.insert(name.into(), true);
            });
            t.open_peer(name, [1200., 700.]);
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(
                    name,
                    |cfg| {
                        cfg.on = true;
                        cfg.size_buttons = 3;
                        cfg.sell_buttons = 2;
                    },
                    cx,
                );
                let trade = &b.config.group_ref(name).unwrap().trade;
                assert_eq!(trade.order_size_sel, 2);
                assert_eq!(trade.exit.fixed_sell_slot, None);
            });
        },
    );
}

/// A single B5 click must size the next order across restart, preset and mode changes
/// until a preset removes the fifth slot.
#[test]
fn new_long_keeps_the_clicked_own_size_through_restart_preset_and_mode_changes() {
    terminal(
        concat!(
            module_path!(),
            "::new_long_keeps_the_clicked_own_size_through_restart_preset_and_mode_changes"
        ),
        |t| {
            let (first, next, without) = t.backend.update(&mut t.cx, |b, _| {
                let trade = &mut b.config.group_mut(GROUP).trade;
                trade.order_size_sel = 0;
                trade.order_sizes_usd = [11., 22., 33., 44., 155.5, 66.];
                let lib = Arc::make_mut(&mut b.presets.library);
                let size = lib
                    .add(definition(ButtonAction::Key(K::OrderSize(4))))
                    .unwrap();
                let long = lib.add(definition(ButtonAction::Key(K::NewLong))).unwrap();
                let first = add_preset(b, "Initial", PresetMode::Manual, 2, Some(size), long);
                let next = add_preset(b, "Second", PresetMode::Manual, 1, Some(size), long);
                let without = add_preset(b, "No extra size", PresetMode::Manual, 1, None, long);
                let auto = add_preset(b, "Auto", PresetMode::Auto, 2, Some(size), long);
                b.presets.active_auto = auto;
                b.presets.pending_auto_apply = true;
                (first, next, without)
            });
            t.choose(&first);
            assert!(!shown(t, "Button").pressed);
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            t.settle();
            long_order(t, 1);
            let groups = save(t);
            let mut fresh = restart(&groups);
            long_order(&mut fresh, 1);
            fresh.choose(&next);
            long_order(&mut fresh, 1);
            for (mode, core) in [(WorkspaceMode::AutoTrading, 3), (WorkspaceMode::Classic, 1)] {
                fresh.backend.update(&mut fresh.cx, |b, cx| {
                    assert!(b.set_workspace_mode(GROUP, mode, cx));
                    if mode == WorkspaceMode::AutoTrading {
                        b.select_auto_workspace_core(GROUP, Some(3), cx);
                    }
                });
                fresh.settle();
                long_order(&mut fresh, core);
            }
            fresh.choose(&without);
            fresh.backend.update(&mut fresh.cx, |b, _| {
                let slots = b.own_button_slots.for_group(GROUP, WorkspaceMode::Classic);
                assert!(slots.is_some_and(|s| s.is_empty()));
                b.bound_lite_selection();
                assert_eq!(b.config.group_ref(GROUP).unwrap().trade.order_size_sel, 0);
            });
        },
    );
}
