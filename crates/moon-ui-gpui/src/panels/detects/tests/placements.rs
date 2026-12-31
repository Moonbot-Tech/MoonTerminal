//! A gear shown in another row can edit a covered feed without showing its cards.

use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, VisualTestContext, Window, point, px, size,
};
use moon_core::config::presets::sections::bars::{BarId, controls};
use moon_ui::{MoonPalette, Panel as _, Root};

use super::super::DetectsPanel;
use super::native::paint;
use crate::{
    Backend,
    chrome::controls::{ControlHost, PopupAnchor, draw, facts},
    panels::common::tests::instance,
    shell::presets::tests::terminal::Terminal,
    test_support::fixtures,
};

const GROUP: &str = "UNIT_01";
const COPY: &str = "Detects~abcd";

/// Two real buttons whose target is not a child of either one.
struct Gears {
    backend: Entity<Backend>,
    count: usize,
    painted: Vec<PopupAnchor>,
}

impl Render for Gears {
    /// Preserve the first placement across insertion and removal of the second.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.painted.clear();
        let mut row = moon_ui::h_flex().pl(px(80.)).pt(px(16.)).gap(px(48.));
        for place in ["detects.detects_gear", "detects.detects_gear~abcd"]
            .into_iter()
            .take(self.count)
        {
            let host = ControlHost {
                window: w.window_handle(),
                group: GROUP,
                row: &BarId::Trading,
                host: "trading",
                place,
                count: None,
                tab: None,
            };
            if let Some(gear) = draw(
                controls::DETECTS_GEAR,
                host,
                &self.backend,
                None,
                MoonPalette::active(cx),
                cx,
            ) {
                self.painted.push(gear.anchor.clone());
                row = row.child(gear.mount(false).expect("gear"));
            }
        }
        row
    }
}

