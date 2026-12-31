//! Price the final controls without deriving an expectation from either fitter.

use super::*;
use crate::controls::toolbar::SCALE_PROBES;

const NARROW: f32 = 360.;

/// A long name and an offered update both shorten between 50% and the last usable tick.
pub(super) fn narrow(t: &mut Terminal) -> (Entity<Editor>, VisualTestContext) {
    let (editor, mut v) = enter(t, [2400., 1300.]);
    t.backend.update(&mut t.cx, |b, c| {
        let before = b.config.servers.clone();
        for (i, server) in b.config.servers.iter_mut().enumerate() {
            server.name = format!("CORE_WITH_A_VERY_LONG_DISPLAY_NAME_{i:02}");
        }
        b.sessions_reconcile(&before, c);
    });
    act(t, |s, _, c| {
        s.updater.update(c, |u, c| {
            u.offer_for_layout();
            c.notify();
        })
    });
    editor.update(&mut t.cx, |e, cx| {
        e.rename("A workspace with a long title".into(), cx)
    });
    click(&mut v, "moon-tab:2", 0.5);
    click(&mut v, "editor-scale-source", 0.8);
    t.settle();
    v.simulate_resize(size(px(NARROW), px(1300.)));
    t.settle();
    (editor, v)
}

/// A choice made directly on the slider is a real edit at the last usable tick.
pub(super) fn painted(t: &Terminal, editor: &Entity<Editor>, v: &mut VisualTestContext) -> u16 {
    let chosen = painted_preview(v);
    assert_eq!(look(t, editor).scale(), Some(chosen));
    chosen
}

/// Read the host independently of the journal. Taffy can round an edge by half a
/// logical pixel at non-integral zoom, including next to the native window controls.
fn painted_preview(v: &mut VisualTestContext) -> u16 {
    let (width, zoom) = v.update(|w, _| (w.bounds().size.width.as_f32(), w.content_zoom()));
    let chosen = (zoom * 100.).round() as u16;
    assert_eq!(width, NARROW);
    assert_eq!(zoom, chosen as f32 / 100.);
    assert!(
        (50..200).contains(&chosen) && chosen.is_multiple_of(5),
        "selected {chosen}%"
    );
    let right = px(width / zoom + 0.5);
    let preset = bounds(v, "header-preset-pill");
    let core = bounds(v, "core");
    let update = bounds(v, "terminal-update");
    let overflow = bounds(v, "folded-launchers");
    for face in [preset, core, update, overflow] {
        assert!(
            face.left() >= px(0.) && face.right() <= right,
            "{chosen}%: {face:?}, edge {right:?}"
        );
    }
    assert!(core.right() <= update.left());
    if crate::design::show_custom_window_controls() {
        let buttons = bounds(v, "window-controls");
        assert!(
            preset.right() <= buttons.left() && buttons.right() <= right,
            "{preset:?} {buttons:?}"
        );
    }
    chosen
}

/// Show a real emulator tag beside the active core and the version offer.
fn offered(t: &mut Terminal) -> (Entity<Editor>, VisualTestContext) {
    let (editor, view) = narrow(t);
    t.backend.update(&mut t.cx, |b, cx| {
        b.set_active_trade_core(GROUP, 1);
        let mut settings = fixtures::client_settings(false, "");
        settings.emu_mode = true;
        b.session
            .store_mut()
            .core_mut(1)
            .expect("active core")
            .client_settings = Some(settings);
        cx.notify();
    });
    t.settle();
    (editor, view)
}

/// The source selector makes one request. A later slider press must find no extra room.
#[test]
fn remembered_zoom_from_half_scale_uses_the_compact_header() {
    run(
        concat!(
            module_path!(),
            "::remembered_zoom_from_half_scale_uses_the_compact_header"
        ),
        |t| {
            let (editor, mut v) = offered(t);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(200));
            t.cx.update(|cx| {
                MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 0.5),
                    cx,
                )
            });
            t.settle();
            click(&mut v, "editor-scale-source", 0.15);
            t.settle();
            v.simulate_resize(size(px(600.), px(1300.)));
            t.settle();
            assert_eq!(look(t, &editor).scale(), None);
            assert_eq!(v.update(|w, _| w.content_zoom()), 0.5);
            let full = bounds(&mut v, "terminal-update").size.width;
            click(&mut v, "editor-scale-source", 0.8);
            t.settle();
            let recalled = look(t, &editor).scale().expect("remembered zoom");
            assert!(bounds(&mut v, "terminal-update").size.width < full);
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            assert_eq!(
                look(t, &editor).scale(),
                Some(recalled),
                "a second request found more room"
            );
        },
    );
}

