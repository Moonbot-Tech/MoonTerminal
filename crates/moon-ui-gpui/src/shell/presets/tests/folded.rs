//! A removed popover cannot send its usual close event. Exercise real focus over a resize.

use gpui::{Focusable, VisualTestContext, px, size};

use super::{
    live_bars::{GROUP, run},
    terminal::Terminal,
};
use crate::controls::TradeMetric;

/// Use a width below even the toolbar's last-resort tail pass.
fn resize(t: &mut Terminal, width: f32) {
    VisualTestContext::from_window(t.window.into(), &t.cx)
        .simulate_resize(size(px(width), px(900.)));
    t.settle();
}

/// A contraction keeps the edited size visible. Removing B6 from the configured strip or
/// folding S6 must release the keyboard without committing the unsent sell value on blur.
#[test]
fn inline_editors_give_back_the_keyboard_when_their_cell_folds() {
    run(
        concat!(
            module_path!(),
            "::inline_editors_give_back_the_keyboard_when_their_cell_folds"
        ),
        |t| {
            for sell in [false, true] {
                let original = t.act(|s, w, cx| {
                    let pct = s
                        .backend
                        .read(cx)
                        .write_aligned_group_exit(&s.group)
                        .fixed_sell_pcts[5];
                    s.open_preset_edit(5, sell, w, cx);
                    if sell {
                        s.sell_input
                            .update(cx, |field, cx| field.set_value("37.125", w, cx));
                    }
                    pct
                });
                let held = t.with_shell(|s, w, cx| {
                    let input = if sell { &s.sell_input } else { &s.size_input };
                    let handle = input.read(cx).focus_handle(cx);
                    assert!(handle.is_focused(w), "open field, sell={sell}");
                    handle
                });
                resize(t, 150.);
                if !sell {
                    t.with_shell(|s, w, cx| {
                        assert_eq!(s.size_edit.as_ref().unwrap().1.index, 5);
                        assert!(held.is_focused(w), "the edited size still fits");
                        assert_eq!(held, s.size_input.read(cx).focus_handle(cx));
                    });
                    t.backend.update(&mut t.cx, |b, cx| {
                        b.edit_lite(
                            GROUP,
                            |cfg| {
                                cfg.on = true;
                                cfg.set_size_buttons(5);
                                cfg.set_sell_buttons(6);
                            },
                            cx,
                        );
                    });
                    t.settle();
                }
                t.with_shell(|s, w, cx| {
                    assert!(s.sell_edit.is_none() && s.size_edit.is_none());
                    assert!(!held.is_focused(w));
                    assert_eq!(
                        s.backend
                            .read(cx)
                            .write_aligned_group_exit(&s.group)
                            .fixed_sell_pcts[5],
                        original
                    );
                });
                resize(t, 1600.);
                t.with_shell(|s, _, _| assert!(s.sell_edit.is_none() && s.size_edit.is_none()));
            }
        },
    );
}

/// The ticker search is a long-lived field, so dropping only the overlay leaves a focus trap.
#[test]
fn losing_the_ticker_trigger_releases_its_search_field() {
    use moon_core::config::presets::{PresetMode, sections::bars};

    run(
        concat!(
            module_path!(),
            "::losing_the_ticker_trigger_releases_its_search_field"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                let hidden = bars::derive(&|_| false, 6, 0);
                b.install_bars(GROUP, PresetMode::Manual, Some(hidden), cx);
            });
            t.settle();
            let field = t.with_shell(|s, w, cx| {
                s.toggle_ticker_popup(w, cx);
                s.ticker_input.update(cx, |field, cx| field.focus(w, cx));
                let field = s.ticker_input.read(cx).focus_handle(cx);
                assert!(field.is_focused(w));
                let (overlay, dismiss) = s.ticker_layers(moon_ui::MoonPalette::active(cx), w, cx);
                assert!(overlay.is_none() && dismiss.is_none() && s.ticker_popup_open);
                field
            });
            t.settle();
            t.with_shell(|s, w, _| {
                assert!(!s.ticker_popup_open);
                assert!(
                    !field.is_focused(w),
                    "the hidden search still owns the keyboard"
                );
            });
        },
    );
}

/// The target stays valid through a resize, even when its button is dropped.
#[test]
fn folded_metric_cannot_keep_focus_or_reopen_on_growth() {
    run(
        concat!(
            module_path!(),
            "::folded_metric_cannot_keep_focus_or_reopen_on_growth"
        ),
        |t| {
            t.act(|s, w, cx| {
                let target = TradeMetric::Tp.target(s.backend.read(cx), &s.group);
                s.set_metric_popup_open(TradeMetric::Tp, true, target.as_ref(), w, cx);
            });
            // Opening the popover focuses its own scope. Enter the mounted field afterwards.
            t.act(|s, w, cx| s.tp_input.update(cx, |field, cx| field.focus(w, cx)));
            t.with_shell(|s, w, cx| {
                assert!(s.open_metric_popup.is_some());
                assert!(s.tp_input.read(cx).focus_handle(cx).is_focused(w));
            });
            resize(t, 150.);
            t.with_shell(|s, w, cx| {
                assert!(s.open_metric_popup.is_none());
                assert!(!s.tp_input.read(cx).focus_handle(cx).is_focused(w));
            });
            resize(t, 1600.);
            t.with_shell(|s, _, _| assert!(s.open_metric_popup.is_none()));
        },
    );
}
