//! The preview, save plan and live order settings have different lifetimes.

use super::*;
use crate::shell::editor::preferences::Preferences;
use moon_core::config::{
    GroupConfig,
    presets::{
        edit::bars::{self as edit_rows, BarOp, Source},
        sections::bars::{self, BarId, PlaceId},
    },
};

/// Read selected slots from the real group after a coordination tick, never from a view.
fn selection(t: &mut Terminal) -> (usize, Option<usize>) {
    t.backend.update(&mut t.cx, |b, _| {
        b.bound_lite_selection();
        let trade = &b.config.groups[0].trade;
        (trade.order_size_sel, trade.exit.fixed_sell_slot)
    })
}

/// The scene projects each accepted step even while its live toolbar stays untouched.
fn preview(t: &mut Terminal) -> (usize, usize) {
    t.with_shell(|s, _, cx| {
        let mut prefs = Preferences::default();
        prefs.refresh(s.editing.as_ref().expect("editing").read(cx), cx);
        let view = prefs.lite().expect("preview");
        (view.size_buttons(), view.sell_buttons())
    })
}

/// Preview, undo, redo and cancel keep F5 and S5. Only an acknowledged save changes live limits.
#[test]
fn only_done_can_bound_the_current_live_selection() {
    run(
        concat!(
            module_path!(),
            "::only_done_can_bound_the_current_live_selection"
        ),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            t.backend.update(&mut t.cx, |b, cx| {
                b.layout.lite_silence_by_group.insert(GROUP.into(), true);
                b.edit_lite(GROUP, |cfg| cfg.on = false, cx);
                let mut group = GroupConfig::new(GROUP);
                group.trade.order_sizes_usd = [11., 22., 33., 44., 55., 66.];
                group.trade.exit.fixed_sell_pcts = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
                group.trade.order_size_sel = 4;
                group.trade.exit.fixed_sell_slot = Some(5);
                b.config.groups = vec![group];
            });
            let stored = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.config.groups[0].trade.clone())
            };
            let untouched = stored(t);
            let start = (4, Some(5));
            assert_eq!(selection(t), start);
            assert_eq!(stored(t), untouched);
            for done in [false, true] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                for (place, count) in [("trading.size_buttons", 2), ("trading.sell_buttons", 0)] {
                    edit(
                        t,
                        EditOp::Bars(BarOp::SetCount {
                            place: PlaceId(place.into()),
                            count,
                        }),
                    );
                }
                assert_eq!(preview(t), (2, 0));
                assert_eq!(selection(t), start);
                assert_eq!(stored(t), untouched);
                act(t, |s, _, cx| {
                    s.editing.as_ref().unwrap().update(cx, Editor::undo)
                });
                assert_eq!(preview(t), (2, 6));
                assert_eq!(selection(t), start);
                assert_eq!(stored(t), untouched);
                act(t, |s, _, cx| {
                    s.editing.as_ref().unwrap().update(cx, Editor::redo)
                });
                assert_eq!(preview(t), (2, 0));
                assert_eq!(selection(t), start);
                assert_eq!(stored(t), untouched);
                if !done {
                    act(t, cancel);
                    assert_eq!(selection(t), start);
                    assert_eq!(stored(t), untouched);
                    assert!(load(t).groups[GROUP].live_manual.bars.is_none());
                } else {
                    t.with_shell(save);
                    let state = load(t);
                    assert_eq!(selection(t), (1, None));
                    assert_eq!(stored(t).order_sizes_usd, untouched.order_sizes_usd);
                    assert_eq!(
                        stored(t).exit.fixed_sell_pcts,
                        untouched.exit.fixed_sell_pcts
                    );
                    let rows = state.groups[GROUP]
                        .live_manual
                        .bars
                        .as_ref()
                        .expect("saved controls");
                    assert_eq!(
                        rows.find(&PlaceId("trading.size_buttons".into()))
                            .unwrap()
                            .1
                            .count(),
                        Some(2)
                    );
                    assert_eq!(
                        rows.find(&PlaceId("trading.sell_buttons".into()))
                            .unwrap()
                            .1
                            .count(),
                        Some(0)
                    );
                }
            }
        },
    );
}