/// A single jump from the widest faces must reach the same tick as repeated attempts.
#[test]
fn candidate_zoom_prices_its_own_captions() {
    run(
        concat!(module_path!(), "::candidate_zoom_prices_its_own_captions"),
        |t| {
            let (editor, mut v) = offered(t);
            // At 50% these widths show the update text even at the default font
            // adjustment. The same offer must turn into an icon at the final tick.
            for width in [600., 720., 1094.] {
                v.simulate_resize(size(px(width), px(1300.)));
                t.settle();
                click(&mut v, "editor-scale-slider", 0.01);
                t.settle();
                assert_eq!(look(t, &editor).scale(), Some(50));
                let long = bounds(&mut v, "terminal-update").size.width;
                let full_name = bounds(&mut v, "core").size.width;
                let track = bounds(&mut v, "editor-scale-slider");
                let position = at(
                    &mut v,
                    point(track.left() + track.size.width * 0.99, track.center().y),
                );
                v.simulate_mouse_move(position, None, Modifiers::none());
                // Release samples again. Observe the first request before it can
                // benefit from a narrower caption at the intermediate zoom.
                v.simulate_mouse_down(position, LEFT, Modifiers::none());
                let jumped = look(t, &editor).scale().expect("requested maximum");
                t.settle();
                v.simulate_mouse_up(position, LEFT, Modifiers::none());
                t.settle();
                assert_eq!(
                    look(t, &editor).scale(),
                    Some(jumped),
                    "release admitted a second tick at {width}px"
                );
                let short = bounds(&mut v, "terminal-update").size.width;
                let clipped_name = bounds(&mut v, "core").size.width;
                assert!(
                    clipped_name < full_name,
                    "core at {width}px: {clipped_name:?} {full_name:?}"
                );
                assert!(
                    short < long,
                    "update widths at {width}px and {jumped}%: {short:?} {long:?}"
                );
                if width == 1094. {
                    assert_eq!(jumped, 200);
                }
                for _ in 0..3 {
                    click(&mut v, "editor-scale-slider", 0.99);
                    t.settle();
                    assert_eq!(
                        look(t, &editor).scale(),
                        Some(jumped),
                        "a second request found more room at {width}px"
                    );
                }
            }
        },
    );
}

/// A custom scale prices each mandatory control in the row where it now lives.
#[test]
fn moved_sizes_and_stops_fit_the_header_before_and_after_done() {
    use moon_core::config::presets::{
        edit::bars::{BarOp, Source},
        sections::bars::{BarId, PlaceId},
    };
    run(
        concat!(
            module_path!(),
            "::moved_sizes_and_stops_fit_the_header_before_and_after_done"
        ),
        |t| {
            let (editor, mut v) = offered(t);
            v.simulate_resize(size(px(620.), px(1300.)));
            t.settle();
            for (key, row, index) in [
                ("header.core", BarId::Trading, 0),
                ("trading.size_buttons", BarId::Header, 3),
                ("trading.stop_loss", BarId::Header, 4),
            ] {
                edit(
                    t,
                    EditOp::Bars(BarOp::Place {
                        source: Source::Move(PlaceId(key.into())),
                        row,
                        index,
                    }),
                );
            }
            t.settle();
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            let scale = look(t, &editor).scale().expect("explicit zoom");
            let check = |v: &mut VisualTestContext| {
                let sizes = bounds(v, "header-place:trading.size_buttons");
                let stop = bounds(v, "header-place:trading.stop_loss");
                let update = bounds(v, "terminal-update");
                let core = bounds(v, "trade-place:header.core");
                let (zoom, right) = v.update(|w, _| (w.content_zoom(), w.viewport_size().width));
                assert_eq!(zoom, scale as f32 / 100.);
                // Odd and even physical heights can put their centres half a pixel apart.
                assert!((sizes.center().y - stop.center().y).abs() * zoom <= px(0.501));
                assert!((sizes.center().y - update.center().y).abs() <= px(1.));
                assert!(sizes.right() <= stop.left() && stop.right() <= update.left());
                assert!(core.top() >= sizes.bottom() && core.left() >= px(0.));
                assert!(core.right() <= right && update.right() <= right);
            };
            check(&mut v);
            t.with_shell(save);
            let _ = load(t);
            t.settle();
            check(&mut v);
        },
    );
}

