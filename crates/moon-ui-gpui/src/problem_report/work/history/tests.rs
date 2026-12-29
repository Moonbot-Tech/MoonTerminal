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
                let press = |cx: &mut App| {
                    let (known, keys) = known::collect(backend.read(cx));
                    let seed = Arc::new(known);
                    let reader = attach(&backend, (seed.clone(), keys), cx);
                    if cx.global::<Session>().collections.get() == 0 {
                        assert_eq!(Arc::strong_count(&seed), 2);
                    }
                    reader
                };
                let count = |cx: &mut App| cx.global::<Session>().collections.get();
                app.update(|cx| {
                    remember_settings(backend.read(cx), cx);
                    assert!(!cx.has_global::<Session>());
                    drop(press(cx));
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
                let reader = app.update(press);
                let values = reader.current().unwrap().unwrap();
                for name in ["CORE_B", "CORE_C"] {
                    assert!(
                        values
                            .historical_cores
                            .iter()
                            .any(|(_, value)| value == name)
                    );
                }
                // Two real edits with no intervening press must retain the transient name.
                app.update(|cx| {
                    for label in ["UNIT_01", "UNIT_02"] {
                        assert!(crate::panels::write_auto_figures(
                            &backend,
                            moon_core::config::ChartTabKind::Main,
                            cx,
                            |cfg| cfg.rows[0].name = label.into(),
                        ));
                    }
                });
                let changed = reader.current().unwrap().unwrap();
                for label in ["UNIT_01", "UNIT_02"] {
                    assert!(changed.panel_labels.iter().any(|value| value == label));
                }
                app.run_until_parked();
                app.quit();
            });
        },
    );
}
