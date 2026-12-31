//! An order button must identify both direction and target at the allocator floor.

use super::*;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px, size,
};
use moon_core::config::presets::{
    edit::bars::{self as edit, BarOp, Source},
    sections::bars::{self, BarId, PlaceId},
};
use moon_core::config::{Language, UiThemeMode, presets::library::ButtonIcon};

/// Use the wire tests' market operations plus the account and order-setting controls.
fn trades() -> impl Iterator<Item = K> {
    use moon_core::config::{ORDER_SIZE_KEYS, SELL_PRESET_KEYS};
    [K::PanicSell, K::CancelAllBuys, K::CancelAllBuysAllCores]
        .into_iter()
        .chain(
            super::super::commands::MARKET_COMMANDS
                .iter()
                .map(|(slot, _, _)| *slot),
        )
        .chain((0..ORDER_SIZE_KEYS).map(K::OrderSize))
        .chain((0..SELL_PRESET_KEYS).map(K::SellPreset))
}

/// Distinct labels survive a change of library action, including the two split variants.
fn labelled(slot: K) -> Button {
    Button {
        label: Some(if slot == K::PanicSell {
            "Cancel Buy".into()
        } else {
            format!("{}{}", "W".repeat(32), slot.name())
        }),
        icon: Some(ButtonIcon::Star),
        ..button(slot)
    }
}

/// Mount the actual chart and More renderers next to a fixed neighbour.
struct RowSample {
    backend: Entity<crate::Backend>,
    chart: PlaceId,
    menu: PlaceId,
    folded: bool,
}

impl Render for RowSample {
    /// More supplies its own width after the normal compact form has failed to fit.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::chrome::controls::{ControlHost, draw};
        let (row, place) = if self.folded {
            (BarId::Panel("Buttons".into()), &self.menu)
        } else {
            (BarId::Chart, &self.chart)
        };
        let host = ControlHost {
            window: w.window_handle(),
            group: GROUP,
            row: &row,
            host: row.as_str(),
            place: place.as_str(),
            count: None,
            tab: None,
        };
        let drawn = draw(
            bars::OWN_BUTTON,
            host,
            &self.backend,
            None,
            moon_ui::MoonPalette::active(cx),
            cx,
        )
        .unwrap();
        let body = if self.folded {
            drawn.narrow_menu.unwrap()(176.)
        } else {
            drawn
                .folded
                .into_iter()
                .next()
                .map_or(drawn.body, |(_, face)| face)
        };
        moon_ui::h_flex()
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "sample-row".into())
                    .child(body),
            )
            .child(
                div()
                    .flex_none()
                    .size(px(20.))
                    .debug_selector(|| "next-control".into()),
            )
    }
}

/// A custom label must not substitute a different trade in the chart strip or More.
#[test]
fn trading_caption_in_rows_and_more_keeps_the_command() {
    terminal(
        concat!(
            module_path!(),
            "::trading_caption_in_rows_and_more_keeps_the_command"
        ),
        |t| {
            let link = t.backend.update(&mut t.cx, |b, _| {
                Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(labelled(K::PanicSell)))
                    .unwrap()
            });
            let mut rows = bars::derive(&|_| false, 2, 0);
            let chart = edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: BarId::Chart,
                    index: 0,
                },
                42,
            )
            .unwrap()
            .place
            .unwrap();
            let menu = edit::apply(
                &mut rows,
                &BarOp::CreatePanel {
                    name: "Buttons".into(),
                    source: Some(Source::Button(link)),
                },
                43,
            )
            .unwrap()
            .place
            .unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            let backend = t.backend.clone();
            let window =
                t.cx.open_window(size(px(1400.), px(240.)), |_, _| RowSample {
                    backend,
                    chart,
                    menu,
                    folded: false,
                });
            let mut v = VisualTestContext::from_window(window.into(), &t.cx);
            for zoom in [1., 2.] {
                v.update(|w, cx| w.set_content_zoom(zoom, cx));
                for language in Language::ALL {
                    rust_i18n::set_locale(language.code());
                    for slot in trades() {
                        let name = face(t, &button(slot)).caption;
                        t.backend.update(&mut t.cx, |b, _| {
                            Arc::make_mut(&mut b.presets.library)
                                .change(link, OwnBlock::Button(labelled(slot)))
                                .unwrap();
                        });
                        for folded in [false, true] {
                            window
                                .update(&mut t.cx, |sample, _, cx| {
                                    sample.folded = folded;
                                    cx.notify();
                                })
                                .unwrap();
                            v.simulate_frame();
                            let row = v.debug_bounds("sample-row").unwrap();
                            let command = v
                                .debug_bounds("own-command")
                                .unwrap_or_else(|| panic!("{name} missing in More={folded}"));
                            let next = v.debug_bounds("next-control").unwrap();
                            assert!(!command.is_empty() && row.intersect(&command) == command);
                            assert!(row.right() <= next.left());
                            if !folded {
                                let needed = v.update(|_, cx| {
                                    crate::design::ui_caption_text_width(cx, &name, 600.)
                                });
                                assert!(
                                    command.size.width.as_f32() + 1. >= needed,
                                    "{name}: {command:?} needs {needed}"
                                );
                            }
                        }
                    }
                }
            }
        },
    );
}

