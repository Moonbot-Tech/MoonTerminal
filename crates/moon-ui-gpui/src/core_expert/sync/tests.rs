//! The exact-core reveal leaves another core's staged edits alone.

use super::{ExpertReveal, expert_reveal_decision};

/// A clean window may show the coin. A window already on that core may too, even with edits.
/// Staged edits for a different core stay put.
#[test]
fn expert_reveal_decision_keeps_a_dirty_other_core() {
    assert_eq!(expert_reveal_decision(true, false), ExpertReveal::Show);
    assert_eq!(expert_reveal_decision(true, true), ExpertReveal::Show);
    assert_eq!(expert_reveal_decision(false, true), ExpertReveal::Show);
    assert_eq!(
        expert_reveal_decision(false, false),
        ExpertReveal::DirtyOtherCore
    );
}

#[test]
fn dirty_expert_keeps_its_draft_and_shows_one_warning() {
    use crate::test_support::fixtures;
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::dirty_expert_keeps_its_draft_and_shows_one_warning"
        ),
        2,
        |backend, cx| {
            use crate::core_expert::open_core_expert_on;
            use moon_core_settings::{SharedConfig, core_config_from_proto};
            open_core_expert_on(backend.clone(), None, None, 1, "XONE".into(), cx);
            let view = backend
                .read(cx)
                .core_expert_view
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap();
            let handle = backend.read(cx).core_expert_window.unwrap();
            view.update(cx, |view, _| {
                view.anchor = Some(1);
                let page = core_config_from_proto(&SharedConfig::default());
                view.changes.seed(&page);
                view.changes.stage(0, &page);
                assert!(!view.changes.is_empty());
            });
            open_core_expert_on(backend.clone(), None, None, 2, "XTWO".into(), cx);
            assert_eq!(view.read(cx).anchor, Some(1));
            assert!(!view.read(cx).changes.is_empty());
            assert_eq!(
                handle
                    .update(cx, |root, _, cx| root.notification_count(cx))
                    .unwrap(),
                1
            );
            open_core_expert_on(backend, None, None, 1, "XTHREE".into(), cx);
            assert_eq!(view.read(cx).bl_highlight.as_ref().unwrap().coin, "XTHREE");
            assert_eq!(
                handle
                    .update(cx, |root, _, cx| root.notification_count(cx))
                    .unwrap(),
                1
            );
        },
    );
}
