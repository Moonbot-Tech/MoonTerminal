//! Group ownership and real MoonUI replacement behavior for inline preset editors.

// NOT `use super::*`: the parent imports `gpui::*`, whose `test` macro shadows `#[test]`.
use super::{engine_error_text, missing_sound_copy, select_input_after_render};
use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px,
};
use moon_ui::{MoonInput, MoonInputState};

/// Render the actual preset field only while its inline editor is open.
struct PresetEditorHost {
    input: Entity<MoonInputState>,
    open: bool,
    select_pending: bool,
}

impl Render for PresetEditorHost {
    /// Mount and unmount MoonUI's real field so opening cannot rely on an old dispatch tree.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.select_pending) {
            select_input_after_render(&self.input, window, cx);
        }
        div().w(px(100.0)).children(
            self.open
                .then(|| MoonInput::new("preset-editor-test").state(&self.input)),
        )
    }
}

/// Drive the shared selection path with real MoonUI text input, including a reopen.
fn assert_preset_editor_replaces_on_open(cx: &mut gpui::TestAppContext, values: [&str; 2]) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            cx,
        );
    });
    let mut host = None;
    let window = cx.open_window(gpui::size(px(300.0), px(100.0)), |window, cx| {
        let editor = cx.new(|cx| PresetEditorHost {
            input: cx.new(|cx| MoonInputState::new(window, cx)),
            open: false,
            select_pending: false,
        });
        host = Some(editor.clone());
        moon_ui::Root::new(editor, window, cx)
    });
    let host = host.unwrap();
    for value in values {
        cx.update_window(window.into(), |_, window, cx| {
            host.update(cx, |host, cx| {
                host.open = true;
                host.select_pending = true;
                host.input.update(cx, |state, cx| {
                    state.set_value(value.to_string(), window, cx);
                    state.focus(window, cx);
                });
                cx.notify();
            });
            let _ = window.draw(cx);
        })
        .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, _, cx| {
                assert_eq!(
                    host.read(cx).input.read(cx).selected_value().as_ref(),
                    value
                );
            })
            .unwrap();
        cx.simulate_input(window.into(), "2");
        window
            .update(cx, |_, _, cx| {
                assert_eq!(host.read(cx).input.read(cx).value().as_ref(), "2");
            })
            .unwrap();
        cx.simulate_input(window.into(), "3");
        cx.update_window(window.into(), |_, window, cx| {
            host.update(cx, |host, cx| {
                assert_eq!(host.input.read(cx).value().as_ref(), "23");
                host.open = false;
                cx.notify();
            });
            window.blur();
            let _ = window.draw(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

/// The shared size field replaces the old value on the first keystroke.
#[gpui::test]
fn size_preset_editor_replaces_the_number_on_every_open(cx: &mut gpui::TestAppContext) {
    assert_preset_editor_replaces_on_open(cx, ["5000", "125.5"]);
}

/// Check replacement of fractional and zero sell percentages.
#[gpui::test]
fn take_preset_editor_replaces_the_number_on_every_open(cx: &mut gpui::TestAppContext) {
    assert_preset_editor_replaces_on_open(cx, ["1.25", "0"]);
}

/// The body of one function, from its `fn` line up to the next item.
///
/// A sticky `.autohide(false)` elsewhere in the file (engine errors, strategy edits) must not
/// make this slice look sticky, and dropping the function name must fail the test rather than
/// scan the whole file.
fn function_body<'a>(source: &'a str, name: &str) -> &'a str {
    let marker = format!("fn {name}");
    let start = source
        .find(&marker)
        .unwrap_or_else(|| panic!("missing {name}"));
    let rest = &source[start..];
    let after = &rest[marker.len()..];
    let end = ["\nfn ", "\n    pub(super) fn ", "\n    /// "]
        .iter()
        .filter_map(|needle| after.find(needle))
        .min()
        .map(|offset| marker.len() + offset)
        .unwrap_or(rest.len());
    &rest[..end]
}

/// The missing-sound card used to stay until dismissed, so every custom Moonbot name stacked a
/// warning over the chart. Restoring `.autohide(false)` on the builder, or inlining a sticky
/// notification in the drain, brings that stack back. The words themselves are the locale
/// strings: a wrong key, or a body that drops the name, the folder or the fallback, leaves the
/// operator hearing ding1 with no way to tell which setting asked for it.
#[test]
fn the_missing_sound_toast_auto_hides_and_names_the_file() {
    let source = include_str!("../actions.rs");
    let drain = function_body(source, "drain_missing_sound_toasts");
    let built = function_body(source, "missing_sound_notification");
    assert!(
        drain.contains("missing_sound_notification("),
        "the drain must show the shared builder, not a second sticky card"
    );
    assert!(
        !drain.contains("autohide"),
        "the drain must not opt the toast out of auto-hide"
    );
    assert!(
        built.contains("MoonNotification::warning"),
        "a missing file is a warning, the same tone as before"
    );
    assert!(
        !built.contains("autohide"),
        "the builder must keep MoonNotification's default auto-hide"
    );

    let _locale = crate::test_locale::force("en");
    let (title, body) = missing_sound_copy(
        &crate::media::sound::MissingSound::Name("suetu-navesti-ohota".to_string()),
        "/sounds",
        "ding1",
    );
    assert_eq!(title, "Sound not found");
    assert_eq!(
        body,
        "Sound \"suetu-navesti-ohota\" was not found — ding1 plays instead. \
         Put suetu-navesti-ohota.wav into /sounds."
    );
    let (ordinal_title, ordinal_body) = missing_sound_copy(
        &crate::media::sound::MissingSound::Ordinal(23),
        "/sounds",
        "ding1",
    );
    assert_eq!(ordinal_title, "Sound not found");
    assert_eq!(
        ordinal_body,
        "Sound #23 does not exist — ding1 plays instead. \
         Put a file named 23_name.wav into /sounds, or pick the sound again in the core's settings."
    );
}

/// A core that masks the exchange's reason as `*` must not leave the toast saying only "*";
/// a real message still wins over the code.
#[test]
fn a_placeholder_engine_error_falls_back_to_its_code() {
    assert_eq!(engine_error_text("*", 400), "code 400");
    assert_eq!(engine_error_text("  ", 400), "code 400");
    assert_eq!(engine_error_text("", -1), "code -1");
    assert_eq!(
        engine_error_text("Leverage not allowed", 400),
        "Leverage not allowed"
    );
}

#[test]
fn confirming_an_untouched_tp_preserves_fine_mode_and_closing_does_not_deselect_s() {
    use crate::controls::TradeMetric;
    use crate::shell::Shell;
    use crate::test_support::fixtures;
    use moon_core::feed::ClientSettingsEdit as Edit;
    use moon_ui::MoonInputEvent;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::confirming_an_untouched_tp_preserves_fine_mode_and_closing_does_not_deselect_s"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                let mut shell = None;
                let window = app.open_window(gpui::size(px(1900.), px(1000.)), |window, cx| {
                    let view = cx.new(|cx| {
                        Shell::new(
                            backend.clone(),
                            "UNIT_01".into(),
                            None,
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    shell = Some(view.clone());
                    moon_ui::Root::new(view, window, cx)
                });
                let shell = shell.unwrap();
                let edit = |edit| {
                    app.update(|cx| backend.update(cx, |b, _| b.edit_group_exit("UNIT_01", edit)))
                };
                let exit = || app.update(|cx| backend.read(cx).write_aligned_group_exit("UNIT_01"));
                let open = |on| {
                    app.update(|cx| {
                        window
                            .update(cx, |_, window, cx| {
                                shell.update(cx, |s, cx| {
                                    let target =
                                        TradeMetric::Tp.target(backend.read(cx), "UNIT_01");
                                    s.set_metric_popup_open(
                                        TradeMetric::Tp,
                                        on,
                                        target.as_ref(),
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .unwrap()
                    })
                };
                edit(Edit::ScalpTakeProfit(0.56));
                edit(Edit::SelectFixedSellSlot(2));
                open(true);
                assert_eq!(exit().fixed_sell_slot, None);
                let original = exit();
                let input = app.update(|cx| shell.read(cx).tp_input.clone());
                for event in [
                    MoonInputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    },
                    MoonInputEvent::Blur,
                ] {
                    app.update(|cx| input.update(cx, |_, cx| cx.emit(event)));
                    assert_eq!(exit(), original);
                }
                app.update(|cx| {
                    window
                        .update(cx, |_, window, cx| {
                            input.update(cx, |input, cx| {
                                input.set_value("0.571", window, cx);
                                cx.emit(MoonInputEvent::PressEnter {
                                    secondary: false,
                                    shift: false,
                                });
                            })
                        })
                        .unwrap()
                });
                assert_eq!(exit().take_profit_pct, 0.58);
                assert_eq!(app.update(|cx| input.read(cx).value().to_string()), "0.58");
                edit(Edit::SelectFixedSellSlot(3));
                open(false);
                assert_eq!(exit().fixed_sell_slot, Some(3));

                let focus = |core, own| {
                    app.update(|cx| {
                        backend.update(cx, |b, _| {
                            b.layout
                                .active_trade_core_by_group
                                .insert("UNIT_01".into(), core);
                            b.set_core_own_trade(core, own);
                        })
                    })
                };
                let switch_during_edit = |own, sell| {
                    focus(1, own);
                    app.update(|cx| {
                        window
                            .update(cx, |_, window, cx| {
                                shell.update(cx, |s, cx| s.open_preset_edit(2, sell, window, cx));
                            })
                            .unwrap();
                    });
                    focus(2, own);
                    app.update(|cx| {
                        let s = shell.read(cx);
                        let (input, text, event) = if sell {
                            (s.sell_input.clone(), "10.55", MoonInputEvent::Blur)
                        } else {
                            (s.size_input.clone(), "125.5", MoonInputEvent::Change)
                        };
                        input.update(cx, |st, cx| {
                            st.sync_value(text, cx);
                            cx.emit(event);
                        });
                    })
                };
                let size =
                    || app.update(|cx| backend.read(cx).write_aligned_order_sizes("UNIT_01").0[2]);
                switch_during_edit(false, false);
                switch_during_edit(false, true);
                assert_eq!(size(), 125.5);
                assert_eq!(exit().fixed_sell_pcts[2], f64::from(10.55_f32));

                focus(1, true);
                let drawn =
                    app.update(|cx| TradeMetric::Tp.target(backend.read(cx), "UNIT_01").unwrap());
                focus(2, true);
                edit(Edit::SelectFixedSellSlot(3));
                app.update(|cx| {
                    window
                        .update(cx, |_, w, cx| {
                            shell.update(cx, |s, cx| {
                                s.set_metric_popup_open(TradeMetric::Tp, true, Some(&drawn), w, cx);
                                assert!(s.open_metric_popup.is_none());
                            });
                        })
                        .unwrap();
                });
                assert_eq!(exit().fixed_sell_slot, Some(3));
                edit(Edit::SetFixedSellPct { slot: 3, pct: 3. });
                app.update(|cx| {
                    backend.update(cx, |b, _| b.set_order_size_value("UNIT_01", 2, 500.))
                });
                switch_during_edit(true, false);
                switch_during_edit(true, true);
                assert_eq!(size(), 500.);
                assert_eq!(exit().fixed_sell_pcts[2], 3.);

                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        let mut row = fixtures::strategy_row(0);
                        row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                        row.fields = vec![
                            ("StopLoss".into(), "-25".into()),
                            ("UseStopLoss".into(), "Yes".into()),
                        ];
                        b.session.store_mut().ensure(2);
                        let data = b.session.store_mut().core_mut(2).unwrap();
                        data.schema = Some(Default::default());
                        data.strategies = vec![row];
                        b.set_manual_strat(2, true, 1);
                        b.set_ms_mb_logic(2, false);
                    })
                });
                app.update(|cx| {
                    window
                        .update(cx, |_, window, cx| {
                            shell.update(cx, |s, cx| {
                                let target = TradeMetric::Sl.target(backend.read(cx), "UNIT_01");
                                s.set_metric_popup_open(
                                    TradeMetric::Sl,
                                    true,
                                    target.as_ref(),
                                    window,
                                    cx,
                                )
                            });
                        })
                        .unwrap()
                });
                let sl = app.update(|cx| shell.read(cx).sl_input.clone());
                assert_eq!(app.update(|cx| sl.read(cx).value().to_string()), "-25.00");
                app.update(|cx| sl.update(cx, |_, cx| cx.emit(MoonInputEvent::Blur)));
                assert!(app.update(|cx| backend.read(cx).manual.ms_exit_local.is_empty()));
            });
        },
    );
}

#[test]
fn sell_editor_preserves_tenths_and_does_not_expose_binary_rounding() {
    use moon_core::config::{GroupExitSettings, TakeProfitMode};
    for mode in [TakeProfitMode::Normal, TakeProfitMode::Extended] {
        let mut exit = GroupExitSettings {
            take_profit_mode: mode,
            ..Default::default()
        };
        exit.fixed_sell_pcts[2] = mode.canonical_fixed_sell_pct(10.55).unwrap();
        assert_eq!(super::sell_editor_text(exit, 2), "10.55");
    }
}
