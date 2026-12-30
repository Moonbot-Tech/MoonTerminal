//! Keep a real editor open while its window changes between a draft and its own colours.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{AppContext as _, VisualTestContext, px, size};
use moon_core::config::UiThemeMode;
use moon_ui::Root;

use super::super::{AutoFigureEditState, open_editor};
use super::{DetectorKind, row_of};
use crate::{
    design::window_look::{self, Look},
    test_support::fixtures,
};

/// The dialog body must redraw the demo chart on a colour-only change and reuse its cached
/// candles on an unrelated draw. The same row and dialog stay open throughout.
#[test]
fn workspace_look_rebuilds_the_open_figure_preview_only_when_its_colours_change() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_rebuilds_the_open_figure_preview_only_when_its_colours_change"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let group = "UNIT_01";
                let own = [10, 11, 12];
                let draft = [201, 202, 203];
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Light;
                    b.config.theme.light.bg = [240; 3];
                    b.config.theme.obsidian.bg = own;
                    let mut preview = b.config.clone();
                    preview.theme.light.bg = draft;
                    preview.theme.obsidian.bg = [32; 3];
                    crate::install_moon_theme_for_config(&preview, cx);
                    b.preview = Some(preview);
                });
                let window = app.open_window(size(px(1400.), px(1000.)), |window, cx| {
                    window_look::bind(&backend, group, window, cx);
                    let body = cx.new(|_| gpui::Empty);
                    crate::window::windowing::frame(Root::new(body, window, cx))
                });
                backend.update(&mut app, |b, _| {
                    b.group_windows.insert(group.into(), window);
                });
                let opened = Rc::new(RefCell::new(None));
                let seen = opened.clone();
                let _watch = app.update(|cx| {
                    cx.observe_new::<AutoFigureEditState>(move |_, _, cx| {
                        *seen.borrow_mut() = Some(cx.weak_entity());
                    })
                });
                let mut view = VisualTestContext::from_window(window.into(), &app);
                view.update(|window, cx| {
                    open_editor(
                        &backend,
                        "Figure".into(),
                        row_of(DetectorKind::Swing),
                        window,
                        cx,
                        |_, _| {},
                        |_| {},
                    );
                });
                view.run_until_parked();
                let editor = opened
                    .borrow()
                    .as_ref()
                    .expect("opened editor")
                    .upgrade()
                    .expect("live dialog");
                let mut draw = |expected| {
                    view.update(|window, cx| {
                        // Root invokes the production dialog_body, including the preview lookup.
                        window.refresh();
                        window.draw(cx).clear();
                        let state = editor.read(cx);
                        let (_, theme, summary) = state.preview.as_ref().expect("painted preview");
                        assert!(summary.is_some());
                        assert_eq!(theme.bg, expected, "cached dialog colours");
                        let mut bars = None;
                        state.chart.edit(|plot| {
                            assert_eq!(plot.theme.bg, expected, "actual mini chart colours");
                            assert!(!plot.bars.is_empty());
                            bars = Some(plot.bars.clone());
                        });
                        bars.expect("demo series")
                    })
                };
                let choose = |app: &mut gpui::TestAppContext, theme| {
                    backend.update(app, |b, cx| {
                        let mode = b.workspace_mode(group);
                        b.window_looks
                            .entry(group.into())
                            .or_default()
                            .modes
                            .insert(mode, Look::new(theme, None));
                        cx.notify();
                    });
                };
                let first = draw(draft);
                assert!(Arc::ptr_eq(&first, &draw(draft)));
                choose(&mut app, Some(UiThemeMode::Obsidian));
                let changed = draw(own);
                assert!(!Arc::ptr_eq(&first, &changed));
                assert!(Arc::ptr_eq(&changed, &draw(own)));
                choose(&mut app, None);
                assert!(!Arc::ptr_eq(&changed, &draw(draft)));
                app.quit();
            })
        },
    );
}
