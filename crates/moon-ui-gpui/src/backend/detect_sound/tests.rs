//! Detect-player repeat: figure alerts honour the Alerts panel, ordinary detects stay at one.

use super::detect_sound_plays;

/// Mutation: play a figure alert once regardless of the panel, or apply the panel to an ordinary
/// detect. The first restores the "repeat does nothing" bug; the second would stutter every
/// `SoundAlert=Yes` detect when the user raised the figure-alert control.
#[test]
fn figure_alerts_use_the_panel_repeat_and_ordinary_detects_play_once() {
    assert_eq!(detect_sound_plays(true, 0), 0);
    assert_eq!(detect_sound_plays(true, 2), 2);
    assert_eq!(detect_sound_plays(true, 20), 20);
    assert_eq!(detect_sound_plays(false, 0), 1);
    assert_eq!(detect_sound_plays(false, 4), 1);
}

#[test]
fn same_revision_after_reactivation_advances_the_sound_cursor() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::same_revision_after_reactivation_advances_the_sound_cursor"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        use moon_core::feed::FeedMsg;
                        *b.session.store_mut() = fixtures::core_store(1, 0, 0, 0, 1);
                        b.play_detect_sounds();
                        assert_eq!(b.last_detect_seq[&1], 1);
                        let store = b.session.store_mut();
                        let data = store.core(1).unwrap();
                        let rev = data.detects_rev;
                        let silent = (*data.detects[0]).clone();
                        assert!(silent.sound_name.is_none() && !silent.is_alert);
                        store.remove(1);
                        store.ensure(1);
                        let data = store.core_mut(1).unwrap();
                        data.apply(FeedMsg::Detects(vec![silent]));
                        assert_eq!(data.detects_rev, rev);
                        b.play_detect_sounds();
                        assert_eq!(b.last_detect_seq[&1], 2);
                        b.play_detect_sounds();
                        assert_eq!(b.last_detect_seq[&1], 2);
                    })
                });
            });
        },
    );
}
