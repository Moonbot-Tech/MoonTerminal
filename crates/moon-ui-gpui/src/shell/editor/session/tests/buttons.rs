//! A button panel follows the same draft, display and window lifecycle as its neighbours.

mod lifecycle;

use super::*;
use crate::{design, panels::registry, window::detached};
use gpui::{
    AppContext as _, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _, Pixels,
    Point, Render, ScrollDelta, ScrollWheelEvent, Styled as _, VisualTestContext, point, px, size,
};
use moon_core::config::presets::{
    DockEngine, PresetNode, PresetTopology,
    edit::bars::{self as edit_rows, BarOp, Source},
    sections::bars::{self, BarId, PlaceId},
};

/// Registration must not make an old, previously ignored slot suddenly appear at startup.
#[test]
fn only_marked_docks_admit_button_panels_and_copies() {
    use crate::shell::presets::sections::manual_dock::available;
    for auto in [false, true] {
        let mut dock = PresetTopology {
            center: PresetNode::Tabs {
                panels: vec!["Orders".into(), "Buttons".into(), "Buttons~copy".into()],
                active: Some("Buttons".into()),
            },
            ..Default::default()
        };
        let mut legacy = dock.clone();
        let rejected = available(&mut legacy, &[], auto);
        for name in ["Buttons", "Buttons~copy"] {
            assert!(rejected.skipped.iter().any(|n| n == name));
            assert!(!legacy.panel_names().iter().any(|n| n == name));
        }
        dock.engine = Some(DockEngine::Editor);
        let report = available(&mut dock, &["Buttons~copy".into()], auto);
        assert!(report.skipped.is_empty());
        assert_eq!(dock.panel_names(), ["Orders", "Buttons"]);
    }
}

/// Hit the painted face in platform pixels, including in a zoomed detached window.
fn click(view: &mut VisualTestContext, id: &'static str) {
    let zoom = view.update(|w, _| w.content_zoom());
    let p = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center()
        .map(|x| x * zoom);
    press(view, p);
}

/// Send a full primary click at an independently chosen platform position.
fn press(view: &mut VisualTestContext, p: Point<Pixels>) {
    view.simulate_mouse_move(p, None, Modifiers::none());
    view.simulate_click(p, Modifiers::none());
    view.simulate_frame();
}

