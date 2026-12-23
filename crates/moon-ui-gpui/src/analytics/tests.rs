//! Regression coverage for `AnalyticsWorkspaceScope::pins_core_filter` — a plain data decision,
//! so it is tested directly rather than through a source-text scan.

use super::AnalyticsWorkspaceScope;

/// Mutation: collapsing `pins_core_filter` to an unconditional `true` would pin the core dropdown
/// on Auto's Overview row, silently overruling the user's own core filter and force-scoping every
/// read to the focused group.
#[test]
fn overview_leaves_the_core_filter_unpinned() {
    let scope = AnalyticsWorkspaceScope {
        selected_core: None,
        core_ids: vec![1, 2, 3],
        membership_shown: 3,
        membership_total: 3,
    };
    assert!(!scope.pins_core_filter());
}

/// Mutation: returning `false` for a populated `selected_core` would let Analytics reads escape
/// the concrete core selected on the Auto rail.
#[test]
fn a_concrete_core_still_pins_the_filter() {
    let scope = AnalyticsWorkspaceScope {
        selected_core: Some(7),
        core_ids: vec![7],
        membership_shown: 1,
        membership_total: 1,
    };
    assert!(scope.pins_core_filter());
}

/// The Analytics view cannot be built without a whole backend, so two of its wires are pinned as
/// text: the core list never bypasses the configured names, and Escape reaches the write dialog.
#[test]
fn the_core_list_and_the_write_dialog_stay_wired() {
    for (path, source) in [
        ("load.rs", include_str!("load.rs")),
        ("calendar/mod.rs", include_str!("calendar/mod.rs")),
        ("snapshots.rs", include_str!("snapshots.rs")),
        ("observe.rs", include_str!("observe.rs")),
    ] {
        assert!(source.contains(".set_stored_cores(cores"), "{path}");
        assert!(!source.contains("this.cores = cores;"), "{path}");
    }
    let render = include_str!("render.rs");
    let released = render.find("self.release_undrawn_dialog_focus(window, cx);");
    let restored = render.find("restore_root_focus(&self.focus, window, cx);");
    assert!(released.is_some() && released < restored);
    assert!(include_str!("render.rs").contains(
        ".on_key_down(cx.listener(|this, event, _, cx| this.save_dialog_key(event, cx)))"
    ));
}
