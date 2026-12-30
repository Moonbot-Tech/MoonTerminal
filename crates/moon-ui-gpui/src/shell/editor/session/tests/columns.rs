//! Compare the actual controls in the scene, the installed panels and a fresh process.
use super::*;
use crate::{
    panels::{OrdersPanel, ReportPanel, instance::live},
    shell::editor::preview::Previews,
};
use moon_core::config::presets::{Sections, user};

const NAMES: [&str; 4] = ["Orders", "Orders~copy", "Report", "Report~copy"];

/// Give each table two independent, recognizable column sets.
fn columns(original: bool) -> Value {
    if original {
        json!({
            "orders":{"order":["size","core"],"visible":["size"]},
            "report":{"order":["coin","buydate"],"visible":["coin"]}
        })
    } else {
        json!({
            "orders":{"order":["core","size"],"visible":["core"]},
            "report":{"order":["buydate","coin"],"visible":["buydate"]}
        })
    }
}

/// File-backed definitions use the same dock so a switch also exercises retained panels.
fn install(t: &mut Terminal, original: bool) -> PresetId {
    install_columns(t, original, columns(original))
}

/// A drag needs two visible headers. The lifecycle cases keep their single-column views.
fn install_columns(t: &mut Terminal, original: bool, lists: Value) -> PresetId {
    let sections = Sections::from([
        ("manual_dock".into(), json!(copies::row(&NAMES))),
        ("blocks".into(), json!(BlocksSection::default())),
        ("columns".into(), lists),
    ]);
    let preset = user::snapshot(
        if original { "First" } else { "Second" },
        PresetMode::Manual,
        sections,
    )
    .unwrap();
    t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), preset, &[], false)
            .unwrap()
    })
}

/// Check both rendered keys and the actual MoonUI order, never the serialized block.
fn check(t: &mut Terminal, stage: &str, original: bool, partial: bool) {
    t.with_shell(|s, w, c| {
        let scene = s.editing.as_ref().map(|editor| {
            let mut p = Previews::new(s, c);
            p.sync(editor, w, c);
            p
        });
        for name in NAMES {
            let panel = match &scene {
                Some(scene) => scene.view(name),
                None => live::view(s.dock.entity_id(), name, c),
            }
            .unwrap_or_else(|| panic!("{stage} missing {name}"));
            let (table, keys, expected) = if name.starts_with("Orders") {
                let entity = panel.downcast::<OrdersPanel>().ok().unwrap();
                let p = entity.read(c);
                (
                    p.table_state(),
                    p.painted_keys(),
                    if original { "size" } else { "core" },
                )
            } else {
                let entity = panel.downcast::<ReportPanel>().ok().unwrap();
                let p = entity.read(c);
                (
                    p.table_state(),
                    p.painted_keys(),
                    if original { "coin" } else { "buydate" },
                )
            };
            let other = if name.starts_with("Orders") {
                "core"
            } else {
                "buydate"
            };
            let copy = name.ends_with("~copy");
            let visible = if partial && copy { other } else { expected };
            let order = if partial && !copy { other } else { expected };
            assert_eq!(keys, [visible], "{stage} {name} visible");
            assert_eq!(
                table.read(c).column_order.first().map(|k| k.as_ref()),
                Some(order),
                "{stage} {name} order"
            );
        }
    });
}

/// Start from an opposing layout, then exercise a real save, switch and startup.
fn lifecycle(t: &mut Terminal, filters: bool, restore: bool, partial: bool) {
    let first = install(t, true);
    let other = install(t, false);
    t.choose(&other);
    t.choose(&first);
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    if restore {
        let mut next = t.with_shell(|s, _, c| {
            s.editing
                .as_ref()
                .unwrap()
                .read(c)
                .record
                .draft
                .start()
                .clone()
        });
        next.insert("columns".into(), columns(false));
        edit(t, EditOp::Replace(next));
        check(t, "changed", false, false);
        act(t, reset);
    }
    if filters || partial {
        for name in NAMES {
            let mut table = json!({"cores":"all","filter_row":false});
            if partial {
                let key = if name.starts_with("Orders") {
                    "core"
                } else {
                    "buydate"
                };
                table["columns"] = if name.ends_with("~copy") {
                    json!({"order":[],"visible":[key]})
                } else {
                    json!({"order":[key],"visible":[]})
                };
            }
            let settings = if name.starts_with("Orders") {
                table["kind"] = json!("table");
                table
            } else {
                json!({"kind":"report","table":table})
            };
            let entry = serde_json::from_value(json!({"settings":settings})).unwrap();
            edit(
                t,
                EditOp::SetBlock {
                    name: name.into(),
                    entry: Box::new(entry),
                },
            );
        }
    }
    check(t, "scene", true, partial);
    t.with_shell(save);
    assert!(load(t).drafts.is_empty());
    check(t, "done", true, partial);
    t.choose(&other);
    check(t, "away", false, false);
    t.choose(&first);
    check(t, "back", true, partial);
    drain(t);
    copies::profile::save(t);
    check(
        &mut copies::profile::restart(SIZE),
        "restart",
        true,
        partial,
    );
}

