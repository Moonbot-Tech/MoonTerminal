//! The cut tool's drag on real charts: a docked one and one in a window of its own.

use gpui::{Modifiers, MouseButton, Pixels, Point};

use super::*;

impl Stand {
    /// Whether the cut tool is in hand.
    fn cut_in_hand(&self) -> bool {
        (self.visual).read(|cx| self.backend.read(cx).cut_armed())
    }

    /// The middle of the chart's plot.
    fn plot_spot(&self, chart: &Entity<ChartPanel>) -> Point<Pixels> {
        (self.visual).read(|cx| chart.read(cx).plot_center())
    }

    fn take_cut(&mut self) {
        self.visual.update(|_, cx| {
            self.backend.update(cx, |b, cx| {
                b.toggle_cut();
                cx.notify();
            });
        });
        self.draw();
    }

    /// The chart under the pointer.
    fn chart(&self) -> Entity<ChartPanel> {
        self.visual.read(|cx| {
            let chart = self.backend.read(cx).hovered_chart.clone();
            chart.and_then(|chart| chart.upgrade()).expect("a chart")
        })
    }

    /// The length of the band a chart shows, milliseconds.
    fn band_ms(&self, chart: &Entity<ChartPanel>) -> Option<f64> {
        (self.visual).read(|cx| chart.read(cx).cut_band_ms())
    }

    /// Press where the pointer rests and move so far, the button down.
    fn drag(&mut self, from: Point<Pixels>, dx: f32) -> Point<Pixels> {
        let to = point(from.x + px(dx), from.y);
        let button = MouseButton::Left;
        (self.visual).simulate_mouse_down(from, button, Modifiers::none());
        for part in [0.5, 1.0] {
            let at = point(from.x + px(dx * part), from.y);
            (self.visual).simulate_mouse_move(at, Some(button), Modifiers::none());
        }
        self.visual.run_until_parked();
        to
    }

    fn release(&mut self, at: Point<Pixels>) {
        (self.visual).simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.draw();
    }

    fn asks(&mut self) -> bool {
        self.visual.debug_bounds("chart-cut-card").is_some()
    }
}

/// A drag marks time and asks about it, wherever the chart stands; closing the question takes the
/// mark away and the next drag moves the chart again. A click with the tool marks nothing.
///
/// Mutation: ask for the tool after the figures and the order gestures, or leave the band to its
/// last mouse move, and the mark is lost to the pan or outlives its question.
#[test]
fn a_drag_with_the_cut_tool_asks_about_what_it_marked() {
    with_cores(
        concat!(
            module_path!(),
            "::a_drag_with_the_cut_tool_asks_about_what_it_marked"
        ),
        |app, backend| {
            let (detached, _) = Stand::detached(app, backend.clone(), &[FIRST]);
            let mut stands = vec![(detached, FIRST), (Stand::group(app, backend), MAIN)];
            for (stand, coin) in &mut stands {
                stand.point_at(*coin);
                let chart = stand.chart();
                let from = stand.plot_spot(&chart);
                let to = stand.drag(from, 60.0);
                assert_eq!(stand.band_ms(&chart), None, "no tool, no mark");
                stand.release(to);

                stand.take_cut();
                (stand.visual).simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
                stand.release(from);
                assert!(stand.cut_in_hand() && !stand.asks(), "a click is no mark");

                let to = stand.drag(from, -60.0);
                assert!(stand.band_ms(&chart).is_some_and(|ms| ms > 0.0));
                stand.release(to);
                assert!(stand.asks(), "the mark is asked about");
                assert!(!stand.cut_in_hand(), "one mark, one tool");
                assert!(stand.band_ms(&chart).is_some(), "the band waits");

                (stand.visual).update(|window, cx| {
                    use moon_ui::MoonWindowExt as _;
                    window.close_dialog(cx);
                });
                stand.draw();
                assert!(!stand.asks());
                assert_eq!(stand.band_ms(&chart), None, "the band goes with it");
            }
            for (stand, _) in stands {
                stand.close();
            }
        },
    );
}

/// Marking wakes nothing: the band is the engine's own, and a repaint of the chart is a repaint of
/// its whole window. Let go of beyond the chart's edge, the mark is made up to it.
///
/// Mutation: notify from the move, or take the release over the chart alone, and a mark drawn to the
/// edge of the picture waits for the pointer to come back.
#[test]
fn marking_wakes_no_view_and_ends_outside_the_chart_too() {
    with_cores(
        concat!(
            module_path!(),
            "::marking_wakes_no_view_and_ends_outside_the_chart_too"
        ),
        |app, backend| {
            let (mut stand, _) = Stand::detached(app, backend.clone(), &[FIRST]);
            stand.point_at(FIRST);
            let chart = stand.chart();
            let from = stand.plot_spot(&chart);
            stand.take_cut();
            let left = Some(MouseButton::Left);
            stand.drag(from, -20.0);
            let woken = Rc::new(Cell::new(0));
            stand.visual.update(|_, cx| {
                let (of_chart, of_all) = (woken.clone(), woken.clone());
                cx.observe(&chart, move |_, _| of_chart.set(of_chart.get() + 1))
                    .detach();
                cx.observe(&backend, move |_, _| of_all.set(of_all.get() + 1))
                    .detach();
            });
            let before = stand.band_ms(&chart).expect("a band");
            for step in 1..=30 {
                let at = point(from.x - px(20.0 + step as f32), from.y);
                (stand.visual).simulate_mouse_move(at, left, Modifiers::none());
            }
            stand.visual.run_until_parked();
            assert_eq!(woken.get(), 0, "a move of the mark woke a view");
            assert!(stand.band_ms(&chart).is_some_and(|ms| ms > before));

            stand.release(point(from.x - px(5_000.0), from.y));
            assert!(stand.asks(), "let go of outside, and not asked about");
            stand.close();
        },
    );
}

/// Escape in the middle of a mark forgets it, and the release that follows asks nothing.
#[test]
fn escape_drops_a_half_made_mark() {
    with_cores(
        concat!(module_path!(), "::escape_drops_a_half_made_mark"),
        |app, backend| {
            let (mut stand, _) = Stand::detached(app, backend, &[FIRST]);
            stand.point_at(FIRST);
            let chart = stand.chart();
            let from = stand.plot_spot(&chart);
            stand.take_cut();
            let to = stand.drag(from, -60.0);
            assert!(stand.band_ms(&chart).is_some());
            stand.visual.simulate_keystrokes("escape");
            stand.visual.run_until_parked();
            assert!(!stand.cut_in_hand());
            assert_eq!(stand.band_ms(&chart), None);
            stand.release(to);
            assert!(!stand.asks());
            stand.close();
        },
    );
}
