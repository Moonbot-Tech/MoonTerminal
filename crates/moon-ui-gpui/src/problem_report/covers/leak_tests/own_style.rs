//! Verify actual painted button ink, focus and hover at the dock clip, with no live account.

use super::*;
use crate::panels::instance::own::OwnPanel;
use gpui::{AnyWindowHandle, Hsla, KeyDownEvent, Keystroke, PlatformInput, Scene, point};
use moon_core::config::{
    KeySlot,
    presets::{
        actions::{ButtonAction, WindowAction},
        ids::BlockKind,
        library::{Button, ButtonColor, OwnBlock},
    },
};
use moon_ui::MoonPalette;

thread_local! {
    /// Only this fixture needs physical edge widths and text alpha.
    static SAMPLE: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

/// Full-size fills and edges in paint order, together with the glyph ink.
#[derive(Debug, Default)]
pub(super) struct Paint {
    borders: Vec<(Hsla, f32)>,
    fills: Vec<Hsla>,
    ink: Vec<Hsla>,
}

/// A border clipped outside the hit box is not a visible focus indication.
pub(super) fn record(scene: &Scene) {
    SAMPLE.with_borrow_mut(|probe| {
        let Some(paint) = probe else { return };
        *paint = Paint::default();
        for quad in &scene.quads {
            let bounds = quad.bounds;
            if bounds.size.width.0 < 200. || bounds.intersect(&quad.content_mask.bounds) != bounds {
                continue;
            }
            if quad.border_widths.top.0 > 0. && quad.border_color.a > 0. {
                paint
                    .borders
                    .push((quad.border_color, quad.border_widths.top.0));
            }
            if let Some(fill) = quad.background.as_solid().filter(|v| v.a > 0.) {
                paint.fills.push(fill);
            }
        }
        paint
            .ink
            .extend(scene.monochrome_sprites.iter().map(|s| s.color));
    });
}

/// Use a real dock panel with a single link, so key and pointer states come from GPUI.
fn sample(
    enabled: bool,
    color: ButtonColor,
    check: impl FnOnce(&mut HeadlessAppContext, AnyWindowHandle, MoonPalette),
) {
    let (mut app, _) = recorder(1.);
    let p = app.update(|cx| MoonPalette::active(cx));
    let handle = app
        .open_window(size(px(170.), px(52.)), |window, cx| {
            let backend = fixtures::backend_with_cores(1, cx);
            let group = "UNIT_01";
            backend.update(cx, |b, _| {
                *b.session.store_mut() = fixtures::core_store(1, 0, 0, 0, 0);
                b.group_windows
                    .insert(group.into(), window.window_handle().downcast().unwrap());
                editor::own::seed(b, "Button", 'A');
                let id = b.presets.library.entries().next().unwrap().id;
                let action = if enabled {
                    ButtonAction::Window(WindowAction::Analytics)
                } else {
                    ButtonAction::Key(KeySlot::NewLong)
                };
                Arc::make_mut(&mut b.presets.library)
                    .change(
                        id,
                        OwnBlock::Button(Button {
                            action: Some(action),
                            color,
                            label: Some("Caption".into()),
                            ..Default::default()
                        }),
                    )
                    .unwrap();
            });
            let panel = OwnPanel::first(&backend, group, BlockKind::Button, cx);
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(panel, window, cx).bordered(false))
            })
        })
        .unwrap()
        .into();
    check(&mut app, handle, p);
}

/// The headless recorder gets the exact GPUI frame, including focus and hover layers.
fn paint(app: &mut HeadlessAppContext, handle: AnyWindowHandle) -> Paint {
    SAMPLE.set(Some(Paint::default()));
    app.update_window(handle, |_, w, cx| {
        w.refresh();
        let _ = w.draw(cx);
        w.render_to_image().unwrap();
    })
    .unwrap();
    SAMPLE.take().unwrap()
}

/// The top edge must visibly change on hover and a full inner ring must survive keyboard focus.
#[test]
fn own_hover_and_keyboard_focus_survive_the_clip() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::own_hover_and_keyboard_focus_survive_the_clip"
        ),
        || {
            fixtures::on_visual_stack(|| {
                sample(true, ButtonColor::Neutral, |app, handle, p| {
                    app.update_window(handle, |_, w, cx| {
                        w.simulate_mouse_move(point(px(300.), px(60.)), cx)
                    })
                    .unwrap();
                    let rest = paint(app, handle);
                    app.update_window(handle, |_, w, cx| {
                        w.simulate_mouse_move(point(px(80.), px(20.)), cx)
                    })
                    .unwrap();
                    let hover = paint(app, handle);
                    assert_ne!(
                        rest.borders.last(),
                        hover.borders.last(),
                        "{rest:?} -> {hover:?}"
                    );
                    app.update_window(handle, |_, w, cx| {
                        w.dispatch_event(
                            PlatformInput::KeyDown(KeyDownEvent {
                                keystroke: Keystroke::parse("tab").unwrap(),
                                is_held: false,
                                prefer_character_input: false,
                            }),
                            cx,
                        );
                        w.focus_next(cx);
                    })
                    .unwrap();
                    let focus = paint(app, handle);
                    assert_eq!(
                        focus.borders.last(),
                        Some(&(gpui::rgb(p.accent).into(), 4.)),
                        "{focus:?}"
                    );
                });
            });
        },
    );
}

/// Muting the caption is sufficient. The control must not apply another opacity reduction.
#[test]
fn disabled_own_button_draws_the_full_muted_ink() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::disabled_own_button_draws_the_full_muted_ink"
        ),
        || {
            fixtures::on_visual_stack(|| {
                sample(false, ButtonColor::Red, |app, handle, p| {
                    let disabled = paint(app, handle);
                    assert!(
                        disabled.ink.contains(&gpui::rgb(p.text_muted).into()),
                        "{disabled:?}"
                    );
                })
            });
        },
    );
}

/// Two unpressed actions must remain distinguishable by their fills before hover.
#[test]
fn colored_own_buttons_are_tinted_at_rest() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::colored_own_buttons_are_tinted_at_rest"),
        || {
            fixtures::on_visual_stack(|| {
                for color in [ButtonColor::Red, ButtonColor::Amber] {
                    sample(true, color, |app, handle, p| {
                        app.update_window(handle, |_, w, cx| {
                            w.simulate_mouse_move(point(px(300.), px(60.)), cx)
                        })
                        .unwrap();
                        let rest = paint(app, handle);
                        let ink = crate::panels::own_button_block::tone(color).color(p);
                        assert!(
                            rest.fills.iter().any(|fill| fill.a > 0.
                                && fill.a < 1.
                                && (fill.h - Hsla::from(gpui::rgb(ink)).h).abs() < 0.01),
                            "{rest:?}"
                        );
                    });
                }
            });
        },
    );
}
