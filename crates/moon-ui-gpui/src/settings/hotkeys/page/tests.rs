//! The Hotkeys page: the search and conflict filter, when a gesture editor shows, the pull that
//! lands in the draft only, and the layout sweep over the banner, categories, table and built-ins.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use moon_core::config::{AppConfig, KeySlot, MANUAL_STRATEGY_KEYS};
use moon_core_settings::{CoreHotkeyAction, CoreHotkeyLayout};

use super::super::clash::Severity;
use super::super::pull::{PullRow, apply_pull, preview_core_hotkeys};
use super::super::registry::{self, HotkeyGroup, SlotSpec};
use super::{EDITOR_W, HkRow, RowText, banner, builtin, categories, filter_rows, gesture_shown};
use super::{split_combo, table};
use crate::settings::layout_probe::{ProbeSpec, Probed, SIZES, WIDE, probe_once, sweep};
use crate::settings::{Tab, dirty_pages};

/// Use the actual command names, aliases and scopes in search and layout checks.
fn command(slot: KeySlot) -> SlotSpec {
    registry::slots()
        .find(|row| row.key() == Some(slot))
        .expect("command on the hotkeys page")
}

/// Keep bindings and conflicts independent of the user's layout while testing the shipped text.
fn rows() -> Vec<RowText> {
    let _locale = crate::test_locale::force("ru");
    [
        (KeySlot::CancelBuy, Some("alt-z"), false),
        (KeySlot::PanicSell, Some("alt-6"), false),
        (KeySlot::SplitOrderX, Some("ctrl-x"), true),
        (KeySlot::NewLong, None, false),
        (KeySlot::CancelAllBuys, Some("alt-a"), false),
        (KeySlot::CancelAllBuysAllCores, None, false),
    ]
    .into_iter()
    .map(|(slot, key, problem)| {
        let spec = command(slot);
        RowText {
            name: spec.name(),
            moonbot: spec.moonbot_name(),
            keys: key.into_iter().map(str::to_owned).collect(),
            problem,
        }
    })
    .collect()
}

/// A key typed the way the user reads it ("Alt+Z", any case, blanks) finds the row whose stored
/// binding is `alt-z`, and nothing else.
#[test]
fn the_search_finds_a_row_by_its_key() {
    let rows = rows();
    assert_eq!(filter_rows(&rows, "alt+z", false), vec![0]);
    assert_eq!(filter_rows(&rows, "Alt + Z", false), vec![0]);
    assert_eq!(filter_rows(&rows, "ALT-Z", false), vec![0]);
}