/// A lookup by visible tab, a gear keyed only by control, or a group-wide write all fail here.
#[test]
fn moved_gear_targets_the_covered_feed_and_retires_only_its_own_popup() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::moved_gear_targets_the_covered_feed_and_retires_only_its_own_popup"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = Terminal::app();
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let feeds = |names: &[&str], app: &mut gpui::TestAppContext| {
                    backend.update(app, |b, _| {
                        b.presets_writable = true;
                        b.preset_charts.entry(GROUP.into()).or_default().detects =
                            names.iter().map(|name| name.to_string()).collect();
                    });
                };
                feeds(&["DetectsStrip", COPY], &mut app);
                let host = app.new(|_| Gears {
                    backend: backend.clone(),
                    count: 2,
                    painted: Vec::new(),
                });
                let mut panels = Vec::new();
                let w = app.open_window(size(px(1400.), px(900.)), |w, cx| {
                    for name in [COPY, "Detects", "Detects~dcba"] {
                        let panel = cx.new(|cx| {
                            DetectsPanel::for_block(
                                backend.clone(),
                                instance(name),
                                w.window_handle(),
                                false,
                                cx,
                            )
                        });
                        panel.update(cx, |p, cx| p.set_active(false, w, cx));
                        panels.push(panel);
                    }
                    Root::new(host.clone(), w, cx)
                });
                let mut v = VisualTestContext::from_window(w.into(), &app);
                paint(&mut v);
                let snapshot = |v: &mut VisualTestContext| {
                    v.update(|w, cx| {
                        let control = ControlHost {
                            window: w.window_handle(),
                            group: GROUP,
                            row: &BarId::Trading,
                            host: "trading",
                            place: "detects.detects_gear~abcd",
                            count: None,
                            tab: None,
                        };
                        facts(controls::DETECTS_GEAR, &control, &backend, cx)
                    })
                };
                let copy_key = snapshot(&mut v).expect("a closed gear can replay");
                let slots = host.read_with(&app, |h, _| h.painted.clone());
                assert_eq!(slots.len(), 2, "covered copy must be configurable");
                let trigger = slots[1].bounds.get().expect("second placement");
                assert!(slots[0].bounds.get().unwrap().right() < trigger.left());
                v.simulate_click(trigger.center(), Modifiers::none());
                paint(&mut v);
                assert!(
                    snapshot(&mut v).is_none(),
                    "active sliders must keep painting"
                );
                let popup = v
                    .debug_bounds("detects-view-popover:Detects~abcd:popup")
                    .expect("copy popup");
                assert!((popup.left() - trigger.left()).abs() < px(2.));
                let check = v
                    .debug_bounds("detects-routed-setting")
                    .expect("routed detects");
                v.simulate_click(
                    point(check.left() + px(8.), check.center().y),
                    Modifiers::none(),
                );
                paint(&mut v);
                assert!(panels[0].read_with(&app, |p, cx| p.view_cfg(cx).show_add_to_chart));
                assert!(!panels[1].read_with(&app, |p, cx| p.view_cfg(cx).show_add_to_chart));
                // A second gear must move the same configurator. Shrinking back to one
                // cannot resurrect the previously active copy.
                for slot in [0, 1] {
                    let bounds = slots[slot].bounds.get().unwrap();
                    v.simulate_click(bounds.center(), Modifiers::none());
                    paint(&mut v);
                    let popup = v
                        .debug_bounds("detects-view-popover:Detects~abcd:popup")
                        .expect("moved gear");
                    assert!((popup.left() - bounds.left()).abs() < px(2.));
                }
                for count in [1, 2] {
                    host.update(&mut app, |h, cx| {
                        h.count = count;
                        cx.notify();
                    });
                    paint(&mut v);
                    assert!(v.debug_bounds("det-grid-card").is_none());
                }
                feeds(&[COPY, "Detects~dcba"], &mut app);
                paint(&mut v);
                let disabled = host.read_with(&app, |h, _| h.painted.clone());
                assert_eq!(disabled.len(), 2, "ambiguous copies must keep their slots");
                for (active, inert) in slots.iter().zip(disabled) {
                    assert_eq!(active.bounds.get(), inert.bounds.get());
                    v.simulate_click(inert.bounds.get().unwrap().center(), Modifiers::none());
                    paint(&mut v);
                    assert!(v.debug_bounds("detects-routed-setting").is_none());
                }
                let disabled_key = snapshot(&mut v).expect("missing feed allows replay");
                assert!(disabled_key != copy_key);
                feeds(&[COPY, "Detects", "Detects~dcba"], &mut app);
                paint(&mut v);
                assert!(
                    snapshot(&mut v).is_some_and(|key| key != copy_key),
                    "a different feed needs its own callback"
                );
                let at = host.read_with(&app, |h, _| h.painted[0].bounds.get().unwrap().center());
                v.simulate_click(at, Modifiers::none());
                paint(&mut v);
                assert!(v.debug_bounds("detects-view-popover:popup").is_some());
            })
        },
    );
}

/// Missing feeds keep an inert, cacheable slot. They must not be confused with a live editor.
#[test]
fn no_feed_has_a_stable_disabled_gear() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::no_feed_has_a_stable_disabled_gear"),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = Terminal::app();
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let host = app.new(|_| Gears {
                    backend: backend.clone(),
                    count: 1,
                    painted: Vec::new(),
                });
                let window = app.open_window(size(px(1400.), px(900.)), |w, cx| {
                    Root::new(host.clone(), w, cx)
                });
                let mut v = VisualTestContext::from_window(window.into(), &app);
                paint(&mut v);
                let snapshot = |v: &mut VisualTestContext| {
                    v.update(|w, cx| {
                        let control = ControlHost {
                            window: w.window_handle(),
                            group: GROUP,
                            row: &BarId::Trading,
                            host: "trading",
                            place: "detects.detects_gear",
                            count: None,
                            tab: None,
                        };
                        facts(controls::DETECTS_GEAR, &control, &backend, cx)
                    })
                };
                let first = snapshot(&mut v).expect("an unavailable gear must allow replay");
                assert!(snapshot(&mut v).is_some_and(|other| other == first));
                let at = v
                    .debug_bounds("detects-disabled-gear")
                    .expect("disabled face")
                    .center();
                v.simulate_click(at, Modifiers::none());
                paint(&mut v);
                assert!(v.debug_bounds("detects-view-popover:popup").is_none());
            });
        },
    );
}
