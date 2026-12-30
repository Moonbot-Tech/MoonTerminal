//! A minimized window can stop painting before its next queued read is admitted.

use super::*;
use crate::panels::tile::{cache::Reads, tests::Minimized};
use gpui::{TestAppContext, WindowHandle};

/// One dock or library card tied to a real headless window and the same period as its peer.
fn show(app: &mut TestAppContext, face: Face) -> WindowHandle<Tab> {
    let window = app.open_window(size(px(520.), px(240.)), |_, _| Tab {
        face,
        visible: true,
    });
    let mut v = VisualTestContext::from_window(window.into(), app);
    draw(&mut v);
    draw(&mut v);
    window
}

/// The test platform deliberately has no native handle. Set the same OS status the queue checks.
fn minimize(app: &mut TestAppContext, window: WindowHandle<Tab>) {
    window
        .update(app, |_, w, c| {
            c.set_global(Minimized(w.window_handle().window_id()));
            w.minimize_window();
        })
        .unwrap();
}

/// Hold a backlog until the hosts have changed state, then count actual query entrances.
fn check(test: &str, peer: bool) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
            let tile = Tile {
                view: TileView::NumberAndLine,
                figure: Figure::Report {
                    metric: ReportMetric::Deals,
                    period: TilePeriod::Days7,
                },
                ..Default::default()
            };
            let key = backend.update(&mut app, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(1, 0, 0, 0, 0);
                ReportKey::resolve(
                    b,
                    "UNIT_01",
                    &tile.cores,
                    TilePeriod::Days7,
                    moon_core::util::time::now_unix_secs() as i64,
                )
                .unwrap()
            });
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let request = |cx: &mut gpui::App| {
                let seen = calls.clone();
                ReportRead::request_with(&key, cx, move |s| {
                    seen.lock().unwrap().push(s.daily);
                    Ok(measured(5, s.daily))
                })
            };
            app.update(|cx| cx.default_global::<Reads>().running = true);
            let entry = app.update(request);
            let weak = entry.downgrade();
            let mut face = Face {
                id: "paused".into(),
                backend,
                group: "UNIT_01".into(),
                tile,
                card: None,
            };
            let window = show(&mut app, face.clone());
            if peer {
                face.tile.view = TileView::Number;
                face.card = Some(150.);
                show(&mut app, face);
            }
            app.update(|_| drop(entry));
            app.run_until_parked();
            assert!(weak.upgrade().is_some(), "mounted tile must own its query");
            minimize(&mut app, window);
            // No frame and no timer tick separates minimization from admission.
            app.update(|cx| {
                cx.default_global::<Reads>().running = false;
                Reads::start(cx);
            });
            app.run_until_parked();
            assert_eq!(
                *calls.lock().unwrap(),
                if peer { vec![false] } else { vec![] }
            );
            app.executor().advance_clock(Duration::from_secs(8));
            app.run_until_parked();
            assert_eq!(weak.upgrade().is_some(), peer);
            let mut view = VisualTestContext::from_window(window.into(), &app);
            draw(&mut view);
            app.run_until_parked();
            assert_eq!(calls.lock().unwrap().len(), usize::from(peer));
            if !peer {
                app.update(|cx| {
                    assert!(
                        cx.default_global::<Reads>()
                            .entries
                            .iter()
                            .all(|e| e.upgrade().is_none())
                    );
                });
                let fresh = app.update(request);
                window
                    .update(&mut app, |_, w, c| {
                        c.remove_global::<Minimized>();
                        w.activate_window();
                    })
                    .unwrap();
                draw(&mut view);
                app.update(|_| drop(fresh));
                app.run_until_parked();
                assert_eq!(*calls.lock().unwrap(), [true]);
            }
            app.quit();
        });
    });
}

/// A stopped frame loop cannot keep a pending read or an invisible clock-driven retry alive.
#[test]
fn minimizing_releases_the_queued_query_until_restore() {
    check(
        concat!(
            module_path!(),
            "::minimizing_releases_the_queued_query_until_restore"
        ),
        false,
    );
}

/// A visible number still gets its period total without computing a minimized peer's line.
#[test]
fn only_visible_peers_determine_calendar_demand() {
    check(
        concat!(
            module_path!(),
            "::only_visible_peers_determine_calendar_demand"
        ),
        true,
    );
}
