//! Pointer and wheel paths through the real input gate with independent application and scene zoom.

use super::*;
use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollWheelEvent, point, px, size,
};
use moon_core::config::Language;

mod inspector;
mod limit;

const LEFT: MouseButton = MouseButton::Left;

/// Use an ordinary user definition and an actual draft registration in the edited host.
fn enter(t: &mut Terminal, extent: [f32; 2]) -> (Entity<Editor>, VisualTestContext) {
    t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
    copies::choose(
        t,
        PresetMode::Manual,
        &copies::row(&["Orders", "Log"]),
        BlocksSection::default(),
    );
    let visual = VisualTestContext::from_window(t.window.into(), &t.cx);
    visual.simulate_resize(size(px(extent[0]), px(extent[1])));
    t.settle();
    let editor = act(t, |s, w, c| {
        open(s, Entry::Current, w, c);
        s.editing.clone().expect("opened scene")
    });
    (editor, visual)
}

/// Inspect the scene model independently of the appearance sampled from the host.
fn look(t: &Terminal, editor: &Entity<Editor>) -> LookSection {
    editor.read_with(&t.cx, |e, _| e.record.draft.look())
}

/// A missing or empty control is a failure even when no neighbour overlaps it.
fn bounds(v: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    let b = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
    assert!(!b.is_empty(), "{id}: {b:?}");
    b
}

/// Move through the platform conversion, never inject a content-space coordinate.
fn at(v: &mut VisualTestContext, pos: Point<Pixels>) -> Point<Pixels> {
    let zoom = v.update(|w, _| w.content_zoom());
    pos.map(|p| p * zoom)
}

/// Click a named hit area or one of its two segments.
fn click(v: &mut VisualTestContext, id: &'static str, fraction: f32) {
    let b = bounds(v, id);
    let pos = at(v, point(b.left() + b.size.width * fraction, b.center().y));
    v.simulate_mouse_move(pos, None, Modifiers::none());
    v.simulate_click(pos, Modifiers::none());
    v.simulate_frame();
}

/// A page switch cannot leave Delete aimed at a hidden inspector. The same block can reopen it.
#[test]
fn appearance_clears_the_block_and_delete_has_no_target() {
    run(
        concat!(
            module_path!(),
            "::appearance_clears_the_block_and_delete_has_no_target"
        ),
        |t| {
            let (editor, mut v) = enter(t, SIZE);
            take_sent_core_commands();
            click(&mut v, "editor-block-Orders", 0.5);
            t.settle();
            bounds(&mut v, "editor-back");
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            bounds(&mut v, "editor-appearance");
            v.simulate_keystrokes("delete");
            t.settle();
            editor.read_with(&t.cx, |e, _| {
                assert!(e.selected.is_none());
                assert_eq!(e.record.draft.view().dock.panel_names(), ["Orders", "Log"]);
                assert!(!e.record.draft.can_undo());
            });
            click(&mut v, "editor-block-Orders", 0.5);
            t.settle();
            bounds(&mut v, "editor-back");
            assert!(v.debug_bounds("editor-appearance").is_none());
            assert_eq!(
                editor
                    .read_with(&t.cx, |e, _| e.selected.clone())
                    .as_deref(),
                Some("Orders")
            );
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// The tab gap and the divider consume common-scale pixels even at opposite workspace zooms.
#[test]
fn appearance_page_spacing_ignores_the_workspace_zoom() {
    run(
        concat!(
            module_path!(),
            "::appearance_page_spacing_ignores_the_workspace_zoom"
        ),
        |t| {
            let (_, mut v) = enter(t, [2600., 1300.]);
            click(&mut v, "moon-tab:2", 0.5);
            for percent in [50, 200] {
                edit(t, EditOp::Look(LookSection::new(None, Some(percent))));
                let zoom = percent as f32 / 100.;
                visible(t, t.window, UiThemeMode::Light, zoom);
                let pane = bounds(&mut v, "editor-pane");
                let page = bounds(&mut v, "editor-page");
                let first = bounds(&mut v, "moon-tab:0");
                let second = bounds(&mut v, "moon-tab:1");
                let third = bounds(&mut v, "moon-tab:2");
                assert!(((second.left() - first.right()) * zoom - px(2.)).abs() <= px(0.5));
                assert!(((third.left() - second.right()) * zoom - px(2.)).abs() <= px(0.5));
                assert!(third.right() <= pane.right());
                assert!(((page.left() - pane.left()) * zoom - px(1.)).abs() <= px(0.5));
            }
        },
    );
}

/// Wheel over the page gutter, so a hovered slider cannot intercept the scroll.
fn reach(v: &mut VisualTestContext, id: &'static str) {
    let page = bounds(v, "editor-page");
    let b = bounds(v, id);
    if b.top() < page.top() || b.bottom() > page.bottom() {
        let zoom = v.update(|w, _| w.content_zoom());
        let position = at(v, point(page.left() + px(9.), page.center().y));
        v.simulate_mouse_move(position, None, Modifiers::none());
        v.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), (page.center().y - b.center().y) * zoom)),
            ..Default::default()
        });
        v.simulate_frame();
    }
    let b = bounds(v, id);
    assert!(
        b.top() >= page.top() - px(1.)
            && b.bottom() <= page.bottom() + px(1.)
            && b.left() >= page.left()
            && b.right() <= page.right(),
        "{id}: {b:?} outside {page:?}"
    );
}

