use std::collections::HashSet;
use std::time::{Duration, Instant};

use moon_core::config::{LiteCfg, WindowLayout};

use crate::Backend;

use super::{LiteControl, LiteSection, LiteView, hidden_mask, stored_hides};

/// Feed synthetic names and a failed update into the production header layout.
struct PresetHeader(f32, String, bool);

impl gpui::Render for PresetHeader {
    /// Use the real pills, trading status, updater and frame controls without starting services.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::chrome::terminal_chrome as chrome;
        use crate::design;
        use gpui::{IntoElement, ParentElement, Styled, px};
        use moon_ui::{MoonPalette, MoonWindowFrame, h_flex};
        let p = MoonPalette::active(cx);
        let state = crate::update::UpdateState::Failed {
            version: moon_core::update::ReleaseVersion {
                major: 1,
                minor: 2,
                patch: 3,
            },
            message: "synthetic".into(),
        };
        let row = chrome::HeaderRow {
            brand: chrome::header_brand(
                MoonWindowFrame::main("header-brand", 0.).drag_handle(),
                self.0,
                p,
                cx,
            )
            .into_any_element(),
            selectors: design::chrome_section(cx)
                .child(chrome::workspace_pill(
                    "header-workspace-mode-pill",
                    rust_i18n::t!("workspace.mode.classic").to_string(),
                    p,
                    cx,
                ))
                .child(super::preset_trigger(
                    self.1.clone(),
                    self.2,
                    false,
                    self.0,
                    cx,
                )),
            trading: design::chrome_section(cx)
                .child(chrome::header_core_pill(
                    &self.1, p.accent, false, self.0, p, cx,
                ))
                .children(chrome::header_trade_mode_tag(Some(false)))
                .child(chrome::gear_trigger().render()),
            room: h_flex().flex_1().min_w_0(),
            update: Some(chrome::update_button::cluster(
                chrome::update_button::update_button_label(&state).expect("retry"),
                &state,
                String::new(),
                p,
                cx,
                self.0,
                |_, _, _| {},
            )),
            ambient: Vec::new(),
        };
        row.render(
            h_flex()
                .w(px(self.0))
                .h(design::header_height_px(cx))
                .flex_none(),
            self.0,
            p,
            cx,
        )
    }
}

/// The label and arrow are one centered row with the same spacing in both pickers.
fn assert_selector_spacing(visual: &mut gpui::VisualTestContext) {
    let mut previous = None;
    for (pill, label, caret) in [
        (
            "header-workspace-mode-pill",
            "header-workspace-mode-pill-label",
            "header-workspace-mode-pill-caret",
        ),
        (
            "header-preset-pill",
            "header-preset-pill-label",
            "header-preset-pill-caret",
        ),
    ] {
        let pill = visual.debug_bounds(pill).expect("pill");
        let label = visual.debug_bounds(label).expect("label");
        let caret = visual.debug_bounds(caret).expect("caret");
        let close = |a: gpui::Pixels, b: gpui::Pixels| {
            assert!((a - b).abs() <= gpui::px(1.), "{a:?} vs {b:?}")
        };
        close(label.center().y, caret.center().y);
        close(pill.center().y, caret.center().y);
        let gap = caret.left() - label.right();
        let pad = label.left() - pill.left();
        assert!(gap > gpui::px(0.) && gap <= pad);
        close(pad, pill.right() - caret.right());
        if let Some((other_pad, other_gap)) = previous {
            close(pad, other_pad);
            close(gap, other_gap);
        }
        previous = Some((pad, gap));
    }
}

