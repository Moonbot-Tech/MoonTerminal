//! Separate explicit configuration snapshots from high-frequency backend notifications.
use super::*;
use crate::test_support::fixtures;

/// Flush actual GPUI effects between notifications so an observer cannot hide in a deferred batch.
#[test]
fn idle_notifications_do_not_collect_names() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::idle_notifications_do_not_collect_names"),
        || {
            fixtures::on_visual_stack(|| {
                let app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let count = |cx: &mut App| cx.global::<Session>().collections.get();
                app.update(|cx| {
                    remember_settings(backend.read(cx), cx);
                    assert!(!cx.has_global::<Session>());
                    drop(attach(&backend, cx));
                });
                let before = app.update(count);
                for name in ["CORE_A", "CORE_B"] {
                    app.update(|cx| {
                        backend.update(cx, |b, cx| {
                            b.config.servers[0].name = name.into();
                            cx.notify();
                        })
                    });
                    app.run_until_parked();
                }
                assert_eq!(app.update(count), before);
                app.update(|cx| {
                    backend.update(cx, |b, cx| {
                        remember_settings(b, cx);
                        b.config.servers[0].name = "CORE_C".into();
                        remember_settings(b, cx);
                    })
                });
                assert_eq!(app.update(count), before + 2);
                let reader = app.update(|cx| attach(&backend, cx));
                let values = reader.current().unwrap().unwrap();
                for name in ["CORE_B", "CORE_C"] {
                    assert!(
                        values
                            .historical_cores
                            .iter()
                            .any(|(_, value)| value == name)
                    );
                }
                app.run_until_parked();
                app.quit();
            });
        },
    );
}