/// A palette click creates a named empty panel. A draft control only becomes interactive on Done.
#[test]
fn button_panel_card_name_preview_and_apply() {
    run(
        concat!(module_path!(), "::button_panel_card_name_preview_and_apply"),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            let ed = t.with_shell(|s, _, _| s.editing.clone().expect("editor"));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            click(&mut v, "editor-search");
            v.simulate_input("Button");
            t.settle();
            click(&mut v, "editor-card-Buttons");
            t.settle();
            assert!(v.debug_bounds("button-panel-empty").is_some());
            click(&mut v, "editor-field-panel-name");
            for letter in ["D", "e", "s", "k"] {
                v.simulate_input(letter);
                t.settle();
            }
            let label = |t: &Terminal| {
                ed.read_with(&t.cx, |e, _| {
                    e.record
                        .draft
                        .view()
                        .blocks
                        .entries
                        .get("Buttons")
                        .and_then(|b| b.label.clone())
                })
            };
            assert_eq!(label(t).as_deref(), Some("Desk"));
            ed.update(&mut t.cx, |e, cx| e.undo(cx));
            t.settle();
            assert_eq!(label(t), None);
            ed.update(&mut t.cx, |e, cx| e.redo(cx));
            t.settle();
            assert_eq!(label(t).as_deref(), Some("Desk"));
            // GPUI needs an active window to emit real focus transitions in a headless test.
            v.update(|window, _| window.activate_window());
            t.settle();
            v.update(|window, _| assert!(window.is_window_active()));
            // End one visit with Enter and another by leaving the field.
            click(&mut v, "editor-field-panel-name");
            t.settle();
            v.update(|window, _| assert!(window.is_text_input_active()));
            v.simulate_input("X");
            t.settle();
            let first = label(t);
            assert_ne!(first.as_deref(), Some("Desk"));
            v.simulate_keystrokes("enter");
            t.settle();
            v.update(|window, _| assert!(!window.is_text_input_active()));
            assert_eq!(label(t), first, "Enter must leave the caption unchanged");
            click(&mut v, "editor-field-panel-name");
            t.settle();
            v.update(|window, _| assert!(window.is_text_input_active()));
            v.simulate_input("Y");
            t.settle();
            let second = label(t);
            assert_ne!(second, first);
            v.update(|window, _| window.blur());
            t.settle();
            v.update(|window, _| assert!(!window.is_text_input_active()));
            click(&mut v, "editor-field-panel-name");
            t.settle();
            v.simulate_input("Z");
            t.settle();
            assert_ne!(label(t), second);
            v.update(|window, _| window.blur());
            t.settle();
            for expected in [second, first, Some("Desk".into())] {
                ed.update(&mut t.cx, |e, cx| e.undo(cx));
                t.settle();
                assert_eq!(label(t), expected);
            }
            let row = BarId::Panel("Buttons".into());
            edit(
                t,
                EditOp::Bars(BarOp::Place {
                    source: Source::Add("header.clock"),
                    row: row.clone(),
                    index: 0,
                }),
            );
            click(&mut v, "button-panel-Buttons-0");
            t.settle();
            assert!(v.debug_bounds("header-clock-popover:popup").is_none());
            t.backend
                .read_with(&t.cx, |b, _| assert!(b.bars(GROUP).row(&row).is_empty()));
            // A member click now opens its own inspector. Select the surrounding block
            // separately before duplicating its entire row.
            assert!(v.debug_bounds("editor-button-form").is_some());
            click(&mut v, "editor-block-Buttons");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("Buttons")
            );
            click(&mut v, "editor-duplicate");
            t.settle();
            let copy = ed.read_with(&t.cx, |e, _| {
                let names = e.record.draft.view().dock.panel_names();
                assert_eq!(names.len(), 2);
                names
                    .into_iter()
                    .find(|name| name.starts_with("Buttons~"))
                    .unwrap()
            });
            ed.update(&mut t.cx, |e, cx| e.undo(cx));
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["Buttons"]
            );
            ed.update(&mut t.cx, |e, cx| e.redo(cx));
            t.settle();
            t.with_shell(|s, w, c| save_as(s, "Sample".into(), w, c));
            let saved = load(t);
            assert_eq!(saved.users.len(), 1);
            t.with_shell(|s, w, c| {
                assert!(s.editing.is_none());
                let b = s.backend.read(c);
                let rows = b.bars(GROUP);
                let copied = rows.row(&BarId::Panel(copy.clone()));
                assert_eq!(copied.len(), 1);
                assert_eq!(copied[0].key(), "header.clock");
                assert_ne!(copied[0].place(), rows.row(&row)[0].place());
                for name in ["Buttons", &copy] {
                    let panel = detached::build_panel(name, GROUP, &s.backend, w, c).unwrap();
                    assert!(panel.detachable(c));
                    assert_eq!(panel.panel_name(c).as_ref(), name);
                    assert_eq!(panel.dump(c).panel_name, name);
                    assert!(panel.tab_name(c).unwrap().starts_with("Desk"));
                }
            });
            t.activate_panel("Buttons");
            t.settle();
            click(&mut v, "button-panel-Buttons-0");
            t.settle();
            assert!(v.debug_bounds("header-clock-popover:popup").is_some());
        },
    );
}

/// The clock's own picker determines its lifetime and handles all city actions.
struct ReferenceClock(gpui::Entity<crate::Backend>);

impl Render for ReferenceClock {
    /// Render exactly the standalone clock, with no placement or overflow around it.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = moon_ui::MoonPalette::active(cx);
        moon_ui::h_flex()
            .w(px(crate::chrome::clock::header_clock_width(&self.0, cx)))
            .h(px(36.))
            .debug_selector(|| "standalone-clock".into())
            .child(crate::chrome::clock::header_clock(&self.0, p, cx))
    }
}

/// The first selectable row follows the uncurated system zone in this fixture.
const CITY: &str = "header-clock-menu:item:1";
const PICKER: &str = "header-clock-popover:popup";