/// A dock-only reset can delete the last accessible copy of a sell strip.
#[test]
fn resetting_the_dock_retires_the_cached_panel_and_its_slots() {
    use crate::shell::presets::DockReset;
    run(
        concat!(
            module_path!(),
            "::resetting_the_dock_retires_the_cached_panel_and_its_slots"
        ),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            let old = t.backend.update(&mut t.cx, |b, cx| {
                let mut rows = bars::derive(&|_| false, 3, 0);
                edit_rows::apply(
                    &mut rows,
                    &BarOp::CreatePanel {
                        name: "Buttons".into(),
                        source: Some(Source::Add(bars::controls::SELLS)),
                    },
                    1,
                )
                .unwrap();
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx);
                b.bars(GROUP)
            });
            assert_eq!(old.slots, (3, 6));
            assert_eq!(
                t.with_shell(|s, w, c| s.reset_preset_dock(w, c)),
                DockReset::Done
            );
            t.backend.read_with(&t.cx, |b, _| {
                let now = b.bars(GROUP);
                assert_ne!(now.revision, old.revision);
                assert!(now.row(&BarId::Panel("Buttons".into())).is_empty());
                assert_eq!(now.slots, (3, 0));
            });
        },
    );
}

/// A blank desktop borrows the group's visibility policy, never a departed command.
#[test]
fn empty_start_owns_the_preview_rows_through_resume_and_done() {
    use moon_core::config::presets::{
        actions::{ButtonAction, WindowAction},
        library::{Button, OwnBlock},
    };
    run(
        concat!(
            module_path!(),
            "::empty_start_owns_the_preview_rows_through_resume_and_done"
        ),
        |t| {
            let outgoing = t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(
                    GROUP,
                    |cfg| {
                        cfg.on = true;
                        cfg.size_buttons = 2;
                        cfg.sell_buttons = 1;
                    },
                    cx,
                );
                let id = std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        label: Some("Other layout".into()),
                        action: Some(ButtonAction::Window(WindowAction::Analytics)),
                        ..Default::default()
                    }))
                    .unwrap();
                let mut rows = bars::derive(&|_| false, 5, 0);
                edit_rows::apply(
                    &mut rows,
                    &BarOp::Place {
                        row: BarId::Header,
                        index: 3,
                        source: Source::Button(id),
                    },
                    78,
                )
                .unwrap();
                b.install_bars(GROUP, PresetMode::Manual, Some(rows.clone()), cx);
                rows
            });
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Chart));
            type_name(t, "Clean chart");
            let preview_rows = |t: &mut Terminal| {
                t.with_shell(|s, _, cx| {
                    let e = s.editing.as_ref().unwrap().read(cx);
                    let mut prefs = Preferences::default();
                    prefs.refresh(e, cx);
                    let rows = prefs.lite().unwrap();
                    assert_eq!(rows.placements(), e.rows(cx).placements());
                    rows.placements().clone()
                })
            };
            let shown = preview_rows(t);
            assert_eq!(preview(t), (2, 1));
            assert!(shown.items().all(|(_, i)| i.library_id().is_none()));
            // The profile can change while a draft is parked. Resume still owns the captured policy.
            act(t, close);
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(
                    GROUP,
                    |cfg| {
                        cfg.size_buttons = 5;
                        cfg.sell_buttons = 4;
                    },
                    cx,
                )
            });
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.lite_cfg(GROUP).size_buttons),
                5
            );
            let stored = load(t);
            t.backend.update(&mut t.cx, |b, _| b.presets = stored);
            act(t, |s, w, c| open(s, Entry::Resume, w, c));
            assert_eq!(preview_rows(t), shown);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.bars(GROUP).effective.rows.clone()),
                outgoing
            );
            act(t, save);
            let state = load(t);
            assert!(state.drafts.is_empty());
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.bars(GROUP).effective.rows.clone()),
                shown
            );
            assert!(state.groups[GROUP].live_manual.bars.is_none());
            let id = state.active(GROUP, PresetMode::Manual);
            let saved = state.users.iter().find(|p| p.id == id).unwrap();
            assert_eq!(saved.sections["lite"]["cfg"]["size_buttons"], 2);
            assert!(!saved.sections.contains_key("bars"));
        },
    );
}