/// A trader can distinguish the three cancellation scopes by name, still find a command by
/// its Moonbot alias, and narrow the results to conflicts.
#[test]
fn the_search_finds_a_row_by_either_name_and_the_conflict_filter_narrows_it() {
    let rows = rows();
    assert_eq!(filter_rows(&rows, "покупки по монете", false), vec![0]);
    assert_eq!(filter_rows(&rows, "активного бота", false), vec![4]);
    assert_eq!(filter_rows(&rows, "во всех ботах", false), vec![5]);
    assert_eq!(filter_rows(&rows, "аварийная", false), vec![1]);
    assert_eq!(filter_rows(&rows, "panic sell", false), vec![1]);
    assert_eq!(filter_rows(&rows, "  ", false), vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(filter_rows(&rows, "", true), vec![2]);
    assert_eq!(filter_rows(&rows, "аварийная", true), Vec::<usize>::new());
}

/// Outside the Mouse category an unset gesture stays hidden until "+ жест"; a set one shows; on
/// the Mouse category every gesture shows.
#[test]
fn a_gesture_row_is_hidden_when_unset_outside_the_mouse_category() {
    assert!(!gesture_shown(false, false, false));
    assert!(gesture_shown(false, true, false));
    assert!(gesture_shown(false, false, true));
    assert!(gesture_shown(true, false, false));
}

/// A core layout whose Cancel Buy is Ctrl+Shift+`letter` and every other key unset.
fn layout_with_cancel_buy(letter: u8) -> CoreHotkeyLayout {
    use moon_core::config::moonbot_import::shortcut::{MOD_CTRL, MOD_SHIFT};
    CoreHotkeyLayout {
        order_size: [0; 6],
        sell_preset: [0; 6],
        named: CoreHotkeyAction::ALL.map(|a| {
            (
                a,
                if a == CoreHotkeyAction::CancelBuy {
                    MOD_CTRL | MOD_SHIFT | u16::from(letter)
                } else {
                    0
                },
            )
        }),
    }
}

/// The pull dialog's Apply writes the diff it SHOWED: a refresh that replaces the core's layout
/// (Ctrl+Shift+Q -> Ctrl+Shift+W) while the dialog is open must not change what lands. It lands
/// in the draft, so the Hotkeys page reads dirty until Save. (That `confirm_core_pull` never
/// touches the saved config or `hotkeys.toml` is pinned by a theme_contract source check.)
#[test]
fn a_pull_applies_the_shown_diff_into_the_draft() {
    let config = AppConfig::headless(Vec::new());
    let mut draft = config.clone();
    let manual = [0u16; MANUAL_STRATEGY_KEYS];
    let shown = preview_core_hotkeys(&draft.hotkeys, &layout_with_cancel_buy(b'Q'), &manual);
    // Layout B arrives after the dialog opened; its preview is what a re-read would apply.
    let refreshed = preview_core_hotkeys(&draft.hotkeys, &layout_with_cancel_buy(b'W'), &manual);
    let new_key = |rows: &[PullRow]| {
        rows.iter()
            .find(|r| r.slot == KeySlot::CancelBuy)
            .and_then(|r| r.new_key.clone())
            .expect("Cancel Buy will apply")
    };
    assert_ne!(new_key(&shown), new_key(&refreshed));

    assert!(apply_pull(&mut draft.hotkeys, &shown, &[]));

    assert_eq!(draft.hotkeys.key(KeySlot::CancelBuy), new_key(&shown));
    assert!(dirty_pages(&config, &draft).contains(Tab::Hotkeys));
}

/// The built-in lines split into their keys and what they do; a line without the bracket stays
/// whole.
#[test]
fn a_builtin_line_splits_into_keys_and_description() {
    assert_eq!(
        split_combo("[Esc] закрыть активный чарт"),
        (Some("Esc".to_string()), "закрыть активный чарт".to_string())
    );
    assert_eq!(split_combo("без скобок"), (None, "без скобок".to_string()));
}

/// The probe's host view: the builder at the body's width, inside a scroll box.
struct Host {
    scroll: ScrollHandle,
    width: f32,
    build: Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = (self.build)(window, cx);
        div()
            .w(px(self.width))
            .h_full()
            .debug_selector(|| "probe-body".into())
            .child(
                div()
                    .id("probe-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w_full().flex_none().child(content)),
            )
    }
}

impl Probed for Host {
    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.scroll.clone())
    }
}

/// A stand-in editor at the key column's editor width.
fn editor() -> AnyElement {
    div().w(px(EDITOR_W)).h(px(24.0)).into_any_element()
}

/// The conflict caption the sweep wraps; long on purpose.
fn conflict_text() -> String {
    rust_i18n::t!(
        "hotkeys.clash.key",
        rows = "Центрировать (Ctrl+→), Разделить ордер на части"
    )
    .to_string()
}

/// A search can put all three cancellation scopes, the longer cursor/selection scope and
/// a two-editor mouse row on the same page.
fn synthetic_rows() -> Vec<HkRow> {
    let noop: crate::settings::common::Action = Rc::new(|_, _| {});
    let key_row = |slot, problems| {
        let spec = command(slot);
        HkRow {
            id: registry::key_id(slot),
            name: spec.name(),
            moonbot: spec.moonbot_name(),
            hint: Some(spec.hint()),
            scope: spec.meta().scope.resolved().label(),
            problems,
            muted: false,
            editors: vec![editor()],
            add_gesture: Some(noop.clone()),
        }
    };
    vec![
        key_row(KeySlot::CancelBuy, Vec::new()),
        key_row(KeySlot::CancelAllBuys, Vec::new()),
        key_row(
            KeySlot::CancelAllBuysAllCores,
            vec![
                (conflict_text(), Severity::Shadowed),
                (
                    rust_i18n::t!("hotkeys.clash.bare_key").to_string(),
                    Severity::Bare,
                ),
            ],
        ),
        key_row(KeySlot::FigDelete, Vec::new()),
        HkRow {
            id: "buy-move".into(),
            name: rust_i18n::t!("hotkeys.cmd.buy_move2").to_string(),
            moonbot: Some("Move Open Long #2".into()),
            hint: None,
            scope: rust_i18n::t!("hotkeys.scope.book").to_string(),
            problems: Vec::new(),
            muted: true,
            editors: vec![editor(), editor()],
            add_gesture: None,
        },
    ]
}