/// A header drag updates an attached follower before the next switch, without making it an owner.
/// After the copy takes its own order, a second drag of the first table leaves it untouched.
fn header_drag(t: &mut Terminal, orders: bool) {
    let id = install_columns(
        t,
        true,
        json!({
            "orders": {"order":["size","core"],"visible":["size","core"]},
            "report": {"order":["coin","buydate"],"visible":["coin","buydate"]}
        }),
    );
    t.choose(&id);
    let (first, copy, a, b) = if orders {
        ("Orders", "Orders~copy", "size", "core")
    } else {
        ("Report", "Report~copy", "coin", "buydate")
    };
    let [base, follower] = t.with_shell(|s, _, c| {
        [first, copy].map(|name| {
            let panel = live::view(s.dock.entity_id(), name, c).expect("docked table");
            if orders {
                let entity = panel.downcast::<OrdersPanel>().ok().unwrap();
                let p = entity.read(c);
                let visible = p.painted_keys();
                assert!(
                    visible.contains(&a) && visible.contains(&b),
                    "{name}: {visible:?}"
                );
                p.table_state()
            } else {
                let entity = panel.downcast::<ReportPanel>().ok().unwrap();
                let p = entity.read(c);
                let visible = p.painted_keys();
                assert!(
                    visible.contains(&a) && visible.contains(&b),
                    "{name}: {visible:?}"
                );
                p.table_state()
            }
        })
    });
    let head = |t: &Terminal| {
        follower.read_with(&t.cx, |s, _| s.column_order.first().unwrap().to_string())
    };
    assert_eq!(head(t), a);
    let drag = |t: &mut Terminal,
                state: &gpui::Entity<moon_ui::MoonDataTableState>,
                from: &'static str,
                before: &'static str| {
        state.update(&mut t.cx, |table, c| {
            assert!(table.move_column_before(
                &from.into(),
                &before.into(),
                [a, b].into_iter().map(Into::into)
            ));
            c.notify();
        });
        t.settle();
    };
    drag(t, &base, b, a);
    assert_eq!(head(t), b);
    t.backend
        .read_with(&t.cx, |b, _| assert!(b.block(GROUP, copy).is_none()));
    drag(t, &follower, a, b);
    assert_eq!(head(t), a);
    t.backend
        .read_with(&t.cx, |b, _| assert!(b.block(GROUP, copy).is_some()));
    drag(t, &base, a, b);
    drag(t, &base, b, a);
    assert_eq!(head(t), a);
}

/// The Orders observer must broadcast dock drags as well as preset installations.
#[test]
fn orders_header_drag_reaches_copy() {
    run(
        concat!(module_path!(), "::orders_header_drag_reaches_copy"),
        |t| header_drag(t, true),
    );
}

/// Report reads its new group order only after persistence has accepted the drag.
#[test]
fn report_header_drag_reaches_copy() {
    run(
        concat!(module_path!(), "::report_header_drag_reaches_copy"),
        |t| header_drag(t, false),
    );
}

/// A separate window can be the last reader of the preset's shared table columns.
#[test]
fn detached_tables_keep_shared_columns_when_the_docked_tables_have_their_own() {
    run(
        concat!(
            module_path!(),
            "::detached_tables_keep_shared_columns_when_the_docked_tables_have_their_own"
        ),
        |t| {
            let preset = install(t, true);
            t.choose(&preset);
            for name in ["Orders~copy", "Report~copy"] {
                act(t, |s, _, c| s.defer_detach_panel(name.into(), false, c));
                assert!(
                    t.backend
                        .read_with(&t.cx, |b, _| b.is_detached(GROUP, name))
                );
            }
            let snapshot = |t: &mut Terminal| {
                act(t, |s, w, c| {
                    s.preset_snapshot(w, c).unwrap()["columns"].clone()
                })
            };
            let inherited = snapshot(t);
            assert_eq!(inherited["orders"]["visible"], json!(["size"]));
            assert_eq!(inherited["report"]["visible"], json!(["coin"]));
            t.backend.update(&mut t.cx,|b,c| {
            for (name, settings) in [
                ("Orders",json!({"kind":"table","cores":"all","columns":columns(false)["orders"]})),
                ("Report",json!({"kind":"report","table":{"cores":"all","columns":columns(false)["report"]}})),
            ] {
                b.edit_block(GROUP,name,|entry| entry.settings = Some(serde_json::from_value(settings).unwrap()),c);
            }
        });
            t.settle();
            let captured = snapshot(t);
            for key in ["orders", "report"] {
                assert_eq!(captured[key]["visible"], inherited[key]["visible"]);
                assert_eq!(captured[key]["order"], inherited[key]["order"]);
            }
        },
    );
}

/// A first block with a private order still needs shared visibility, and its copy the reverse.
#[test]
fn complementary_column_overrides() {
    run(
        concat!(module_path!(), "::complementary_column_overrides"),
        |t| lifecycle(t, false, false, true),
    );
}

/// Unconfigured copies track the same preset as the first block.
#[test]
fn shared_columns() {
    run(concat!(module_path!(), "::shared_columns"), |t| {
        lifecycle(t, false, false, false)
    });
}

/// A filter choice does not take ownership of either list.
#[test]
fn filter_only_columns() {
    run(concat!(module_path!(), "::filter_only_columns"), |t| {
        lifecycle(t, true, false, false)
    });
}

/// Reset is observable in the preview and remains effective on disk.
#[test]
fn reset_columns() {
    run(concat!(module_path!(), "::reset_columns"), |t| {
        lifecycle(t, false, true, false)
    });
}
