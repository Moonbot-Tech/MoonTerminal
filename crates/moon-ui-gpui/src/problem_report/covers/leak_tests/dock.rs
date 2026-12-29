//! An unregistered body is unsafe only while its tab is on screen.

use super::*;
use gpui::Entity;
use moon_ui::{DockArea, DockItem, MoonDockPanel};

/// Mount a real dock without registering an unknown panel in the app-wide registry.
struct Group {
    backend: Entity<crate::Backend>,
    dock: Entity<DockArea>,
}

impl Render for Group {
    /// Use the same certification path as a Shell.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.dock.clone())
            .children(windows::host_stamp(
                &self.backend,
                windows::Host::Group(&self.dock),
                window,
                cx,
            ))
    }
}

/// A hidden tab cannot veto the active panel, but switching to it must veto the whole frame.
#[test]
fn unlisted_active_tab_refuses_by_public_name() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::unlisted_active_tab_refuses_by_public_name"
        ),
        || {
            fixtures::on_visual_stack(|| {
                crate::test_locale::warm();
                let (mut app, glyphs) = recorder(1.);
                for active_ix in [0, 1] {
                    let handle = app
                        .open_window(size(px(800.), px(480.)), |window, cx| {
                            let backend = super::super::tests::dock_backend(false, cx);
                            backend.update(cx, |b, _| {
                                b.group_windows.insert(
                                    "UNIT_01".into(),
                                    window.window_handle().downcast().unwrap(),
                                );
                            });
                            let dock = cx.new(|cx| DockArea::new("fixture", None, window, cx));
                            let items = ["News", "UnknownPanel"].map(|name| {
                                Rc::new(MoonDockPanel::new(name, name, move |_, _| {
                                    div().child(format!("BODY_{name}")).into_any_element()
                                })) as Rc<dyn PanelView>
                            });
                            dock.update(cx, |area, cx| {
                                area.set_center(
                                    DockItem::Tabs {
                                        items: items.into(),
                                        active_ix,
                                    },
                                    window,
                                    cx,
                                )
                            });
                            let group = cx.new(|_| Group { backend, dock });
                            cx.new(|cx| Root::new(group, window, cx))
                        })
                        .expect("group");
                    app.update_window(handle.into(), |_, window, cx| {
                        let capture = arm(window, cx).unwrap();
                        let _ = window.draw(cx);
                        window.render_to_image().unwrap();
                        let refusal = capture.numbers.refusal();
                        let result = capture.take_union(window, cx);
                        let body = if active_ix == 0 {
                            "BODY_News"
                        } else {
                            "BODY_UnknownPanel"
                        };
                        assert!(glyphs.borrow().iter().any(|g| &*g.text == body));
                        if active_ix == 0 {
                            assert_eq!(refusal, None);
                            assert!(!result.unwrap().frames.is_empty());
                        } else {
                            assert_eq!(refusal, Some(Refusal::UnverifiedSurface("UnknownPanel")));
                            assert_eq!(
                                result.unwrap_err(),
                                Refusal::UnverifiedSurface("UnknownPanel")
                            );
                        }
                        window.remove_window();
                    })
                    .unwrap();
                }
            });
        },
    );
}
