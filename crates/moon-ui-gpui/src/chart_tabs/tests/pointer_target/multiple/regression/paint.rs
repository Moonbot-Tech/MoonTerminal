//! Measure redraws at the same cached boundary the dock gives each strip.

use super::*;

/// A cached child counts actual render calls independently of its sibling.
struct Counted(Entity<ChartTabs>, Rc<Cell<usize>>);

impl gpui::Render for Counted {
    /// Keep the chart uncached inside the counted boundary.
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        self.1.set(self.1.get() + 1);
        self.0.clone()
    }
}

/// The dock caches each panel separately.
struct Split([Entity<Counted>; 2]);

impl gpui::Render for Split {
    /// Neither clean panel needs to render when the root alone draws.
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        moon_ui::h_flex()
            .size_full()
            .children(self.0.iter().map(|view| {
                gpui::div().flex_1().h_full().min_w_0().child(
                    gpui::AnyView::from(view.clone())
                        .cached(gpui::StyleRefinement::default().size_full()),
                )
            }))
    }
}

/// A targeted key repaints its own strip. Losing a second visible pane must also clear the first strip's accent.
#[test]
fn isolated_request_and_accent_refresh() {
    with_cores(
        concat!(module_path!(), "::isolated_request_and_accent_refresh"),
        |app, backend| {
            let counts = [Rc::new(Cell::new(0)), Rc::new(Cell::new(0))];
            let window = app.open_window(size(px(1800.), px(900.)), |w, c| {
                let pair = [(BARE, FIRST), (COPY, SECOND)].map(|(name, coin)| {
                    let t = build(&backend, name, Some(key(coin)), w, c);
                    let count = counts[usize::from(name == COPY)].clone();
                    c.new(|_| Counted(t, count))
                });
                backend.update(c, |b, c| {
                    b.sync_chart_hosts(GROUP, &[BARE.into(), COPY.into()], &[], c)
                });
                let split = c.new(|_| Split(pair));
                moon_ui::Root::new(split, w, c)
            });
            let mut visual = VisualTestContext::from_window(window.into(), app);
            visual.update(|w, c| {
                backend.update(c, |b, _| {
                    b.group_windows.insert(
                        GROUP.into(),
                        w.window_handle().downcast::<moon_ui::Root>().unwrap(),
                    );
                })
            });
            let draw = |visual: &mut VisualTestContext| {
                visual.run_until_parked();
                visual.update(|w, c| w.draw(c).clear());
            };
            draw(&mut visual);
            draw(&mut visual);
            let before = [counts[0].get(), counts[1].get()];
            visual.update(|_, c| {
                backend.update(c, |b, c| {
                    b.super_zoom_group = Some(GROUP.into());
                    b.super_zoom_host = COPY.into();
                    b.super_zoom_rev += 1;
                    c.notify();
                })
            });
            draw(&mut visual);
            assert!(counts[1].get() > before[1]);
            assert_eq!(counts[0].get(), before[0]);
            visual.update(|_, c| {
                backend.update(c, |b, _| {
                    let h = b.preset_charts.get_mut(GROUP).unwrap();
                    h.rested = Some(h.by_name[BARE].panes[0].clone());
                })
            });
            visual.update(|w, _| w.refresh());
            draw(&mut visual);
            let before = counts[0].get();
            visual.update(|w, c| {
                let second = backend.read(c).preset_charts[GROUP].named(COPY).unwrap();
                second.update(c, |t, c| moon_ui::Panel::set_active(t, false, w, c));
            });
            draw(&mut visual);
            assert!(
                counts[0].get() > before,
                "the surviving pane still paints the old accent"
            );
            visual.update(|w, _| w.remove_window());
            visual.run_until_parked();
        },
    );
}