/// A misleading caption must leave the actual trade visible even without a recipient.
#[test]
fn trading_caption_in_a_block_reserves_the_next_command() {
    terminal(
        concat!(
            module_path!(),
            "::trading_caption_in_a_block_reserves_the_next_command"
        ),
        |t| {
            let custom = labelled(K::PanicSell);
            let state = face(t, &custom);
            assert_eq!(state.text(), "Cancel Buy · Panic Sell · XALPHA");
            let sample = Sample {
                button: custom,
                state,
                width: 90.,
                height: 36.,
            };
            let window = t.cx.open_window(size(px(520.), px(240.)), |_, _| sample);
            let mut v = VisualTestContext::from_window(window.into(), &t.cx);
            for zoom in [1., 2.] {
                v.update(|w, cx| w.set_content_zoom(zoom, cx));
                for language in Language::ALL {
                    rust_i18n::set_locale(language.code());
                    for slot in trades() {
                        let expected = face(t, &button(slot)).caption;
                        let custom = labelled(slot);
                        let state = face(t, &custom);
                        assert_eq!(state.command.as_ref(), Some(&expected));
                        window
                            .update(&mut t.cx, |sample, _, cx| {
                                sample.button = custom;
                                sample.state = state;
                                cx.notify();
                            })
                            .unwrap();
                        v.simulate_frame();
                        let bounds = v.debug_bounds("sample-slot").unwrap();
                        let caption = v.debug_bounds("own-button-caption").unwrap();
                        let command = v.debug_bounds("own-command").expect("visible trade");
                        assert!(caption.bottom() <= command.top(), "{caption:?} {command:?}");
                        for row in [caption, command] {
                            assert!(
                                !row.is_empty() && bounds.intersect(&row) == row,
                                "{expected}: {row:?}"
                            );
                        }
                        assert!(command.size.height <= px(14.) && caption.size.height <= px(16.));
                    }
                }
            }
            window
                .update(&mut t.cx, |sample, _, cx| {
                    sample.height = 24.;
                    sample.state.reach.clear();
                    cx.notify();
                })
                .unwrap();
            v.simulate_frame();
            assert!(v.debug_bounds("own-button-caption").is_none());
            assert!(v.debug_bounds("own-command").is_some());
        },
    );
}

/// The inspector uses the live face without a target. Give it a real resolved activation.
struct Sample {
    button: Button,
    state: ButtonState,
    width: f32,
    height: f32,
}

impl Render for Sample {
    /// An independent mask exposes overflow without relying on the dock's available width.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .h(px(self.height))
            .overflow_hidden()
            .debug_selector(|| "sample-slot".into())
            .child(crate::panels::own_button_block::face(
                "sample-face".into(),
                &self.button,
                self.state.clone(),
                None,
                cx,
            ))
    }
}