/// A long preset keeps a readable label budget while the ring leaves both hitboxes unchanged.
#[gpui::test]
fn preset_header_pills_fit_with_and_without_highlight(cx: &mut gpui::TestAppContext) {
    use crate::design::COMPACT_HEADER_W;
    use crate::window::group_window::GROUP_WINDOW_MIN_W;
    use gpui::px;
    use moon_core::config::UiThemeMode;
    crate::test_locale::warm();
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.),
                app,
            )
        });
        for code in ["en", "ru", "es", "uk", "tr", "pt", "vi", "zh"] {
            let _locale = crate::test_locale::force(code);
            for (width, stacked) in [
                (COMPACT_HEADER_W / 2., true),
                (COMPACT_HEADER_W / 1.25, true),
                (COMPACT_HEADER_W, true),
                (GROUP_WINDOW_MIN_W, false),
                (2090., false),
            ] {
                let mut plain = None;
                for highlighted in [false, true] {
                    let window = cx.open_window(gpui::size(px(width), px(110.)), move |_, _| {
                        PresetHeader(width, "W".repeat(64), highlighted)
                    });
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                    let mode = visual
                        .debug_bounds("header-workspace-mode-pill")
                        .expect("mode");
                    let preset = visual.debug_bounds("header-preset-pill").expect("preset");
                    assert!(preset.left() > mode.right() && preset.right() <= px(width));
                    let core = visual.debug_bounds("core").expect("core");
                    let controls = visual
                        .debug_bounds("window-controls")
                        .expect("window controls");
                    let update = visual
                        .debug_bounds("terminal-update")
                        .expect("retry update");
                    assert!(
                        controls.right() <= px(width)
                            && (!crate::design::show_custom_window_controls()
                                || controls.size.width > px(0.)),
                        "{width} {code} {controls:?}"
                    );
                    assert!(
                        update.size.width > px(0.)
                            && update.right() <= px(width)
                            && update.left() >= core.right(),
                        "{width} {code} {update:?} {core:?}"
                    );
                    assert_eq!(
                        core.top() >= preset.bottom(),
                        stacked,
                        "{width} {code} {theme:?}"
                    );
                    if stacked {
                        assert!(
                            controls.left() >= preset.right() && update.top() >= preset.bottom(),
                            "{width} {code} {controls:?} {preset:?} {update:?}"
                        );
                    } else {
                        assert!(
                            core.left() > preset.right() && controls.left() > update.right(),
                            "{width} {code} {controls:?} {update:?}"
                        );
                    }
                    assert_eq!(preset.size.height, mode.size.height);
                    let minimum = if width < COMPACT_HEADER_W {
                        30.
                    } else if width == COMPACT_HEADER_W {
                        55.
                    } else {
                        120.
                    };
                    assert!(
                        preset.size.width >= px(minimum) && preset.size.width < px(210.),
                        "{code} {width} {preset:?}"
                    );
                    assert_selector_spacing(&mut visual);
                    if let Some(bounds) = plain {
                        assert_eq!(preset, bounds);
                    }
                    plain = Some(preset);
                    visual.update(|window, _| window.remove_window());
                }
            }
        }
    }
}

/// Protects the persisted ids: two controls sharing a key would share one saved choice, so hiding
/// one would silently hide the other on the next start.
#[test]
fn every_control_has_its_own_stable_key_and_label() {
    let keys: HashSet<_> = LiteControl::ALL.iter().map(|c| c.key()).collect();
    assert_eq!(keys.len(), LiteControl::ALL.len());
    let labels: HashSet<_> = LiteControl::ALL.iter().map(|c| c.label_key()).collect();
    assert_eq!(labels.len(), LiteControl::ALL.len());
    // The popup groups by section in `ALL` order, so a section must be one contiguous run.
    for section in LiteSection::ALL {
        let first = LiteControl::ALL.iter().position(|c| c.section() == section);
        let last = LiteControl::ALL
            .iter()
            .rposition(|c| c.section() == section);
        let (first, last) = (first.unwrap(), last.unwrap());
        assert!(
            LiteControl::ALL[first..=last]
                .iter()
                .all(|c| c.section() == section),
            "{section:?} controls must be listed together"
        );
    }
}

/// Protects the developer's never-hide list: the core selector, the emulator/real tag and the
/// stop loss are not Lite controls at all — no stored choice can address them and the popup has no
/// row for them — and the size strip can never drop below one button.
#[test]
fn the_never_hidden_controls_survive_any_stored_choice() {
    let keys: Vec<_> = LiteControl::ALL.iter().map(|c| c.key()).collect();
    for never in [
        "header.core_selector",
        "header.trade_mode",
        "toolbar.stop_loss",
    ] {
        assert!(!keys.contains(&never), "{never} must not be a Lite control");
    }
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    for control in LiteControl::ALL {
        cfg.set_shown(control.key(), control.lite_default(), false);
    }
    cfg.size_buttons = 0;
    let view = LiteView {
        cfg: Some(cfg),
        reveal: None,
        ..LiteView::default()
    };
    assert!(view.shows(LiteControl::SizeButtons));
    assert_eq!(view.size_buttons(), 1);
    assert!(
        !view.shows(LiteControl::Clock),
        "a toggle control obeys the stored choice"
    );
}