/// First taking a shared thumb pins a choice even at the same percentage. A cancelled
/// excursion must leave the abandoned redo and the previously remembered pick alone.
#[test]
fn shared_slider_takes_ownership_once_and_escape_restores_the_choice() {
    run(
        concat!(
            module_path!(),
            "::shared_slider_takes_ownership_once_and_escape_restores_the_choice"
        ),
        |t| {
            let (editor, mut v) = enter(t, [2100., 1300.]);
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            take_sent_core_commands();
            for cancel in [false, true] {
                let track = bounds(&mut v, "editor-scale-slider");
                let p = |x: f32| point(track.left() + track.size.width * x, track.center().y);
                v.simulate_mouse_move(p(1. / 3.), None, Modifiers::none());
                v.simulate_mouse_down(p(1. / 3.), LEFT, Modifiers::none());
                t.settle();
                assert_eq!(look(t, &editor), LookSection::new(None, Some(100)));
                let end = if cancel { 0.1 } else { 0.5 };
                for x in [0.85, 0.2, end] {
                    v.simulate_mouse_move(p(x), LEFT, Modifiers::none());
                    t.settle();
                }
                if cancel {
                    v.simulate_keystrokes("escape");
                    t.settle();
                }
                v.simulate_mouse_up(p(end), LEFT, Modifiers::none());
                t.settle();
                if !cancel {
                    assert_eq!(look(t, &editor), LookSection::new(None, Some(125)));
                    v.simulate_keystrokes("ctrl-z");
                    t.settle();
                }
                assert_eq!(look(t, &editor), LookSection::default());
                assert!(editor.read_with(&t.cx, |e, _| !e.record.draft.can_undo()
                    && e.record.draft.can_redo()));
                visible(t, t.window, UiThemeMode::Light, 1.);
            }
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            assert_eq!(look(t, &editor), LookSection::new(None, Some(125)));
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Traversal alone preserves inheritance. Activation, arrows and Undo use the same
/// history as pointer edits and remain confined to the edited workspace.
#[test]
fn appearance_keyboard_chooses_dimmed_cards_and_moves_the_shared_thumb() {
    run(
        concat!(
            module_path!(),
            "::appearance_keyboard_chooses_dimmed_cards_and_moves_the_shared_thumb"
        ),
        |t| {
            let (editor, mut v) = enter(t, [2100., 1300.]);
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            take_sent_core_commands();
            let mut key = |t: &mut Terminal, keys: &str| {
                v.simulate_keystrokes(keys);
                t.settle();
                look(t, &editor)
            };
            assert_eq!(key(t, "tab"), LookSection::default());
            for mode in [
                UiThemeMode::Light,
                UiThemeMode::Graphite,
                UiThemeMode::Dark,
                UiThemeMode::Obsidian,
            ] {
                assert_eq!(key(t, "tab"), LookSection::default());
                assert_eq!(key(t, "enter"), LookSection::new(Some(mode), None));
                assert_eq!(key(t, "ctrl-z"), LookSection::default());
            }
            assert_eq!(key(t, "tab"), LookSection::default());
            assert_eq!(key(t, "tab"), LookSection::default());
            assert_eq!(key(t, "right"), LookSection::new(None, Some(105)));
            assert_eq!(key(t, "ctrl-z"), LookSection::default());
            assert_eq!(key(t, "left"), LookSection::new(None, Some(95)));
            assert_eq!(key(t, "ctrl-z"), LookSection::default());
            assert_eq!(key(t, "space"), LookSection::new(None, Some(100)));
            assert_eq!(key(t, "shift-tab"), LookSection::new(None, Some(100)));
            assert_eq!(key(t, "space"), LookSection::default());
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// At 547 by 303 content pixels every inherited choice still fits, commits in one
/// step and returns to the common appearance on Undo without issuing a command.
#[test]
fn preset_look_minimum_window_in_every_language() {
    run(
        concat!(
            module_path!(),
            "::preset_look_minimum_window_in_every_language"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
            VisualTestContext::from_window(t.window.into(), &t.cx).update(|w, c| {
                MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    c,
                );
                w.set_content_zoom(2., c);
            });
            let (editor, mut v) = enter(t, [1094., 606.]);
            assert_eq!(v.update(|w, _| w.viewport_size()), size(px(547.), px(303.)));
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            take_sent_core_commands();
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                t.settle();
                let pane = bounds(&mut v, "editor-pane");
                assert_eq!(pane.size.width, px(260.));
                for id in [
                    "editor-theme-source",
                    "editor-theme-card-light",
                    "editor-theme-card-graphite",
                    "editor-theme-card-dark",
                    "editor-theme-card-obsidian",
                    "editor-scale-source",
                    "editor-scale-slider",
                    "editor-scale-value",
                ] {
                    reach(&mut v, id);
                    let expected = match id {
                        "editor-theme-card-light" => {
                            LookSection::new(Some(UiThemeMode::Light), None)
                        }
                        "editor-theme-card-graphite" => {
                            LookSection::new(Some(UiThemeMode::Graphite), None)
                        }
                        "editor-theme-card-dark" => LookSection::new(Some(UiThemeMode::Dark), None),
                        "editor-theme-card-obsidian" => {
                            LookSection::new(Some(UiThemeMode::Obsidian), None)
                        }
                        "editor-scale-slider" => LookSection::new(None, Some(150)),
                        _ => continue,
                    };
                    click(&mut v, id, 0.66);
                    t.settle();
                    assert_eq!(look(t, &editor), expected, "{lang:?} {id}");
                    v.simulate_keystrokes("ctrl-z");
                    t.settle();
                    assert_eq!(look(t, &editor), LookSection::default());
                }
                assert_eq!(look(t, &editor), LookSection::default());
                assert!(!editor.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            }
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// A delayed GPUI tooltip must recover the trigger's scope, even after the owning
/// workspace switched to the opposite palette and doubled its content zoom.
#[test]
fn preset_look_strip_and_pane_tooltips_use_the_common_appearance() {
    run(
        concat!(
            module_path!(),
            "::preset_look_strip_and_pane_tooltips_use_the_common_appearance"
        ),
        |t| {
            use crate::panels::common::take_tooltip_look;
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(2400.), px(1400.)));
            t.choose(&PresetId::builtin("arbitrage"));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(200))),
            );
            visible(t, t.window, UiThemeMode::Obsidian, 2.);
            for (trigger, tip) in [
                ("editor-name", "value-tooltip:Arbitrage"),
                ("editor-card-ChartTabs", "value-tooltip:Chart"),
            ] {
                let target = bounds(&mut v, trigger).center();
                let hit = at(&mut v, target);
                let _ = take_tooltip_look();
                v.simulate_mouse_move(hit, None, Modifiers::none());
                t.settle();
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(900));
                t.settle();
                bounds(&mut v, tip);
                assert_eq!(
                    take_tooltip_look(),
                    Some((MoonPalette::LIGHT, 1.)),
                    "{trigger}"
                );
            }
        },
    );
}

/// A scrolled page must keep both the track and its percentage under a held native pointer.
#[test]
fn scrolled_appearance_anchors_the_drag_between_opposite_zooms() {
    run(
        concat!(
            module_path!(),
            "::scrolled_appearance_anchors_the_drag_between_opposite_zooms"
        ),
        |t| {
            VisualTestContext::from_window(t.window.into(), &t.cx).update(|w, c| {
                MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    c,
                );
                w.set_content_zoom(2., c);
            });
            let (editor, mut v) = enter(t, [1094., 606.]);
            click(&mut v, "moon-tab:2", 0.5);
            reach(&mut v, "editor-scale-source");
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(200));
            reach(&mut v, "editor-scale-slider");
            let track = bounds(&mut v, "editor-scale-slider");
            let value = bounds(&mut v, "editor-scale-value");
            let position = |x| {
                point(
                    (track.left() + track.size.width * x) * 2.,
                    track.center().y * 2.,
                )
            };
            v.simulate_mouse_move(position(0.99), None, Modifiers::none());
            v.simulate_mouse_down(position(0.99), LEFT, Modifiers::none());
            for x in [0.7, 0.3, 0.01, 0.55, 0.01] {
                v.simulate_mouse_move(position(x), LEFT, Modifiers::none());
                t.settle();
                let page = bounds(&mut v, "editor-page");
                for (id, original) in [
                    ("editor-scale-slider", track),
                    ("editor-scale-value", value),
                ] {
                    let drawn = bounds(&mut v, id);
                    assert!(
                        drawn.top() >= page.top() && drawn.bottom() <= page.bottom(),
                        "{id} {drawn:?} in {page:?}"
                    );
                    let actual = at(&mut v, drawn.center());
                    assert!(
                        (actual.y - original.center().y * 2.).abs() <= px(2.),
                        "{id}: {actual:?} at {x}"
                    );
                    assert!(
                        (actual.x - original.center().x * 2.).abs() <= px(2.),
                        "{id}: {actual:?} at {x}"
                    );
                }
            }
            v.simulate_mouse_up(position(0.01), LEFT, Modifiers::none());
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(50));
            let page = bounds(&mut v, "editor-page");
            assert!(page.contains(&bounds(&mut v, "editor-scale-slider").center()));
            v.simulate_keystrokes("ctrl-z");
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(200));
        },
    );
}

