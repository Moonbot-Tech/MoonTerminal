//! A shared AUTO entry is copied to the editing window only.

use super::*;
use crate::test_support::fixtures;

/// Clearing an inherited label must survive a fresh read of the saved journal.
#[test]
fn clearing_the_only_shared_field_survives_reload() {
    use moon_core::config::presets::{LoadResult, PresetState};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::clearing_the_only_shared_field_survives_reload"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |b, cx| {
                    b.presets_writable = true;
                    let name = "Orders~copy";
                    for group in ["A", "B"] {
                        b.layout
                            .workspace_mode_by_group
                            .insert(group.into(), WorkspaceMode::AutoTrading);
                    }
                    b.presets.live_auto.blocks.entries.insert(
                        name.into(),
                        BlockEntry {
                            label: Some("Shared".into()),
                            ..Default::default()
                        },
                    );
                    b.edit_block("A", name, |e| e.label = None, cx);
                    assert_eq!(b.block("A", name), Some(&BlockEntry::default()));
                    assert_eq!(
                        b.block("B", name).and_then(|e| e.label.as_deref()),
                        Some("Shared")
                    );
                    assert!(b.presets.save());
                    let LoadResult::Loaded(saved) = PresetState::load() else {
                        panic!("saved journal")
                    };
                    b.presets = *saved;
                    assert_eq!(b.block("A", name), Some(&BlockEntry::default()));
                    assert_eq!(
                        b.block("B", name).and_then(|e| e.label.as_deref()),
                        Some("Shared")
                    );
                    b.presets.live_auto.blocks.entries.remove(name);
                    b.edit_block("A", name, |e| e.label = None, cx);
                    assert!(b.block("A", name).is_none());
                });
            });
        },
    );
}

/// Restoring a shared value must let subsequent profile edits reach the window.
#[test]
fn restoring_shared_value_resumes_inheritance() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::restoring_shared_value_resumes_inheritance"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |b, cx| {
                    b.presets_writable = true;
                    b.layout
                        .workspace_mode_by_group
                        .insert("A".into(), WorkspaceMode::AutoTrading);
                    b.presets.live_auto.blocks.entries.insert(
                        "Orders".into(),
                        BlockEntry {
                            header: Some(false),
                            ..Default::default()
                        },
                    );
                    b.edit_block("A", "Orders", |e| e.header = Some(true), cx);
                    b.edit_block("A", "Orders", |e| e.header = Some(false), cx);
                    b.presets.live_auto.blocks.entries.clear();
                    assert!(b.block("A", "Orders").is_none());
                });
            });
        },
    );
}

/// Keep the two mode records independent even when an instance has the same name.
#[test]
fn edit_inherits_shared_choices_without_mutating_siblings() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::edit_inherits_shared_choices_without_mutating_siblings"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |b, cx| {
                    b.presets_writable = true;
                    for group in ["A", "B"] {
                        b.layout
                            .workspace_mode_by_group
                            .insert(group.into(), WorkspaceMode::AutoTrading);
                    }
                    let name = "Orders~copy";
                    b.presets.live_auto.blocks.entries.insert(
                        name.into(),
                        BlockEntry {
                            header: Some(false),
                            label: Some("Shared".into()),
                            ..Default::default()
                        },
                    );
                    b.edit_block("A", name, |e| e.header = Some(true), cx);
                    assert!(b.presets_dirty);
                    assert_eq!(
                        b.block("A", name).and_then(|e| e.label.as_deref()),
                        Some("Shared")
                    );
                    assert_eq!(b.block("B", name).and_then(|e| e.header), Some(false));
                    b.layout
                        .workspace_mode_by_group
                        .insert("A".into(), WorkspaceMode::Classic);
                    assert!(b.block("A", name).is_none());
                    b.layout
                        .workspace_mode_by_group
                        .insert("A".into(), WorkspaceMode::AutoTrading);
                    assert_eq!(b.block("A", name).and_then(|e| e.header), Some(true));
                });
            });
        },
    );
}
