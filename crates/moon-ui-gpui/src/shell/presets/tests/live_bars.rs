//! The ordinary preset adapters own the live rows, including the inherited, unwritten case.

use moon_core::config::{
    GroupConfig, LiteCfg, WorkspaceMode,
    presets::{
        PresetId, PresetMode, Sections,
        sections::{bars, lite::LiteSectionPayload},
    },
};
use serde_json::json;

use super::terminal::Terminal;
use crate::{
    chrome::lite::{LiteControl, LiteView},
    hotkeys::{self, HotkeyAction},
    test_support::fixtures,
};

pub(super) const GROUP: &str = "UNIT_01";

/// Exercise the real adapter order and the actual window over an isolated profile.
pub(super) fn run(test: &str, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(1, app));
            backend.update(&mut cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
                b.config.groups = vec![GroupConfig::new(GROUP)];
            });
            let mut t = Terminal::open(cx, backend, GROUP, [1600., 900.], None);
            check(&mut t);
        });
    });
}

/// Run an ordinary partial switch without manufacturing unrelated dock settings.
pub(super) fn install(t: &mut Terminal, mode: PresetMode, sections: Sections) -> Sections {
    t.with_shell(|shell, window, cx| {
        let mut ctx = shell.unmeasured_lease(mode, window, cx);
        ctx.apply(mode, &PresetId::user("case"), &sections, true);
        ctx.capture(mode, true)
    })
}

/// Losing the explicit placement order on departure or treating an absent key like Reset loses edits.
#[test]
fn rows_follow_the_switch_and_the_derive_marker() {
    run(
        concat!(
            module_path!(),
            "::rows_follow_the_switch_and_the_derive_marker"
        ),
        |t| {
            for (mode, key) in [
                (PresetMode::Manual, "bars"),
                (PresetMode::Auto, "auto_bars"),
            ] {
                let capture = install(t, mode, Sections::new());
                assert!(
                    !capture.contains_key(key),
                    "an untouched window must not materialize rows"
                );
                let rows = json!(bars::derive(&|k| k == "header.clock", 4, 2));
                let plan = Sections::from([(key.into(), rows.clone())]);
                assert_eq!(install(t, mode, plan).get(key), Some(&rows));
                assert_eq!(install(t, mode, Sections::new()).get(key), Some(&rows));
                t.cx.update(|app| {
                    let b = t.backend.read(app);
                    let live = match mode {
                        PresetMode::Manual => &b.presets.groups[GROUP].live_manual,
                        PresetMode::Auto => &b.presets.live_auto,
                    };
                    assert_eq!(json!(live.bars), rows);
                    assert!(b.presets.groups[GROUP].live_auto.bars.is_none());
                });
                let reset = Sections::from([(key.into(), json!("derive"))]);
                assert!(!install(t, mode, reset).contains_key(key));
            }
        },
    );
}

/// Applying the narrow Lite fallback first must not deselect an allowed F5 or S5.
#[test]
fn the_final_rows_alone_choose_the_live_slots() {
    run(
        concat!(
            module_path!(),
            "::the_final_rows_alone_choose_the_live_slots"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                let trade = &mut b.config.groups[0].trade;
                trade.order_size_sel = 4;
                trade.exit.fixed_sell_slot = Some(5);
                b.config.servers[0].trade = Some(trade.clone());
                b.preview = Some(b.config.clone());
            });
            let policy = LiteSectionPayload {
                cfg: LiteCfg {
                    on: true,
                    size_buttons: 2,
                    sell_buttons: 1,
                    ..Default::default()
                },
                silence_hidden_hotkeys: true,
            };
            let plan = Sections::from([
                ("lite".into(), json!(policy)),
                ("bars".into(), json!(bars::derive(&|_| true, 5, 5))),
            ]);
            let check = |t: &mut Terminal, selected| {
                t.cx.update(|app| {
                    let b = t.backend.read(app);
                    for config in [&b.config, b.preview.as_ref().expect("settings preview")] {
                        for trade in [
                            &config.groups[0].trade,
                            config.servers[0].trade.as_ref().expect("core sizes"),
                        ] {
                            assert_eq!(
                                (trade.order_size_sel, trade.exit.fixed_sell_slot),
                                selected
                            );
                        }
                    }
                });
            };
            install(t, PresetMode::Manual, plan);
            check(t, (4, Some(5)));
            let smaller = Sections::from([("bars".into(), json!(bars::derive(&|_| true, 3, 0)))]);
            install(t, PresetMode::Manual, smaller);
            check(t, (2, None));
            install(
                t,
                PresetMode::Manual,
                Sections::from([("bars".into(), json!("derive"))]),
            );
            check(t, (1, None));
        },
    );
}

