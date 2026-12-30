//! A stale year total must say why it stayed on screen across a new request.

use gpui::{Modifiers, VisualTestContext, Window, div, prelude::*, px, size};
use moon_core::config::presets::library::{Figure, ReportMetric, Tile, TileView};

use super::super::super::Face;
use super::*;

mod visibility;

/// A covered tab drops the entire keyed reader and its tooltip.
struct Tab {
    face: Face,
    visible: bool,
}

impl Render for Tab {
    /// Keep the host alive while the tile is hidden.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            // The tooltip's hover target is the entire tile. Leave room to really exit it.
            .p(px(8.))
            .when(self.visible, |d| d.child(self.face.clone()))
    }
}

/// Read the same value and detail text as the tile's visible rows through its open tooltip.
fn draw(v: &mut VisualTestContext) {
    v.update(|w, c| {
        w.refresh();
        let _ = w.draw(c);
    });
}

/// A line demand returns two measured days, so the plot must appear at completion.
fn measured(orders: i64, daily: bool) -> Series {
    let point = |n| {
        let mut totals = db::ReportTotals::default();
        totals.quotes.orders = n;
        Point {
            totals,
            outcomes: Default::default(),
        }
    };
    Series {
        total: point(orders),
        days: if daily {
            vec![point(2), point(orders - 2)]
        } else {
            Vec::new()
        },
    }
}

/// Each case starts with a successful number-only read and a real unexpired pause.
#[derive(Clone, Copy)]
enum Change {
    Writer,
    Line,
    Reopen,
}

/// Drive the same plot, tooltip and cached query for a commit, a view change or a new mount.
fn pending(test: &str, change: Change) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _en = crate::test_locale::force("en");
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
            let tile = Tile {
                view: TileView::Number,
                figure: Figure::Report {
                    metric: ReportMetric::Deals,
                    period: TilePeriod::Days365,
                },
                ..Default::default()
            };
            let mut key = backend.update(&mut app, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(1, 0, 0, 0, 0);
                ReportKey::resolve(
                    b,
                    "UNIT_01",
                    &tile.cores,
                    TilePeriod::Days365,
                    moon_core::util::time::now_unix_secs() as i64,
                )
                .unwrap()
            });
            let entry =
                app.update(|cx| ReportRead::request_with(&key, cx, |s| Ok(measured(7, s.daily))));
            app.run_until_parked();
            let window = app.open_window(size(px(520.), px(240.)), |_, _| Tab {
                face: Face {
                    id: "history".into(),
                    backend,
                    group: "UNIT_01".into(),
                    tile,
                    card: None,
                },
                visible: true,
            });
            let mut v = VisualTestContext::from_window(window.into(), &app);
            draw(&mut v);
            let weak = entry.downgrade();
            drop(entry);
            match change {
                Change::Writer => {
                    key.observed_at = std::time::Instant::now();
                    key.generations.reports += 1;
                    app.update(|cx| {
                        drop(ReportRead::request_with(&key, cx, |s| {
                            Ok(measured(8, s.daily))
                        }))
                    });
                }
                Change::Line => {
                    window
                        .update(&mut app, |tab, _, cx| {
                            tab.face.tile.view = TileView::NumberAndLine;
                            cx.notify();
                        })
                        .unwrap();
                }
                Change::Reopen => {
                    for visible in [false, true] {
                        window
                            .update(&mut app, |tab, _, cx| {
                                tab.visible = visible;
                                cx.notify();
                            })
                            .unwrap();
                        draw(&mut v);
                        app.run_until_parked();
                        assert!(weak.upgrade().is_none());
                    }
                }
            }
            draw(&mut v);
            let at = v.debug_bounds("tile-value").unwrap().center();
            v.simulate_mouse_move(at, None, Modifiers::none());
            draw(&mut v);
            let hover = Duration::from_millis(900);
            app.executor().advance_clock(hover);
            draw(&mut v);
            let updating = "value-tooltip:Trades · 7 · updating · All cores · 365 days";
            let plain = "value-tooltip:Trades · 7 · All cores · 365 days";
            assert!(v.debug_bounds(plain).is_some());
            assert!(v.debug_bounds(updating).is_none());
            assert!(v.debug_bounds("tile-plot").is_none());
            if matches!(change, Change::Reopen) {
                // Hold admission, without running a real query. Do not show the badge at
                // the five-second boundary. The shared tile clock should reveal it later.
                let current = app.update(|cx| {
                    let reads = cx.default_global::<super::super::Reads>();
                    reads.running = true;
                    reads
                        .entries
                        .iter()
                        .find_map(|e| e.upgrade())
                        .expect("visible reader")
                });
                app.executor().advance_clock(Duration::from_secs(5) - hover);
                app.run_until_parked();
                draw(&mut v);
                assert!(v.debug_bounds(plain).is_some());
                assert!(v.debug_bounds(updating).is_none());
                app.update(|cx| {
                    let read = current.read(cx);
                    assert!(read.refreshing());
                    assert!(!read.delayed(cx.background_executor().now()));
                });
                v.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, Modifiers::none());
                draw(&mut v);
                app.executor().advance_clock(Duration::from_secs(1));
                app.run_until_parked();
                draw(&mut v);
                app.update(|cx| {
                    let read = current.read(cx);
                    assert!(read.refreshing());
                    assert!(read.delayed(cx.background_executor().now()));
                });
                assert!(v.debug_bounds(plain).is_none());
                v.simulate_mouse_move(at, None, Modifiers::none());
                draw(&mut v);
                app.executor().advance_clock(hover);
                draw(&mut v);
                assert!(
                    v.debug_bounds(updating).is_some(),
                    "overdue detail, old tooltip: {:?}",
                    v.debug_bounds(plain)
                );
            } else {
                // Reach the five-second read boundary before GPUI auto-hides the tooltip.
                app.executor().advance_clock(Duration::from_secs(5) - hover);
                app.run_until_parked();
                draw(&mut v);
                assert!(v.debug_bounds(updating).is_none());
                let settled = if matches!(change, Change::Line) {
                    "value-tooltip:Trades · 7 · All cores · 365 days"
                } else {
                    "value-tooltip:Trades · 8 · All cores · 365 days"
                };
                assert!(v.debug_bounds(settled).is_some());
                assert_eq!(
                    v.debug_bounds("tile-plot").is_some(),
                    matches!(change, Change::Line)
                );
            }
            app.quit();
        });
    });
}

/// Routine commits can arrive at every tick without moving the caption back and forth.
#[test]
fn a_regular_commit_keeps_the_detail_stable_until_the_refresh_completes() {
    pending(
        concat!(
            module_path!(),
            "::a_regular_commit_keeps_the_detail_stable_until_the_refresh_completes"
        ),
        Change::Writer,
    );
}

/// The additional days are also a pending read, even without another writer generation.
#[test]
fn switching_to_a_line_keeps_the_caption_until_daily_data_arrives() {
    pending(
        concat!(
            module_path!(),
            "::switching_to_a_line_keeps_the_caption_until_daily_data_arrives"
        ),
        Change::Line,
    );
}

/// Reopening a cached period retains its number and explains a prolonged wait.
#[test]
fn a_returning_tab_marks_its_last_total_only_after_an_extended_wait() {
    pending(
        concat!(
            module_path!(),
            "::a_returning_tab_marks_its_last_total_only_after_an_extended_wait"
        ),
        Change::Reopen,
    );
}