/// Observe the picker after a successful click, then verify ordinary outside dismissal.
fn select_utc(t: &mut Terminal, view: &mut VisualTestContext, outside: Point<Pixels>) -> bool {
    click(view, CITY);
    t.settle();
    view.update(|w, _| w.refresh());
    view.simulate_frame();
    t.backend
        .read_with(&t.cx, |b, _| assert_eq!(b.header_clock_zone(), Some("UTC")));
    let Some(bounds) = view.debug_bounds(PICKER) else {
        return false;
    };
    assert!(!bounds.contains(&outside));
    press(view, outside);
    assert!(view.debug_bounds(PICKER).is_none());
    true
}

/// A city picker paints outside its parent overflow. Its first press must reach the item callback.
#[test]
fn button_panel_nested_menu_applies_the_clock_selection() {
    run(
        concat!(
            module_path!(),
            "::button_panel_nested_menu_applies_the_clock_selection"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
            });
            let clock = t.cx.open_window(size(px(760.), px(600.)), |w, c| {
                let view = c.new(|_| ReferenceClock(t.backend.clone()));
                moon_ui::Root::new(view, w, c)
            });
            let mut reference = VisualTestContext::from_window(clock.into(), &t.cx);
            reference.simulate_frame();
            click(&mut reference, "standalone-clock");
            let stays_open = select_utc(t, &mut reference, point(px(700.), px(540.)));
            // Use an explicit width. A fraction chosen in the editor widens as its pane closes.
            let mut dock = copies::row(&["Orders", "Buttons"]);
            let PresetNode::Split { children, .. } = &mut dock.center else {
                unreachable!()
            };
            let PresetNode::Panel { fixed_px, .. } = &mut children[1].0 else {
                unreachable!()
            };
            *fixed_px = Some(110.);
            copies::choose(t, PresetMode::Manual, &dock, BlocksSection::default());
            t.backend.update(&mut t.cx, |b, c| {
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
                let mut rows = bars::derive(&|k| k == "header.clock", 1, 0);
                edit_rows::apply(
                    &mut rows,
                    &BarOp::CreatePanel {
                        name: "Buttons".into(),
                        source: Some(Source::Move(PlaceId("header.clock".into()))),
                    },
                    1,
                )
                .unwrap();
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), c);
            });
            t.settle();
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let slot = v.debug_bounds("button-panel-slot").expect("button panel");
            assert!(slot.size.width <= px(112.), "{slot:?}");
            // The outer menu still closes on outside presses when there is no inner picker.
            click(&mut v, "button-panel-more");
            let outside = slot.origin + point(px(5.), px(5.));
            let menu = "button-panel-overflow:popup";
            assert!(!v.debug_bounds(menu).expect("overflow").contains(&outside));
            press(&mut v, outside);
            assert!(v.debug_bounds(menu).is_none());
            click(&mut v, "button-panel-more");
            click(&mut v, "button-panel-Buttons-0");
            let outer = v.debug_bounds(menu).expect("overflow");
            let item = v.debug_bounds(CITY).expect("city");
            assert!(
                !outer.contains(&item.center()),
                "inner {item:?}, outer {outer:?}"
            );
            assert_eq!(select_utc(t, &mut v, outside), stays_open);
            if v.debug_bounds(menu).is_some() {
                press(&mut v, outside);
                assert!(v.debug_bounds(menu).is_none());
            }
        },
    );
}

