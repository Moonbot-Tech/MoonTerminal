//! Height and scroll extent of the translated preset picker.

use super::{Picker, Row, catalogue, picker};
use crate::{design, shell::lite_popup};
use gpui::{
    AppContext, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, VisualTestContext, Window, div, px, size,
};
use moon_core::config::{
    Language, UiThemeMode,
    presets::{PresetId, PresetMode},
};
use moon_ui::{MoonPalette, MoonPopoverChrome, MoonPopoverPlacement};
use rust_i18n::t;
use std::rc::Rc;

/// Render the picker in its header popover without opening a workspace or touching user files.
struct Popup {
    picker: Picker,
    rows: Vec<Row>,
}

impl Render for Popup {
    /// Use the same heading and scrollable catalogue as the header picker.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = w.viewport_size();
        let width = picker::content_limit(viewport.width.into(), cx);
        let outer = lite_popup::popup_width(viewport.width.into(), cx);
        let p = MoonPalette::active(cx);
        let body = picker::body(cx)
            .id("lite-settings-popup")
            .w_full()
            .max_h(viewport.height - px(84.))
            .overflow_y_scroll()
            .track_scroll(&self.picker.popup)
            .child(picker::heading(
                t!("presets.title").to_string(),
                "header-preset-close",
                |_, _, _| {},
                p,
                cx,
            ))
            .child(catalogue(
                &self.rows,
                &self.picker,
                None,
                Rc::new(|_, _, _| {}),
                picker::Room::new(width, w),
                p,
                cx,
            ));
        crate::chrome::terminal_chrome::header_gear_popover(
            "header-presets",
            MoonPopoverPlacement::BottomStart,
            outer - 14.,
            Some(body.into_any_element()),
            div().size(px(20.)),
            |_, _, _| {},
        )
        .chrome(MoonPopoverChrome::Picker)
        .content_width(outer - 14.)
        .close_on_content_click(false)
    }
}

/// Require a real painted box for each part of the catalogue.
fn bounds(v: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"))
}

/// Check line breaks against the remaining width and measure only the visible actions.
fn action_height(v: &mut VisualTestContext, edit: Bounds<Pixels>, right: Pixels) -> Pixels {
    let mut previous = edit;
    let mut bottom = edit.bottom();
    for id in ["preset-reset", "preset-edited"] {
        let item = bounds(v, id);
        assert!(item.right() <= right + px(1.), "{id} past the description");
        if item.top() >= bottom {
            assert!(previous.right() + px(8.) + item.size.width >= right - px(1.));
            assert!((item.top() - bottom - px(8.)).abs() <= px(1.));
        } else {
            assert!(
                item.left() >= previous.right(),
                "{id} overlaps {previous:?}"
            );
        }
        previous = item;
        bottom = bottom.max(item.bottom());
    }
    bottom - edit.top()
}

/// Check the active row against its visible text and buttons, then follow the flow to the footer.
fn check_layout(v: &mut VisualTestContext, scroll: &ScrollHandle, own: bool, edited: bool) {
    let rows = [
        "preset-row-0",
        "preset-row-1",
        "preset-row-2",
        "preset-row-3",
    ]
    .map(|id| bounds(v, id));
    let row = rows[if own { 3 } else { 0 }];
    let (name, description) = if own {
        ("preset-name-3", "preset-description-3")
    } else {
        ("preset-name-0", "preset-description-0")
    };
    let name = bounds(v, name);
    let description = bounds(v, description);
    let edit = bounds(v, "preset-edit");
    let below = edit.left() < description.left();
    let gap = px(if below { 10. } else { 6. });
    assert!((edit.top() - description.bottom() - gap).abs() <= px(1.));
    let actions = if edited {
        action_height(v, edit, description.right())
    } else {
        edit.size.height
    };
    let mut expected = name
        .size
        .height
        .max(description.size.height + gap + actions);
    if below && own {
        expected += gap + bounds(v, "preset-delete").size.height;
    }
    expected += px(16.);
    assert!(name.right() <= description.left(), "expected two columns");
    assert!(
        (row.size.height - expected).abs() <= px(2.),
        "{row:?} expected {expected:?}"
    );
    // At fractional zoom, adding the snapped height to the origin can lose a float ULP.
    // Compare the shared edge in the device pixels that actually get painted.
    let scale = v.update(|w, _| w.scale_factor());
    let edge = |y: Pixels| (f32::from(y) * scale).round();
    let mut end = bounds(v, "preset-builtins").bottom();
    for item in [
        rows[0],
        rows[1],
        rows[2],
        bounds(v, "preset-personal"),
        rows[3],
    ] {
        assert!(edge(item.top()) >= edge(end), "{item:?} overlaps {end:?}");
        end = item.bottom();
    }
    if !edited {
        let editor = bounds(v, "preset-editor");
        assert!(editor.top() >= end);
        for id in ["preset-valid-name", "preset-save", "preset-cancel"] {
            let item = bounds(v, id);
            assert!(item.top() >= editor.top() && item.bottom() <= editor.bottom());
        }
        end = editor.bottom();
    }
    let footer = [
        "preset-save-as",
        "preset-import",
        "preset-export",
        "lite-tour",
    ]
    .map(|id| bounds(v, id));
    for (i, item) in footer.iter().enumerate() {
        assert!(item.top() >= end, "{item:?} overlaps {end:?}");
        for previous in &footer[..i] {
            assert!(item.left() >= previous.right() || item.top() >= previous.bottom());
        }
    }
    // The final line of actions is also the end of the scrollable picker.
    let last = footer.iter().map(|item| item.bottom()).max().unwrap();
    let extent = scroll.bounds().bottom() + scroll.max_offset().y;
    assert!((extent - last).abs() <= px(2.), "{extent:?} vs {last:?}");
    let popup = bounds(v, "header-presets-popover:popup");
    let padding = scroll.bounds().top() - popup.top();
    assert!((popup.bottom() - scroll.bounds().bottom() - padding).abs() <= px(1.));
}