/// Drawing from the legacy config after a row-only switch would resurrect the hidden controls.
#[test]
fn rows_drive_painted_visibility_and_counts() {
    run(
        concat!(module_path!(), "::rows_drive_painted_visibility_and_counts"),
        |t| {
            let plan = Sections::from([(
                "bars".into(),
                json!(bars::derive(&|k| k == "header.clock", 2, 0)),
            )]);
            install(t, PresetMode::Manual, plan);
            t.cx.update(|app| {
                let view = LiteView::resolve(t.backend.read(app), GROUP, t.window.into(), app);
                assert!(view.shows(LiteControl::Clock));
                for hidden in [
                    LiteControl::Quiet,
                    LiteControl::SellButtons,
                    LiteControl::ChartScale,
                    LiteControl::DetectsGear,
                ] {
                    assert!(!view.shows(hidden), "{hidden:?}");
                }
                assert_eq!((view.size_buttons(), view.sell_buttons()), (2, 0));
            });
        },
    );
}

/// The toolbar must use the live list over an opposite, dormant Lite choice.
#[test]
fn toolbar_reads_the_active_list_without_changing_the_fallback() {
    run(
        concat!(
            module_path!(),
            "::toolbar_reads_the_active_list_without_changing_the_fallback"
        ),
        |t| {
            let fallback = LiteCfg {
                on: true,
                size_buttons: 5,
                sell_buttons: 4,
                ..Default::default()
            };
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(GROUP, |c| *c = fallback.clone(), cx)
            });
            install(
                t,
                PresetMode::Manual,
                Sections::from([(
                    "bars".into(),
                    json!(bars::derive(&|k| k == "header.clock", 3, 1)),
                )]),
            );
            t.cx.update(|app| {
                let b = t.backend.read(app);
                let cfg = LiteView::from_rows(b.bars(GROUP));
                assert_eq!((cfg.size_buttons(), cfg.sell_buttons()), (3, 1));
                assert!(cfg.shows(LiteControl::Clock));
                assert!(!cfg.shows(LiteControl::Ticker));
                assert_eq!(b.layout.lite_for(GROUP), Some(&fallback));
            });
        },
    );
}

/// Consuming a press is insufficient. Verify the selection the next order would actually use.
#[test]
fn hidden_size_key_respects_only_its_windows_policy() {
    run(
        concat!(
            module_path!(),
            "::hidden_size_key_respects_only_its_windows_policy"
        ),
        |t| {
            let plan = Sections::from([("bars".into(), json!(bars::derive(&|_| true, 2, 0)))]);
            install(t, PresetMode::Manual, plan);
            t.backend.update(&mut t.cx, |b, cx| {
                let select =
                    |b: &mut crate::Backend, cx: &mut gpui::Context<crate::Backend>, slot| {
                        assert!(hotkeys::apply(
                            HotkeyAction::OrderSize(slot),
                            b,
                            cx,
                            GROUP,
                            crate::shell::own_button::Origin::Key(hotkeys::KeyAim {
                                target: None,
                                active_core: None,
                            })
                        ));
                        b.config.groups[0].trade.order_size_sel
                    };
                assert_eq!(select(b, cx, 0), 0);
                assert_eq!(select(b, cx, 4), 0, "F5 must be consumed without arming it");
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                assert_eq!(select(b, cx, 4), 4);
                b.bound_lite_selection();
                assert_eq!(b.config.groups[0].trade.order_size_sel, 4);
            });
        },
    );
}