/// Protects the newcomer set the developer specified: what a fresh Lite profile shows.
#[test]
fn the_newcomer_set_matches_the_specification() {
    let view = LiteView {
        cfg: Some(LiteCfg {
            on: true,
            ..LiteCfg::default()
        }),
        reveal: None,
        ..LiteView::default()
    };
    let shown: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|&c| view.shows(c))
        .collect();
    assert_eq!(
        shown,
        vec![
            LiteControl::WorkspaceMode,
            LiteControl::MarketBadge,
            LiteControl::Balance,
            LiteControl::SizeButtons,
            LiteControl::Leverage,
            LiteControl::SellButtons,
            LiteControl::Live,
            LiteControl::Screener,
            LiteControl::Strategies,
            LiteControl::Settings,
            LiteControl::ChartCoinSearch,
            LiteControl::ChartScale,
        ]
    );
    assert_eq!(view.size_buttons(), 3);
    assert_eq!(view.sell_buttons(), 3);
}

/// Protects Full mode: the per-control set describes Lite only and must hide nothing in Full.
#[test]
fn full_mode_shows_everything_whatever_lite_stores() {
    let view = LiteView::default();
    for control in LiteControl::ALL {
        assert!(view.shows(control), "{control:?} hidden in Full");
    }
    assert_eq!(view.size_buttons(), 6);
    assert_eq!(view.sell_buttons(), 6);
}

/// Protects «Show»: a hidden control is drawn while it flashes and hidden again once the flash is
/// over, and a flashing count strip shows all of its buttons.
#[test]
fn a_hidden_control_is_drawn_only_while_it_flashes() {
    let cfg = Some(LiteCfg {
        on: true,
        ..LiteCfg::default()
    });
    let flashing = LiteView {
        cfg: cfg.clone(),
        reveal: Some((LiteControl::Ticker.bit(), Instant::now())),
        ..LiteView::default()
    };
    assert!(flashing.shows(LiteControl::Ticker));
    assert!(
        !flashing.shows(LiteControl::Quiet),
        "only the flashing control is revealed"
    );

    let over = LiteView {
        cfg: cfg.clone(),
        reveal: Some((
            LiteControl::Ticker.bit(),
            Instant::now() - crate::pulse::FLASH - Duration::from_millis(1),
        )),
        ..LiteView::default()
    };
    assert!(!over.shows(LiteControl::Ticker));

    let sells = LiteView {
        cfg,
        reveal: Some((LiteControl::SellButtons.bit(), Instant::now())),
        ..LiteView::default()
    };
    assert!(sells.shows(LiteControl::SellButtons));
    assert_eq!(sells.sell_buttons(), 6);
}

/// Protects the chart strip's repaint: it keys it on `CHART_STRIP` (and a detached window on a
/// subset of it), so a strip control listed in `ALL` but missing there would flip in the popup and
/// leave the strip drawing the old answer.
#[test]
fn the_chart_strip_list_is_exactly_the_chart_strip_section() {
    let section: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|c| c.section() == LiteSection::ChartStrip)
        .collect();
    assert_eq!(section, LiteControl::CHART_STRIP.to_vec());
}

/// A shared layout lookup would give both windows the same number of visible buttons.
#[test]
fn lite_views_and_hidden_slot_shortcuts_follow_their_group() {
    let mut layout = WindowLayout::default();
    for (group, sizes) in [("A", 2), ("B", 4)] {
        layout.lite_by_group.insert(
            group.into(),
            LiteCfg {
                on: true,
                size_buttons: sizes,
                ..Default::default()
            },
        );
    }
    layout.lite_silence_by_group.insert("B".into(), false);
    assert_eq!(LiteView::for_group(&layout, "A").size_buttons(), 2);
    assert_eq!(LiteView::for_group(&layout, "B").size_buttons(), 4);
    let allowed = |group, index| {
        !Backend::hotkey_silenced(
            &layout,
            group,
            crate::hotkeys::HotkeyAction::OrderSize(index),
        )
    };
    assert!(allowed("A", 1));
    assert!(!allowed("A", 2));
    assert!(!allowed("A", 4));
    assert!(allowed("B", 4), "the hidden fifth slot still has a hotkey");
}