/// A split temporarily below the allocator floor needs a visible reason for disabling input.
#[test]
fn collapsed_button_tooltip_explains_how_to_enable_it() {
    terminal(
        concat!(
            module_path!(),
            "::collapsed_button_tooltip_explains_how_to_enable_it"
        ),
        |t| {
            let button = button(K::OrderSize(2));
            let state = face(t, &button);
            assert!(state.enabled());
            let sample = Sample {
                button,
                state,
                width: 65.,
                height: 24.,
            };
            let handle = t.cx.open_window(size(px(520.), px(240.)), |_, _| sample);
            let mut v = VisualTestContext::from_window(handle.into(), &t.cx);
            v.simulate_frame();
            let at = v
                .debug_bounds("own-button-disabled")
                .expect("collapsed button")
                .center();
            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_frame();
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(900));
            v.simulate_frame();
            assert!(
                v.debug_bounds(
                    "value-tooltip:Size B3 · group. Enlarge the block to use this button."
                )
                .is_some()
            );
            handle
                .update(&mut t.cx, |view, _, cx| {
                    view.width = 170.;
                    view.height = 52.;
                    cx.notify();
                })
                .unwrap();
            v.simulate_frame();
            assert!(v.debug_bounds("own-button-disabled").is_none());
            assert!(v.debug_bounds("value-tooltip:Size B3 · group").is_some());
        },
    );
}

/// The full direction fits even with an optional icon. A long core still has its own row.
#[test]
fn minimum_button_keeps_the_order_direction_and_reach_separate() {
    terminal(
        concat!(
            module_path!(),
            "::minimum_button_keeps_the_order_direction_and_reach_separate"
        ),
        |t| {
            let sample = |t: &Terminal, key, width, height| {
                let button = Button {
                    icon: Some(ButtonIcon::ArrowUp),
                    ..button(key)
                };
                let state = face(t, &button);
                assert!(state.enabled(), "{state:?}");
                Sample {
                    button,
                    state,
                    width,
                    height,
                }
            };
            let initial = sample(t, K::NewLong, 90., 36.);
            let window = t.cx.open_window(size(px(520.), px(240.)), |_, _| initial);
            let mut v = VisualTestContext::from_window(window.into(), &t.cx);
            for (theme, zoom) in [(UiThemeMode::Light, 2.), (UiThemeMode::Dark, 1.)] {
                v.update(|w, c| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(theme, zoom),
                        c,
                    );
                    w.set_content_zoom(zoom, c);
                });
                for language in Language::ALL {
                    // The terminal fixture holds and restores the locale guard.
                    rust_i18n::set_locale(language.code());
                    for (key, width, height) in [
                        (K::NewLong, 90., 36.),
                        (K::NewShort, 90., 36.),
                        (K::NewShort, 170., 52.),
                    ] {
                        let mut next = sample(t, key, width, height);
                        if width > 100. {
                            next.state.reach = "CORE_LONG_TARGET_0123456789".into();
                        }
                        let label = next.state.caption.clone();
                        window
                            .update(&mut t.cx, |view, _, cx| {
                                *view = next;
                                cx.notify();
                            })
                            .unwrap();
                        v.simulate_frame();
                        let slot = v.debug_bounds("sample-slot").unwrap();
                        let caption = v.debug_bounds("own-button-caption").unwrap();
                        let reach = v.debug_bounds("own-button-reach").unwrap();
                        for row in [caption, reach] {
                            assert!(
                                !row.is_empty() && slot.intersect(&row) == row,
                                "{row:?} in {slot:?}"
                            );
                        }
                        assert!(
                            caption.bottom() <= reach.top(),
                            "{key:?} {caption:?} {reach:?}"
                        );
                        v.update(|_, cx| {
                            let needed =
                                crate::design::ui_text_width_zoomed(cx, &label, 13., 600., false);
                            assert!(
                                caption.size.width.as_f32() + 1. >= needed,
                                "{label}: {caption:?}, {needed}"
                            );
                            assert!(
                                reach.size.width.as_f32() + 1.
                                    >= crate::design::mono_caption_text_width(cx, "XALPHA", 500.)
                            );
                        });
                    }
                }
            }
        },
    );
}