/// Strip failures have their own lifetime and must never suppress or replace this explanation.
#[test]
fn scale_refusal_survives_write_and_name_errors() {
    run(
        concat!(
            module_path!(),
            "::scale_refusal_survives_write_and_name_errors"
        ),
        |t| {
            let (editor, mut v) = narrow(t);
            for issue in [
                Issue::Write,
                Issue::Name(NameIssue::Taken {
                    free: "Available name".into(),
                }),
            ] {
                editor.update(&mut t.cx, |e, c| {
                    e.issue = Some(issue);
                    c.notify();
                });
                t.settle();
                click(&mut v, "editor-scale-slider", 0.99);
                t.settle();
                bounds(&mut v, "editor-trouble");
                bounds(&mut v, "editor-scale-limit");
                click(&mut v, "editor-scale-slider", 0.01);
                t.settle();
                bounds(&mut v, "editor-trouble");
                assert!(v.debug_bounds("editor-scale-limit").is_none());
            }
        },
    );
}

/// An ordinary editor should paint the row only once. Turning inheritance off makes
/// the extra measurement necessary even while the block library is open.
#[test]
fn only_appearance_or_an_owned_scale_probes_the_toolbar() {
    run(
        concat!(
            module_path!(),
            "::only_appearance_or_an_owned_scale_probes_the_toolbar"
        ),
        |t| {
            SCALE_PROBES.set(0);
            let (_, mut v) = enter(t, SIZE);
            t.settle();
            assert_eq!(SCALE_PROBES.get(), 0);
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            assert!(SCALE_PROBES.get() > 0);
            click(&mut v, "moon-tab:0", 0.5);
            t.settle();
            SCALE_PROBES.set(0);
            v.simulate_resize(size(px(1800.), px(1100.)));
            t.settle();
            assert_eq!(SCALE_PROBES.get(), 0);
            edit(t, EditOp::Look(LookSection::new(None, Some(125))));
            assert!(SCALE_PROBES.get() > 0);
        },
    );
}

/// Resizing is not a history operation. The journal must also survive a restart at the
/// narrow size without forgetting the user's last choice on the larger monitor.
#[test]
fn temporary_narrowing_preserves_the_zoom_and_its_history() {
    run(
        concat!(
            module_path!(),
            "::temporary_narrowing_preserves_the_zoom_and_its_history"
        ),
        |t| {
            let (editor, mut v) = narrow(t);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            edit(t, EditOp::Look(LookSection::new(None, Some(75))));
            edit(t, EditOp::Look(LookSection::new(None, Some(200))));
            visible(t, t.window, UiThemeMode::Light, 2.);
            v.simulate_resize(size(px(NARROW), px(1300.)));
            t.settle();
            painted_preview(&mut v);
            bounds(&mut v, "editor-scale-limit");
            let journal = load(t);
            let id = journal.active(GROUP, PresetMode::Manual);
            let kept = journal
                .drafts
                .get_in(&id, PresetMode::Manual, GROUP)
                .expect("kept draft");
            assert_eq!(kept.record.draft.look().scale(), Some(200));
            assert_eq!(look(t, &editor).scale(), Some(200));
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            visible(t, t.window, UiThemeMode::Light, 2.);
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            editor.update(&mut t.cx, |e, c| e.undo(c));
            t.settle();
            visible(t, t.window, UiThemeMode::Light, 0.75);
            editor.update(&mut t.cx, |e, c| e.redo(c));
            t.settle();
            visible(t, t.window, UiThemeMode::Light, 2.);
        },
    );
}

