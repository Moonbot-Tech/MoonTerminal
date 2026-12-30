//! Reset uses a synthetic row marker. The live editor must still close an unchanged session.

use super::super::plan::{Effect, Plan};
use super::*;
use moon_core::config::presets::{Sections, sections::bars::derive};

/// Drive the same Reset and Done entry points for a catalogue item and a saved user copy.
fn verify_reset(t: &mut Terminal, own: bool) {
    t.choose(&PresetId::builtin("arbitrage"));
    if own {
        act(t, |s, w, c| open(s, Entry::Current, w, c));
        t.with_shell(|s, w, c| save_as(s, "Sample".into(), w, c));
        let state = load(t);
        assert_eq!(state.users.len(), 1);
        assert!(state.users[0].sections.contains_key("lite"));
        assert_eq!(state.active(GROUP, PresetMode::Manual), state.users[0].id);
    }
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    edit(t, EditOp::Add(BlockKind::Figures));
    t.with_shell(|s, _, c| {
        let e = s.editing.as_ref().expect("editor").read(c);
        assert!(e.record.draft.is_changed() && can_reset(e, s.backend.read(c)));
        assert!(e.record.draft.start().contains_key("lite"));
        assert!(!e.record.draft.start().contains_key("bars"));
    });
    act(t, reset);
    t.with_shell(|s, window, cx| {
        let editor = s.editing.as_ref().expect("reset keeps editing").read(cx);
        let b = s.backend.read(cx);
        let draft = &editor.record.draft;
        let changes = draft.sections();
        assert!(
            !draft.is_changed(),
            "reset changed {:?}, removed {:?}",
            changes.changed.keys(),
            changes.removed
        );
        assert!(!can_reset(editor, b), "reset still offered");
        let kept = b
            .presets
            .drafts
            .get(&draft.preset().id, editor.mode)
            .unwrap()
            .clone();
        let name = editor.name.clone();
        let plan = Plan::editor(s, kept, changes, name, None, window, cx).expect("Done");
        assert!(
            plan.effect == Effect::Close,
            "an unchanged preset must close without apply"
        );
    });
    t.with_shell(save);
    let journal = load(t);
    assert!(journal.drafts.is_empty());
    t.with_shell(|s, _, _| assert!(s.editing.is_none()));
    let memory = &journal.groups[GROUP].memory;
    assert!(memory.values().all(|fields| !fields.contains_key("bars")));
}

/// A compact shipped Lite payload is captured with all its defaults expanded.
#[test]
fn reset_closes_a_shipped_lite_preset_without_apply() {
    run(
        concat!(
            module_path!(),
            "::reset_closes_a_shipped_lite_preset_without_apply"
        ),
        |t| verify_reset(t, false),
    );
}

/// A user file should not be rewritten merely to insert the reset marker.
#[test]
fn reset_closes_an_owned_lite_preset_without_apply() {
    run(
        concat!(
            module_path!(),
            "::reset_closes_an_owned_lite_preset_without_apply"
        ),
        |t| verify_reset(t, true),
    );
}

/// The current adapter list consumes no row key. Both markers are inert until a glue owns them.
#[test]
fn applying_the_derive_marker_without_an_adapter_leaves_live_rows_alone() {
    run(
        concat!(
            module_path!(),
            "::applying_the_derive_marker_without_an_adapter_leaves_live_rows_alone"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                let rows = derive(&|_| false, 1, 4);
                b.presets.group_mut(GROUP).live_manual.bars = Some(rows.clone());
                b.presets.live_auto.bars = Some(rows);
            });
            let before = live(t);
            for (mode, key) in [
                (PresetMode::Manual, "bars"),
                (PresetMode::Auto, "auto_bars"),
            ] {
                t.with_shell(|s, window, cx| {
                    let id = s.backend.read(cx).presets.active(GROUP, mode);
                    let mut ctx = s.unmeasured_lease(mode, window, cx);
                    ctx.apply(
                        mode,
                        &id,
                        &Sections::from([(key.into(), json!("derive"))]),
                        false,
                    );
                });
                assert_eq!(live(t), before);
            }
        },
    );
}

/// The dock-only command publishes the current live records over its plan before cleanup.
#[test]
fn dock_reset_drops_the_removed_panel_from_memory_and_live_rows() {
    use crate::shell::presets::DockReset;
    use moon_core::config::presets::edit::bars::{BarOp, Source, apply};
    use moon_core::config::presets::sections::bars::controls::SELLS;
    run(
        concat!(
            module_path!(),
            "::dock_reset_drops_the_removed_panel_from_memory_and_live_rows"
        ),
        |t| {
            let id = PresetId::builtin("arbitrage");
            t.choose(&id);
            let wanted = derive(&|key| key == "header.clock", 3, 0);
            let mut rows = wanted.clone();
            let create = BarOp::CreatePanel {
                name: "Buttons".into(),
                source: Some(Source::Add(SELLS)),
            };
            apply(&mut rows, &create, 1).unwrap();
            t.backend.update(&mut t.cx, |b, _| {
                let memory = Sections::from([
                    ("bars".into(), json!(rows)),
                    (
                        "manual_dock".into(),
                        json!({"engine":"editor", "center":{"kind":"panel","name":"Buttons"}}),
                    ),
                ]);
                b.presets.remember(GROUP, &id, memory);
                b.presets.group_mut(GROUP).live_manual.bars = Some(rows);
            });
            assert_eq!(
                t.with_shell(|s, w, c| s.reset_preset_dock(w, c)),
                DockReset::Done
            );
            t.with_shell(|s, _, c| {
                let group = &s.backend.read(c).presets.groups[GROUP];
                assert_eq!(group.live_manual.bars.as_ref(), Some(&wanted));
                assert_eq!(group.memory[&id]["bars"], json!(wanted));
                assert!(!group.memory[&id].contains_key("manual_dock"));
            });
        },
    );
}
