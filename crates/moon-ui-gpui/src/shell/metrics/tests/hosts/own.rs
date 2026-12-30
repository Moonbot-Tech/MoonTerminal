//! Reusable commands share the exact same gate and stale-hit checks in every row.

use super::*;
use crate::shell::own_button::rows as actions;
use moon_core::config::{
    KeySlot,
    presets::{
        actions::ButtonAction,
        library::{Button, LibraryId, OwnBlock},
    },
};
use std::sync::Arc;

/// Use a real action with an observable group-local write and no order.
pub(super) fn insert(t: &mut Terminal, slot: KeySlot) -> LibraryId {
    t.backend.update(&mut t.cx, |b, _| {
        Arc::make_mut(&mut b.presets.library)
            .add(OwnBlock::Button(Button {
                action: Some(ButtonAction::Key(slot)),
                label: Some("Choose".into()),
                ..Default::default()
            }))
            .unwrap()
    })
}

/// The real suffix must contain the command before the shield is engaged.
#[test]
fn own_size_buttons_keep_slots_and_respect_the_lock_in_every_row_and_menu() {
    run(
        concat!(
            module_path!(),
            "::own_size_buttons_keep_slots_and_respect_the_lock_in_every_row_and_menu"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
            for (row, more_id) in [
                (BarId::Header, "header-more"),
                (BarId::Trading, "trading-overflow"),
                (BarId::Chart, "chart-more"),
                (BarId::Panel(PANEL.into()), "button-panel-more"),
            ] {
                for more in [false, true] {
                    v.simulate_resize(size(px(if more { 1180. } else { 2600. }), px(1100.)));
                    dock(
                        t,
                        PresetMode::Manual,
                        if more && matches!(row, BarId::Panel(_)) {
                            110.
                        } else {
                            560.
                        },
                    );
                    let link = insert(t, KeySlot::OrderSize(4));
                    let mut rows = empty();
                    edit::apply(
                        &mut rows,
                        &BarOp::SetCount {
                            place: PlaceId("trading.size_buttons".into()),
                            count: 1,
                        },
                        0,
                    )
                    .unwrap();
                    if more {
                        for _ in 0..if matches!(row, BarId::Panel(_)) { 1 } else { 8 } {
                            append(&mut rows, &row, controls::SELLS);
                        }
                    }
                    let index = rows.row(&row).unwrap().len() - usize::from(row == BarId::Header);
                    let place = place(&mut rows, Source::Button(link), row.clone(), index);
                    t.backend.update(&mut t.cx, |b, _| {
                        b.config
                            .groups
                            .iter_mut()
                            .find(|g| g.name == GROUP)
                            .unwrap()
                            .trade
                            .order_size_sel = 0;
                    });
                    install(t, &rows);
                    t.backend
                        .update(&mut t.cx, crate::panels::instance::own::slots::republish);
                    t.settle();
                    let mut rect = painted(t, v, &row, &place);
                    assert_eq!(rect.is_none(), more, "{row:?} {more}");
                    if more {
                        let trigger = bounds(v, more_id);
                        v.simulate_click(trigger.center(), Modifiers::none());
                        t.settle();
                        rect = painted(t, v, &row, &place);
                    }
                    let rect = rect.unwrap_or_else(|| panic!("missing {row:?} {more}"));
                    let at = matrix::guarded(
                        t,
                        v,
                        &row,
                        &place,
                        bars::OWN_BUTTON,
                        more.then_some(more_id),
                        rect,
                    )
                    .center();
                    v.simulate_mouse_move(at, None, Modifiers::none());
                    v.simulate_click(at, Modifiers::none());
                    t.settle();
                    t.backend.update(&mut t.cx, |b, _| {
                        let selected = |b: &crate::Backend| {
                            b.config.group_ref(GROUP).unwrap().trade.order_size_sel
                        };
                        assert_eq!(selected(b), 4, "press on {row:?} {more}");
                        b.bound_bar_selection(GROUP);
                        assert_eq!(
                            selected(b),
                            4,
                            "custom placement must grant F5, {row:?} {more}"
                        );
                    });
                    v.simulate_keystrokes("escape");
                    t.settle();
                    edit::apply(&mut rows, &BarOp::Remove(place), 0).unwrap();
                    install(t, &rows);
                    t.backend
                        .update(&mut t.cx, crate::panels::instance::own::slots::republish);
                    assert_eq!(
                        t.backend.read_with(&t.cx, |b, _| b
                            .config
                            .group_ref(GROUP)
                            .unwrap()
                            .trade
                            .order_size_sel),
                        0,
                        "removed {row:?} {more}"
                    );
                }
            }
        },
    );
}

/// Every live command must be silent under the lock and reach its actual destination after
/// release. Short labels keep both inline and overflow paths deterministic.
#[test]
fn every_library_action_is_inert_inline_and_in_more_while_editing() {
    run(
        concat!(
            module_path!(),
            "::every_library_action_is_inert_inline_and_in_more_while_editing"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
            matrix::tools(t, v);
            actions::seed(t);
            let cards = t.backend.update(&mut t.cx, |b, _| {
                let library = Arc::make_mut(&mut b.presets.library);
                ButtonAction::all()
                    .map(|action| {
                        let id = library
                            .add(OwnBlock::Button(Button {
                                action: Some(action),
                                label: Some("Test".into()),
                                ..Default::default()
                            }))
                            .unwrap();
                        (action, id)
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(cards.len(), 39);
            for (row, menu) in [
                (BarId::Header, "header-more"),
                (BarId::Trading, "trading-overflow"),
                (BarId::Chart, "chart-more"),
                (BarId::Panel(PANEL.into()), "button-panel-more"),
            ] {
                let panel = matches!(row, BarId::Panel(_));
                for more in [false, true] {
                    v.simulate_resize(size(px(if more { 1180. } else { 2600. }), px(1080.)));
                    dock(
                        t,
                        PresetMode::Manual,
                        if more && panel { 110. } else { 560. },
                    );
                    actions::reset(t);
                    let mut base = empty();
                    if more {
                        for _ in 0..if panel { 1 } else { 8 } {
                            append(&mut base, &row, controls::SELLS);
                        }
                    }
                    let index = base.row(&row).unwrap().len() - usize::from(row == BarId::Header);
                    for &(action, link) in &cards {
                        let mut rows = base.clone();
                        let id = place(&mut rows, Source::Button(link), row.clone(), index);
                        install(t, &rows);
                        let case = format!("{action:?} {row:?} more={more}");
                        assert_eq!(painted(t, v, &row, &id).is_none(), more, "{case}");
                        if more {
                            let at = bounds(v, menu).center();
                            v.simulate_click(at, Modifiers::none());
                            t.settle();
                        }
                        let face =
                            painted(t, v, &row, &id).unwrap_or_else(|| panic!("missing {case}"));
                        assert!(
                            face.size.width > px(0.) && face.size.height > px(0.),
                            "{case}"
                        );
                        actions::exercise(t, v, link, &id, action, |t, v| {
                            matrix::guarded(
                                t,
                                v,
                                &row,
                                &id,
                                bars::OWN_BUTTON,
                                more.then_some(menu),
                                face,
                            )
                            .center()
                        });
                        println!("{case} | enabled | locked silent | pressed");
                        install(t, &empty());
                        assert!(painted(t, v, &row, &id).is_none(), "{case}");
                    }
                }
            }
        },
    );
}