/// Reveal a new refusal once, then let the trader scroll back to the theme cards.
#[test]
fn a_theme_click_after_a_scale_refusal_keeps_the_scroll_position() {
    run(
        concat!(
            module_path!(),
            "::a_theme_click_after_a_scale_refusal_keeps_the_scroll_position"
        ),
        |t| {
            let (editor, mut v) = narrow(t);
            click(&mut v, "editor-theme-source", 0.8);
            t.settle();
            v.simulate_resize(size(px(NARROW), px(420.)));
            t.settle();
            reach(&mut v, "editor-scale-slider");
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            let page = bounds(&mut v, "editor-page");
            let notice = bounds(&mut v, "editor-scale-limit");
            assert!(page.contains(&notice.center()));
            let card = "editor-theme-card-graphite";
            assert!(!page.contains(&bounds(&mut v, card).center()));
            reach(&mut v, card);
            t.settle();
            let before = bounds(&mut v, card);
            click(&mut v, card, 0.5);
            t.settle();
            assert_eq!(look(t, &editor).theme(), Some(UiThemeMode::Graphite));
            assert_eq!(bounds(&mut v, card), before);
            assert!(!page.contains(&bounds(&mut v, "editor-scale-limit").center()));
        },
    );
}

/// A refused Done must leave the page with the reason in front, even if the user
/// was inspecting a block. Making room permits the same draft to be saved unchanged.
#[test]
fn done_below_the_minimum_opens_appearance_from_blocks() {
    run(
        concat!(
            module_path!(),
            "::done_below_the_minimum_opens_appearance_from_blocks"
        ),
        |t| {
            let (editor, mut v) = narrow(t);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            edit(t, EditOp::Look(LookSection::new(None, Some(125))));
            click(&mut v, "editor-block-Orders", 0.5);
            t.settle();
            bounds(&mut v, "editor-back");
            // Leave room for the 260-unit inspector at common zoom while even the
            // smallest workspace header needs more than 100 native logical pixels.
            t.cx.update(|cx| {
                MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 0.375),
                    cx,
                )
            });
            t.settle();
            v.simulate_resize(size(px(100.), px(360.)));
            t.settle();
            assert_eq!(editor.read_with(&t.cx, |e, _| e.scale.limit), None);
            assert!(v.debug_bounds("editor-appearance").is_none());
            act(t, save);
            bounds(&mut v, "editor-appearance");
            for language in Language::ALL {
                rust_i18n::set_locale(language.code());
                t.settle();
                let page = bounds(&mut v, "editor-page");
                let notice = bounds(&mut v, "editor-scale-limit");
                let slider = bounds(&mut v, "editor-scale-slider");
                let viewport = v.update(|w, _| w.viewport_size());
                assert!(notice.left() >= px(0.) && notice.right() <= viewport.width);
                assert!(notice.top() >= px(0.) && notice.bottom() <= viewport.height);
                assert!(notice.top() >= page.top() && notice.bottom() <= page.bottom());
                assert!(notice.left() >= page.left() && notice.right() <= page.right());
                assert!(notice.bottom() <= slider.top());
            }
            rust_i18n::set_locale("en");
            editor.read_with(&t.cx, |e, _| {
                assert!(e.selected.is_none() && !e.saving);
                assert_eq!(e.record.draft.look().scale(), Some(125));
            });
            assert_eq!(v.update(|w, _| w.content_zoom()), 0.5);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            visible(t, t.window, UiThemeMode::Light, 1.25);
            act(t, save);
            let saved = load(t);
            assert!(saved.drafts.is_empty());
            let id = saved.active(GROUP, PresetMode::Manual);
            let saved = saved
                .users
                .iter()
                .find(|p| p.id == id)
                .expect("saved preset");
            assert_eq!(saved.sections["look"]["scale"], 125);
        },
    );
}