/// The banner, the category strip, a table with a conflict, an empty table and the unfolded
/// built-ins stay inside the body, wrap their prose uncut and never overlap, in every language
/// at the default window, the narrowest one with the sidebar (760) and the minimum window.
/// Repeat the reported Russian case in each theme at the narrow and wide extremes.
#[gpui::test]
fn the_hotkeys_page_fits_the_body(cx: &mut gpui::TestAppContext) {
    use moon_core::config::UiThemeMode;

    let make = |_window: &mut Window, _cx: &mut Context<Host>, (width, _): (f32, f32)| Host {
        scroll: ScrollHandle::new(),
        width,
        build: Rc::new(move |_window, cx| {
            let noop: crate::settings::common::Action = Rc::new(|_, _| {});
            let pick: Rc<dyn Fn(HotkeyGroup, &mut Window, &mut App)> = Rc::new(|_, _, _| {});
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(banner(3, false, noop.clone(), cx))
                .child(categories(
                    HotkeyGroup::Chart,
                    &[0, 1, 2, 0, 0, 0, 0],
                    pick,
                    cx,
                ))
                .child(table(synthetic_rows(), false, String::new(), cx))
                .child(
                    div()
                        .debug_selector(|| "hotkeys-empty-host".into())
                        .child(table(
                            Vec::new(),
                            true,
                            rust_i18n::t!("hotkeys.conflicts.none").to_string(),
                            cx,
                        )),
                )
                .child(builtin(true, noop, cx))
                .into_any_element()
        }),
    };
    let checks = || ProbeSpec {
        container: "probe-body",
        inside: vec![
            "hotkeys-banner".into(),
            "hotkeys-categories".into(),
            "hk-row-cancel-buy".into(),
            "hk-row-cancel-all-buys".into(),
            "hk-row-cancel-all-buys-all-cores".into(),
            "hk-row-fig-delete".into(),
            "hk-row-buy-move".into(),
            // The row's last cells: a column that does not fit the body would push these out.
            "hk-problem-cancel-all-buys-all-cores".into(),
            "hk-action-cancel-all-buys-all-cores".into(),
            "hk-scope-cancel-all-buys-all-cores".into(),
            "hk-action-buy-move".into(),
            "hotkeys-empty".into(),
            "hotkeys-builtin-head".into(),
            "hotkeys-builtin-body".into(),
        ],
        no_overlap: vec![
            vec![
                "hotkeys-banner".into(),
                "hotkeys-categories".into(),
                "hk-row-cancel-buy".into(),
                "hk-row-cancel-all-buys".into(),
                "hk-row-cancel-all-buys-all-cores".into(),
                "hk-row-fig-delete".into(),
                "hk-row-buy-move".into(),
                "hotkeys-empty-host".into(),
                "hotkeys-builtin-head".into(),
            ],
            vec!["hk-name-cancel-buy".into(), "hk-scope-cancel-buy".into()],
            vec![
                "hk-name-cancel-all-buys".into(),
                "hk-scope-cancel-all-buys".into(),
            ],
            vec![
                "hk-name-cancel-all-buys-all-cores".into(),
                "hk-scope-cancel-all-buys-all-cores".into(),
                "hk-problem-cancel-all-buys-all-cores".into(),
            ],
        ],
        wraps: [
            KeySlot::CancelBuy,
            KeySlot::CancelAllBuys,
            KeySlot::CancelAllBuysAllCores,
            KeySlot::FigDelete,
        ]
        .into_iter()
        .map(|key| {
            (
                format!("hk-name-{}", registry::key_id(key)),
                command(key).name(),
            )
        })
        .collect(),
        last: Some("hotkeys-builtin-body".into()),
        ..Default::default()
    };
    sweep(cx, make, |_| checks());

    let _locale = crate::test_locale::force("ru");
    for mode in [
        UiThemeMode::Light,
        UiThemeMode::Graphite,
        UiThemeMode::Dark,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            );
        });
        for size in [SIZES[1], SIZES[2], WIDE] {
            if let Err(broken) = probe_once(cx, size, &make, &checks()) {
                panic!("{broken} ({mode:?} at {size:?})");
            }
        }
    }
}