/// Protects the manual-strategy hotkey rule: silent exactly while Lite is on and hides the
/// cluster.
#[test]
fn a_hotkey_is_silenced_only_by_lite_hiding_its_control() {
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    assert!(stored_hides(Some(&cfg), LiteControl::ManualStrategy));
    assert!(
        !stored_hides(None, LiteControl::ManualStrategy),
        "no section is Full"
    );
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, true);
    assert!(!stored_hides(Some(&cfg), LiteControl::ManualStrategy));
    cfg.on = false;
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, false);
    assert!(!stored_hides(Some(&cfg), LiteControl::ManualStrategy));
}

/// Protects popups opened from another entry point (core settings from a chart's filter line):
/// a control whose popup is open is drawn while Lite hides it, and only that control.
#[test]
fn a_hidden_control_is_drawn_while_its_popup_is_open() {
    let mut view = LiteView {
        cfg: Some(LiteCfg {
            on: true,
            ..LiteCfg::default()
        }),
        ..LiteView::default()
    };
    assert!(!view.shows(LiteControl::CoreGear));
    view.pin(LiteControl::CoreGear);
    assert!(view.shows(LiteControl::CoreGear));
    assert!(
        !view.shows(LiteControl::Quiet),
        "only the pinned control is drawn"
    );
}

/// Protects the flash on the switch to Full: exactly what Lite kept off screen flashes — the
/// toggles it hid and a count strip it cut short — and nothing when Lite was not on.
#[test]
fn switching_to_full_flashes_exactly_what_lite_hid() {
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    let flashing = |mask: u64| -> Vec<LiteControl> {
        LiteControl::ALL
            .into_iter()
            .filter(|c| mask & c.bit() != 0)
            .collect()
    };
    let newcomer = flashing(hidden_mask(Some(&cfg)));
    assert!(newcomer.contains(&LiteControl::Ticker));
    assert!(newcomer.contains(&LiteControl::DetectsGear));
    assert!(newcomer.contains(&LiteControl::ChartVolumes));
    assert!(
        newcomer.contains(&LiteControl::SizeButtons),
        "three of six size buttons: the strip grows"
    );
    assert!(
        newcomer.contains(&LiteControl::SellButtons),
        "three of six S buttons: the strip grows"
    );
    assert!(newcomer.contains(&LiteControl::Clock));
    assert!(
        !newcomer.contains(&LiteControl::Balance),
        "a control Lite already showed does not flash"
    );
    assert!(!newcomer.contains(&LiteControl::Screener));

    cfg.set_size_buttons(6);
    cfg.set_shown(LiteControl::Ticker.key(), false, true);
    let tuned = flashing(hidden_mask(Some(&cfg)));
    assert!(!tuned.contains(&LiteControl::SizeButtons));
    assert!(!tuned.contains(&LiteControl::Ticker));

    cfg.on = false;
    assert_eq!(hidden_mask(Some(&cfg)), 0, "already Full: nothing appears");
    assert_eq!(hidden_mask(None), 0, "no section is Full");
}

/// Protects the one flash of the switch to Full: several hidden controls flash at once from one
/// reveal, each drawn for the flash, and a control outside the set stays as it was.
#[test]
fn one_reveal_flashes_several_controls_at_once() {
    let view = LiteView {
        cfg: Some(LiteCfg {
            on: true,
            ..LiteCfg::default()
        }),
        reveal: Some((
            LiteControl::Ticker.bit() | LiteControl::Quiet.bit(),
            Instant::now(),
        )),
        ..LiteView::default()
    };
    assert!(view.flashing(LiteControl::Ticker) && view.shows(LiteControl::Ticker));
    assert!(view.flashing(LiteControl::Quiet) && view.shows(LiteControl::Quiet));
    assert!(!view.flashing(LiteControl::CoreGear));
    assert!(!view.shows(LiteControl::CoreGear));
}
