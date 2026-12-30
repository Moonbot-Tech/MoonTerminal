//! An unregistered body is unsafe only while its tab is on screen.

use super::*;
use gpui::Entity;
use moon_ui::{DockArea, DockItem, MoonDockPanel};

/// A cached tab or a separate overflow string must not retain either kind of private suffix.
#[test]
fn copy_titles_disappear_from_the_armed_dock() {
    use crate::panels::instance::{BlockCx, InstancePanel, twin_label};
    use moon_core::config::presets::sections::blocks::BlockEntry;
    use moon_core::problem_report::clean::Cleaner;
    const GROUP: &str = "UNIT_01";
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::copy_titles_disappear_from_the_armed_dock"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let (mut app, glyphs) = recorder(1.);
                let mut copies = Vec::new();
                let handle = app
                    .open_window(size(px(1200.), px(480.)), |window, cx| {
                        let backend = super::super::tests::dock_backend(false, cx);
                        backend.update(cx, |b, _| {
                            b.group_windows
                                .insert(GROUP.into(), window.window_handle().downcast().unwrap());
                            b.layout
                                .workspace_mode_by_group
                                .insert(GROUP.into(), moon_core::config::WorkspaceMode::Classic);
                            let entries =
                                &mut b.presets.group_mut(GROUP).live_manual.blocks.entries;
                            let core: BlockEntry = serde_json::from_value(serde_json::json!({
                                "settings":{"kind":"table","cores":{"uids":[1]}}
                            }))
                            .unwrap();
                            entries.insert("Orders~core".into(), core);
                            entries.insert(
                                "Orders~user".into(),
                                BlockEntry {
                                    label: Some("PRIVATE_LABEL".into()),
                                    ..Default::default()
                                },
                            );
                            b.presets.live_auto.blocks.entries.insert(
                                "Orders~auto".into(),
                                BlockEntry {
                                    label: Some("HIDDEN_AUTO_LABEL".into()),
                                    ..Default::default()
                                },
                            );
                            b.chart_specs
                                .push(crate::persistence::chart_persist::ChartTabSpec {
                                    custom_label: Some("PRIVATE_SET".into()),
                                    ..Default::default()
                                });
                        });
                        let (known, _) = crate::problem_report::known::collect(backend.read(cx));
                        let mut cleaner = Cleaner::new(known).unwrap();
                        let words = cleaner.words("See PRIVATE_LABEL and PRIVATE_SET");
                        assert!(words.contains("See") && !words.contains("PRIVATE"));
                        assert!(
                            !cleaner
                                .words("HIDDEN_AUTO_LABEL")
                                .contains("HIDDEN_AUTO_LABEL")
                        );
                        let dock = cx.new(|cx| DockArea::new("copies", None, window, cx));
                        let items = ["Orders", "Orders~core", "Orders~user"].map(|name| {
                            InstancePanel::wrap(
                                BlockCx {
                                    group: GROUP.into(),
                                    name: name.into(),
                                    preview: None,
                                },
                                Rc::new(MoonDockPanel::new("Orders", "Orders", |_, _| {
                                    div().into_any_element()
                                })),
                            )
                        });
                        copies.extend_from_slice(&items[1..]);
                        dock.update(cx, |area, cx| {
                            area.set_center(
                                DockItem::Tabs {
                                    items: items.into(),
                                    active_ix: 1,
                                },
                                window,
                                cx,
                            )
                        });
                        twin_label::sync(GROUP, &dock.read(cx).topology_by_name(cx), &backend, cx);
                        let group = cx.new(|_| Group { backend, dock });
                        cx.new(|cx| crate::window::windowing::frame(Root::new(group, window, cx)))
                    })
                    .unwrap();
                app.update_window(handle.into(), |_, window, cx| {
                    let _ = window.draw(cx);
                    window.render_to_image().unwrap();
                    for private in ["CORE_A", "PRIVATE_LABEL"] {
                        assert!(glyphs.borrow().iter().any(|g| g.text.contains(private)));
                    }
                    let capture = arm(window, cx).unwrap();
                    let _ = window.draw(cx);
                    window.render_to_image().unwrap();
                    for (panel, suffix) in copies.iter().zip([" · 2", " · 3"]) {
                        let tab = panel.tab_name(cx).unwrap();
                        assert!(tab.ends_with(suffix));
                        assert_eq!(panel.overflow_label(cx), Some(tab));
                        assert!(glyphs.borrow().iter().any(|g| g.text.ends_with(suffix)));
                    }
                    assert!(
                        !glyphs
                            .borrow()
                            .iter()
                            .any(|g| g.text.contains("CORE_A") || g.text.contains("PRIVATE_LABEL"))
                    );
                    assert!(!capture.take_union(window, cx).unwrap().frames.is_empty());
                    assert!(copies[1].tab_name(cx).unwrap().contains("PRIVATE_LABEL"));
                    window.remove_window();
                })
                .unwrap();
            });
        },
    );
}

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
                            cx.new(|cx| {
                                crate::window::windowing::frame(Root::new(group, window, cx))
                            })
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