/// Use the migrated personal row for Classic, or a deletable personal preset when selected.
fn catalogue_rows(own: bool, edited: bool) -> Vec<Row> {
    let mut rows = super::super::rows(
        Default::default(),
        "UNIT_01",
        PresetMode::Manual,
        [1280., 720.],
        &[],
    );
    assert_eq!(rows.len(), 4);
    rows[0].active = !own;
    rows[0].edited = edited;
    rows[3].active = own;
    if own {
        rows[3].id = PresetId::user("sample");
        rows[3].description = t!("presets.own").to_string();
        rows[3].own = true;
        rows[3].edited = edited;
    }
    rows
}

/// A minimum-width measurement of the actions used to leave blank lines above a clipped footer.
#[gpui::test]
fn preset_rows_fit_their_visible_lines(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for zoom in [1., 1.5] {
        let (inline, narrow) = cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, zoom),
                app,
            );
            // Add the window margins and picker insets to each content breakpoint.
            let viewport = |limit| design::font_w(app, limit).ceil() + 24. + 26.;
            (viewport(390.), viewport(360.))
        });
        let mut wrapped = false;
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for (width, height) in [
                (1280., 1000.),
                (inline, 1000.),
                (narrow, 500.),
                (narrow, 360.),
            ] {
                for (own, edited) in [(false, true), (false, false), (true, true)] {
                    let rows = catalogue_rows(own, edited);
                    let mut picker = Picker::default();
                    let scroll = picker.popup.clone();
                    let win = cx.open_window(size(px(width * zoom), px(height * zoom)), |w, c| {
                        if !edited {
                            picker.editor = Some(c.new(|cx| moon_ui::MoonInputState::new(w, cx)));
                        }
                        let popup = c.new(|_| Popup { picker, rows });
                        moon_ui::Root::new(popup, w, c)
                    });
                    let mut v = VisualTestContext::from_window(win.into(), cx);
                    v.simulate_frame();
                    v.simulate_frame();
                    v.update(|w, _| {
                        assert_eq!(w.content_zoom(), zoom);
                        assert!((w.viewport_size().width - px(width)).abs() < px(1.));
                    });
                    if language == Language::Ru && width == 1280. && !own && edited {
                        let row = bounds(&mut v, "preset-row-0");
                        eprintln!("Russian Classic at {zoom}x: {:?}", row.size.height);
                        assert!(
                            bounds(&mut v, "preset-edited").top()
                                < bounds(&mut v, "preset-edit").bottom()
                        );
                    }
                    check_layout(&mut v, &scroll, own, edited);
                    if edited {
                        wrapped |= bounds(&mut v, "preset-edited").top()
                            >= bounds(&mut v, "preset-edit").bottom();
                    }
                    // With only presets in this picker some translations now fit at 500.
                    // Check both sides of the actual height limit, including a forced scroll.
                    let footer = bounds(&mut v, "lite-tour");
                    let room = px(height - 84.);
                    let content = footer.bottom() - scroll.bounds().top();
                    let overflow = scroll.max_offset().y;
                    assert!(
                        (overflow - (content - room).max(px(0.))).abs() <= px(2.),
                        "{language:?} at {height} content {content:?} room {room:?} scroll {overflow:?}"
                    );
                    if height == 360. {
                        assert!(overflow > px(0.));
                    } else if height == 1000. {
                        assert_eq!(overflow, px(0.));
                    }
                    v.update(|w, _| w.remove_window());
                }
            }
        }
        assert!(wrapped, "no translated action wrapped at {zoom}x");
    }
}