/// The real detached host must wrap duplicates, scroll vertically and keep oversize controls usable.
#[test]
fn button_panel_detached_wrap_scroll_and_overflow() {
    run(
        concat!(
            module_path!(),
            "::button_panel_detached_wrap_scroll_and_overflow"
        ),
        |t| {
            assert!(detached::supports_panel("Buttons~copy"));
            assert!(!registry::home_ordered_names().contains(&"Buttons"));
            assert_eq!(crate::presets::builtin::column_width("Buttons"), Some(180.));
            let name = "Buttons~copy";
            t.backend.update(&mut t.cx, |b, c| {
                // A three-letter city can fit the 110px slot. Exercise a longer zone
                // abbreviation so the overflow check really has an oversized trigger.
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
                let mut rows = bars::derive(&|k| k == "header.clock", 1, 0);
                let clock = PlaceId("header.clock".into());
                edit_rows::apply(
                    &mut rows,
                    &BarOp::CreatePanel {
                        name: name.into(),
                        source: Some(Source::Move(clock.clone())),
                    },
                    1,
                )
                .unwrap();
                for index in 1..8 {
                    edit_rows::apply(
                        &mut rows,
                        &BarOp::Place {
                            source: Source::Duplicate(clock.clone()),
                            row: BarId::Panel(name.into()),
                            index,
                        },
                        index as u64,
                    )
                    .unwrap();
                }
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), c);
            });
            let mut spec = detached::DetachedSpec::new(GROUP.into(), name.into());
            let handle =
                t.cx.update(|c| detached::spawn(c, &t.backend, &mut spec, None, None).unwrap());
            let mut v = VisualTestContext::from_window(handle.into(), &t.cx);
            let first = "button-panel-Buttons~copy-0";
            let second = "button-panel-Buttons~copy-1";
            for zoom in [1., 2.] {
                v.update(|w, c| {
                    // MoonUI's root reapplies the theme zoom on every render.
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            moon_core::config::UiThemeMode::Light,
                            zoom,
                        ),
                        c,
                    );
                    w.set_content_zoom(zoom, c);
                });
                let resize = |view: &mut VisualTestContext, width: f32, height: f32| {
                    view.simulate_resize(size(px(width * zoom), px(height * zoom)));
                    view.simulate_frame();
                    view.update(|w, _| {
                        assert_eq!(w.content_zoom(), zoom);
                        assert_eq!(w.viewport_size(), size(px(width), px(height)));
                    });
                };
                resize(&mut v, 560., 380.);
                let a = v.debug_bounds(first).expect("first clock");
                let b = v.debug_bounds(second).expect("duplicate clock");
                let needed = v.update(|_, c| {
                    design::mono_body_text_width(c, "00:00:00", 600.)
                        + design::mono_body_text_width(c, "+0845", 400.)
                        + design::ui_value(c, 5.)
                });
                assert!(
                    a.size.width >= px(needed) && b.size.width >= px(needed),
                    "required {needed}, got {a:?}, {b:?}"
                );
                assert!(
                    needed > 110. - 2. * 8.,
                    "overflow needs a wider clock, got {needed}"
                );
                assert!(a.right() <= b.left() && b.top() == a.top());
                click(&mut v, second);
                assert!(v.debug_bounds("header-clock-popover:popup").is_some());
                if zoom == 1. {
                    // This is the detached window. The owning group alone enters the editor.
                    act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
                    t.with_shell(|s, _, _| assert!(s.editing.is_some()));
                    v.simulate_frame();
                    assert!(v.debug_bounds("header-clock-popover:popup").is_none());
                    click(&mut v, second);
                    assert!(v.debug_bounds("header-clock-popover:popup").is_none());
                    act(t, cancel);
                    v.simulate_frame();
                    click(&mut v, second);
                    assert!(v.debug_bounds("header-clock-popover:popup").is_some());
                }
                resize(&mut v, 110., 260.);
                assert!(
                    v.debug_bounds("header-clock-popover:popup").is_none(),
                    "popup after resizing at {zoom}, clock {:?}, overflow {:?}",
                    v.debug_bounds(first),
                    v.debug_bounds("button-panel-more"),
                );
                assert!(v.debug_bounds(first).is_none());
                click(&mut v, "button-panel-more");
                assert!(v.debug_bounds(first).is_some());
                resize(&mut v, 170., 146.);
                let top = v.debug_bounds(first).expect("wrapped first");
                let next = v.debug_bounds(second).expect("wrapped second");
                assert!(top.bottom() <= next.top() && top.left() == next.left());
                assert!(next.right() <= px(170.) && next.size.width >= px(needed));
                let position = top.center().map(|x| x * zoom);
                v.simulate_mouse_move(position, None, Modifiers::none());
                v.simulate_event(ScrollWheelEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-600. * zoom))),
                    ..Default::default()
                });
                v.simulate_frame();
                let end = v
                    .debug_bounds("button-panel-Buttons~copy-7")
                    .expect("last placement");
                assert!(
                    end.bottom() <= px(146.) && end.top() >= top.top(),
                    "{end:?}"
                );
            }
        },
    );
}