/// Use a request through the real slider to identify the last reachable step in the small
/// window. Save must find that same step even when no render intervenes after Undo.
#[test]
fn done_rechecks_undo_before_the_next_render() {
    run(
        concat!(
            module_path!(),
            "::done_rechecks_undo_before_the_next_render"
        ),
        |t| {
            let (editor, mut v) = narrow(t);
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            let ceiling = painted(t, &editor, &mut v);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            edit(t, EditOp::Look(LookSection::new(None, Some(200))));
            edit(t, EditOp::Look(LookSection::new(None, Some(50))));
            v.simulate_resize(size(px(NARROW), px(1300.)));
            t.settle();
            t.with_shell(|s, w, c| {
                editor.update(c, |e, c| e.undo(c));
                assert_eq!(editor.read(c).record.draft.look().scale(), Some(200));
                save(s, w, c);
            });
            let saved = load(t);
            let id = saved.active(GROUP, PresetMode::Manual);
            let p = saved
                .users
                .iter()
                .find(|p| p.id == id)
                .expect("saved user preset");
            assert_eq!(p.sections["look"]["scale"], ceiling);
            assert_eq!(look(t, &editor).scale(), Some(ceiling));
        },
    );
}

/// The editor must not create another history step in order to correct the restored step.
#[test]
fn redo_and_kept_draft_refit_the_thumb_without_an_undo_loop() {
    run(
        concat!(
            module_path!(),
            "::redo_and_kept_draft_refit_the_thumb_without_an_undo_loop"
        ),
        |t| {
            let opened = std::rc::Rc::new(std::cell::RefCell::new(None));
            let seen = opened.clone();
            let _watch = t.cx.update(|cx| {
                cx.observe_new::<moon_ui::MoonSliderState>(move |_, _, cx| {
                    *seen.borrow_mut() = Some(cx.weak_entity());
                })
            });
            let thumb = |t: &Terminal| {
                opened
                    .borrow()
                    .as_ref()
                    .expect("slider")
                    .upgrade()
                    .expect("active slider")
                    .read_with(&t.cx, |s, _| s.value().end())
            };
            let (editor, mut v) = narrow(t);
            click(&mut v, "editor-scale-slider", 0.99);
            t.settle();
            let ceiling = painted(t, &editor, &mut v);
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            edit(t, EditOp::Look(LookSection::new(None, Some(50))));
            edit(t, EditOp::Look(LookSection::new(None, Some(200))));
            editor.update(&mut t.cx, |e, c| e.undo(c));
            t.settle();
            v.simulate_resize(size(px(NARROW), px(1300.)));
            t.settle();
            editor.update(&mut t.cx, |e, c| e.redo(c));
            t.settle();
            assert_eq!(painted_preview(&mut v), ceiling);
            assert_eq!(look(t, &editor).scale(), Some(200));
            assert_eq!(thumb(t), f32::from(ceiling));
            bounds(&mut v, "editor-scale-limit");
            editor.update(&mut t.cx, |e, c| e.undo(c));
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(50));
            assert!(v.debug_bounds("editor-scale-limit").is_none());
            v.simulate_resize(size(px(2400.), px(1300.)));
            t.settle();
            edit(t, EditOp::Look(LookSection::new(None, Some(200))));
            act(t, close);
            v.simulate_resize(size(px(NARROW), px(1300.)));
            t.settle();
            let resumed = act(t, |s, w, c| {
                open(s, Entry::Resume, w, c);
                s.editing.clone().expect("kept draft")
            });
            click(&mut v, "moon-tab:2", 0.5);
            t.settle();
            assert_eq!(painted_preview(&mut v), ceiling);
            assert_eq!(look(t, &resumed).scale(), Some(200));
            assert_eq!(thumb(t), f32::from(ceiling));
            bounds(&mut v, "editor-scale-limit");
            t.with_shell(|s, w, c| save_as(s, "Small workspace".into(), w, c));
            let saved = load(t);
            let id = saved.active(GROUP, PresetMode::Manual);
            let copy = saved.users.iter().find(|p| p.id == id).expect("saved copy");
            assert_eq!(copy.sections["look"]["scale"], ceiling);
        },
    );
}