/// Move a real thumb across several ticks. The pane must remain stationary during the drag.
#[test]
fn preset_look_clicks_slider_undo_and_independent_inheritance() {
    run(
        concat!(
            module_path!(),
            "::preset_look_clicks_slider_undo_and_independent_inheritance"
        ),
        |t| {
            let (editor, mut v) = enter(t, [2100., 1300.]);
            take_sent_core_commands();
            click(&mut v, "moon-tab:2", 0.5);
            click(&mut v, "editor-theme-source", 0.8);
            click(&mut v, "editor-theme-card-obsidian", 0.5);
            t.settle();
            visible(t, t.window, UiThemeMode::Obsidian, 1.);
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(100));
            let track = bounds(&mut v, "editor-scale-slider");
            let p = |x: f32| point(track.left() + track.size.width * x, track.center().y);
            let start = p(1. / 3.);
            v.simulate_mouse_move(start, None, Modifiers::none());
            v.simulate_mouse_down(start, LEFT, Modifiers::none());
            for x in [0.42, 0.56, 0.7, 0.86] {
                v.simulate_mouse_move(p(x), LEFT, Modifiers::none());
                t.settle();
            }
            v.simulate_mouse_up(p(0.86), LEFT, Modifiers::none());
            t.settle();
            let percent = look(t, &editor).scale().unwrap();
            assert!((170..=185).contains(&percent), "drag ended at {percent}%");
            let end = bounds(&mut v, "editor-scale-slider");
            let painted = at(&mut v, end.center());
            assert!((painted.x - track.center().x).abs() <= px(2.));
            click(&mut v, "editor-undo", 0.5);
            t.settle();
            assert_eq!(
                look(t, &editor),
                LookSection::new(Some(UiThemeMode::Obsidian), Some(100))
            );
            click(&mut v, "editor-redo", 0.5);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(percent));
            click(&mut v, "editor-theme-source", 0.15);
            t.settle();
            visible(t, t.window, UiThemeMode::Light, percent as f32 / 100.);
            click(&mut v, "editor-scale-source", 0.15);
            t.settle();
            assert_eq!(look(t, &editor), LookSection::default());
            visible(t, t.window, UiThemeMode::Light, 1.);
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// One coalesced movement can land beyond the whole pane. Undo and Delete are inert until
/// release. Cancelling by key or losing focus restores the press, including the redo branch.
#[test]
fn preset_look_slider_tracks_a_fast_exit_and_cancels_with_the_editor() {
    run(
        concat!(
            module_path!(),
            "::preset_look_slider_tracks_a_fast_exit_and_cancels_with_the_editor"
        ),
        |t| {
            let (editor, mut v) = enter(t, [2100., 1300.]);
            click(&mut v, "moon-tab:2", 0.5);
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            take_sent_core_commands();
            for cancel in [None, Some("escape"), Some("deactivate")] {
                v.update(|w, _| w.activate_window());
                t.settle();
                let track = bounds(&mut v, "editor-scale-slider");
                let pane = bounds(&mut v, "editor-pane");
                let start = at(
                    &mut v,
                    point(track.left() + track.size.width / 3., track.center().y),
                );
                let outside = at(&mut v, point(pane.left() - px(200.), track.center().y));
                v.simulate_mouse_move(start, None, Modifiers::none());
                v.simulate_mouse_down(start, LEFT, Modifiers::none());
                v.simulate_mouse_move(outside, LEFT, Modifiers::none());
                t.settle();
                assert_eq!(look(t, &editor).scale(), Some(50));
                v.simulate_keystrokes("ctrl-z delete");
                t.settle();
                assert_eq!(look(t, &editor).scale(), Some(50));
                match cancel {
                    Some("escape") => v.simulate_keystrokes("escape"),
                    Some(_) => v.deactivate_window(),
                    None => {}
                }
                t.settle();
                v.simulate_mouse_up(outside, LEFT, Modifiers::none());
                t.settle();
                if cancel.is_none() {
                    assert_eq!(look(t, &editor).scale(), Some(50));
                    v.simulate_keystrokes("ctrl-z");
                    t.settle();
                }
                assert_eq!(look(t, &editor).scale(), Some(100));
                assert!(editor.read_with(&t.cx, |e, _| e.record.draft.can_redo()));
            }
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// A theme install from a separate settings window moves the inherited thumb without
/// creating a draft step. An explicit choice must survive the next such install.
#[test]
fn preset_look_thumb_follows_only_an_inherited_scale() {
    run(
        concat!(
            module_path!(),
            "::preset_look_thumb_follows_only_an_inherited_scale"
        ),
        |t| {
            let opened = std::rc::Rc::new(std::cell::RefCell::new(None));
            let seen = opened.clone();
            let _watch = t.cx.update(|cx| {
                cx.observe_new::<moon_ui::MoonSliderState>(move |_, _, cx| {
                    *seen.borrow_mut() = Some(cx.weak_entity());
                })
            });
            let (editor, mut v) = enter(t, [2700., 1500.]);
            click(&mut v, "moon-tab:2", 0.5);
            let thumb = opened
                .borrow()
                .as_ref()
                .expect("slider")
                .upgrade()
                .expect("active slider");
            let install = |t: &mut Terminal, zoom| {
                t.cx.update(|c| {
                    MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        c,
                    )
                });
                t.settle();
            };
            install(t, 1.25);
            assert_eq!(thumb.read_with(&t.cx, |s, _| s.value().end()), 125.);
            install(t, 1.23);
            assert_eq!(thumb.read_with(&t.cx, |s, _| s.value().end()), 123.);
            assert!(!editor.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            install(t, 0.75);
            assert_eq!(look(t, &editor).scale(), Some(125));
            assert_eq!(thumb.read_with(&t.cx, |s, _| s.value().end()), 125.);
            click(&mut v, "editor-scale-source", 0.15);
            t.settle();
            assert_eq!(thumb.read_with(&t.cx, |s, _| s.value().end()), 75.);
        },
    );
}

/// Price a clipped name against the header that was actually painted. A change to the
/// available width must clear the local notice before another gesture starts.
#[test]
fn preset_look_slider_stops_when_fixed_controls_run_out_of_room() {
    run(
        concat!(
            module_path!(),
            "::preset_look_slider_stops_when_fixed_controls_run_out_of_room"
        ),
        |t| {
            let (editor, mut v) = limit::narrow(t);
            take_sent_core_commands();
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            let chosen = limit::painted(t, &editor, &mut v);
            let narrow = v.update(|w, _| w.bounds().size);
            // A resize alone must retire the refusal, wherever it was displayed.
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            assert!(v.debug_bounds("editor-trouble").is_none());
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            assert_eq!(look(t, &editor).scale(), Some(chosen));
            v.simulate_resize(narrow);
            t.settle();
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            assert_eq!(limit::painted(t, &editor, &mut v), chosen);
            let notice = bounds(&mut v, "editor-scale-limit");
            let page = bounds(&mut v, "editor-page");
            let slider = bounds(&mut v, "editor-scale-slider");
            assert!(notice.top() >= page.top() && notice.bottom() <= slider.top());
            assert!(v.debug_bounds("editor-trouble").is_none());
            click(&mut v, "editor-scale-slider", 0.01);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(50));
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            assert_eq!(limit::painted(t, &editor, &mut v), chosen);
            bounds(&mut v, "editor-scale-limit");
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(200));
            assert!(v.debug_bounds("editor-trouble").is_none());
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Vary both scales. The scene and its gutter track the host, the strip and pane track
/// the application, and the final allocation must match the painted target under the pointer.
#[test]
fn preset_look_drop_target_at_every_common_and_own_zoom() {
    run(
        concat!(
            module_path!(),
            "::preset_look_drop_target_at_every_common_and_own_zoom"
        ),
        |t| {
            let (editor, mut v) = enter(t, [3600., 1800.]);
            take_sent_core_commands();
            for common in [0.5, 1., 2.] {
                t.cx.update(|c| {
                    MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            common,
                        ),
                        c,
                    )
                });
                for percent in [50, 100, 200] {
                    let zoom = percent as f32 / 100.;
                    let surfaces = &crate::shell::editor::tests::CHROME;
                    surfaces.set([None; 2]);
                    edit(
                        t,
                        EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(percent))),
                    );
                    visible(t, t.window, UiThemeMode::Obsidian, zoom);
                    assert_eq!(surfaces.get(), [Some(MoonPalette::LIGHT); 2]);
                    let pane = bounds(&mut v, "editor-pane");
                    let bar = bounds(&mut v, "editor-strip");
                    assert!((pane.size.width.as_f32() * zoom - 312. * common).abs() <= 2.);
                    assert!((bar.size.height.as_f32() * zoom - 40. * common).abs() <= 2.);
                    let grip = bounds(&mut v, "editor-pane-grip").center();
                    let start = at(&mut v, grip);
                    let to = start - point(px(34. * common), px(0.));
                    v.simulate_mouse_move(start, None, Modifiers::none());
                    v.simulate_mouse_down(start, LEFT, Modifiers::none());
                    v.simulate_mouse_move(to, LEFT, Modifiers::none());
                    t.settle();
                    let after = bounds(&mut v, "editor-pane");
                    assert!((after.size.width.as_f32() * zoom - 346. * common).abs() <= 2.);
                    v.simulate_mouse_move(start, LEFT, Modifiers::none());
                    v.simulate_mouse_up(start, LEFT, Modifiers::none());
                    t.settle();
                    let divider = bounds(&mut v, "editor-gap-0");
                    let from = at(&mut v, divider.center());
                    let to = from + point(px(45. * zoom), px(0.));
                    v.simulate_mouse_move(from, None, Modifiers::none());
                    v.simulate_mouse_down(from, LEFT, Modifiers::none());
                    v.simulate_mouse_move(to, LEFT, Modifiers::none());
                    v.simulate_mouse_up(to, LEFT, Modifiers::none());
                    t.settle();
                    let moved = bounds(&mut v, "editor-gap-0");
                    assert!((moved.center().x - divider.center().x - px(45.)).abs() <= px(1.));
                    editor.update(&mut t.cx, Editor::undo);
                    t.settle();
                    let source = bounds(&mut v, "editor-block-Log");
                    let target = bounds(&mut v, "editor-block-Orders");
                    let drop = point(target.center().x, target.bottom() - px(32.));
                    let from = at(&mut v, source.center());
                    let to = at(&mut v, drop);
                    v.simulate_mouse_move(from, None, Modifiers::none());
                    v.simulate_mouse_down(from, LEFT, Modifiers::none());
                    v.simulate_mouse_move(to, LEFT, Modifiers::none());
                    v.simulate_frame();
                    let highlight = bounds(&mut v, "editor-highlight");
                    assert!(highlight.contains(&drop));
                    v.simulate_mouse_up(to, LEFT, Modifiers::none());
                    t.settle();
                    assert_eq!(bounds(&mut v, "editor-block-Log"), highlight);
                    editor.update(&mut t.cx, Editor::undo);
                    t.settle();
                    assert_eq!(bounds(&mut v, "editor-block-Log"), source);
                }
            }
            assert!(take_sent_core_commands().is_empty());
        },
    );
}