/// A fixed scope column cut off the second half of "window / cursor" even on a wide screen.
/// Check the laid-out column against both its heading and the translated row captions. The
/// adjoining gesture button also needs room for its label and both horizontal insets.
#[gpui::test]
fn wide_table_shows_the_full_cancellation_scopes(cx: &mut gpui::TestAppContext) {
    crate::controls::trigger_fit::probe::every_locale(
        cx,
        |_, cx| table(synthetic_rows(), false, String::new(), cx),
        |frame| {
            let header = frame.bounds("hk-scope-head");
            let heading = rust_i18n::t!("hotkeys.col.scope").to_string();
            let need =
                frame.measure(|cx| crate::design::ui_caption_text_width(cx, &heading, 400.0));
            assert!(
                header.size.width + px(0.5) >= px(need),
                "{heading}: {}",
                frame.at
            );
            let gesture = rust_i18n::t!("hotkeys.add_gesture").to_string();
            let need = frame.measure(|cx| {
                let metrics = crate::design::CONTROL_TIER.control_metrics();
                crate::design::ui_body_text_width(cx, &gesture, 400.0)
                    + 2.0 * crate::design::ui_value(cx, metrics.pad_x)
            });
            let action = frame.bounds("hk-action-cancel-buy");
            assert!(
                action.size.width + px(0.5) >= px(need),
                "{gesture}: {}",
                frame.at
            );
            for row in synthetic_rows() {
                let cell = frame.bounds(&format!("hk-scope-{}", row.id));
                let need =
                    frame.measure(|cx| crate::design::ui_caption_text_width(cx, &row.scope, 400.0));
                assert!(
                    cell.size.width + px(0.5) >= px(need),
                    "{:?} has {:?}, needs {need}px: {}",
                    row.scope,
                    cell.size.width,
                    frame.at
                );
                assert_eq!(cell.origin.x, header.origin.x, "{}", frame.at);
                assert_eq!(cell.size.width, header.size.width, "{}", frame.at);
            }
        },
    );
}

/// Reverting the key column to a literal width must fail: every move kind, every language, both
/// font steps, shows whole on its editor, and the editor stays inside the Клавиша column.
#[gpui::test]
fn move_kinds_show_whole_inside_the_key_column(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};
    use moon_core::config::MoveKind;

    crate::controls::trigger_fit::probe::every_locale(
        cx,
        |_, cx| {
            let mut col = div().flex().flex_col();
            for (ix, kind) in MoveKind::ALL.iter().enumerate() {
                let key = kind.locale_key();
                let label = rust_i18n::t!(&key).to_string();
                col = col.child(
                    div()
                        .flex_none()
                        .w(super::key_w(cx))
                        .debug_selector(move || format!("key-{ix}"))
                        .child(
                            div()
                                .flex_none()
                                .debug_selector(move || format!("move-{ix}"))
                                .child(super::editor_dropdown(
                                    format!("probe-move-{ix}"),
                                    label,
                                    cx,
                                )),
                        ),
                );
            }
            col.into_any_element()
        },
        |frame| {
            for (ix, kind) in MoveKind::ALL.iter().enumerate() {
                let key = kind.locale_key();
                let label = rust_i18n::t!(&key).to_string();
                frame.assert_holds(&format!("move-{ix}"), &label);
                frame.assert_inside(&format!("move-{ix}"), &format!("key-{ix}"));
            }
        },
    );
}
