//! Exercise the real picker layout at compact content widths.

use super::{LiteControl, MoonPalette, editable, popup_width, presets};
use crate::design::COMPACT_HEADER_W;
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};
use moon_core::config::presets::PresetId;
use std::rc::Rc;

/// A small work area can still cap the native minimum on restore.
const COMPACT_HEIGHT: f32 = 340.;

/// Real picker cells with inert preview slots, at the same width as the popup content.
struct LabelProbe(f32, bool, Rc<std::cell::RefCell<Vec<presets::Action>>>);

impl Render for LabelProbe {
    /// Keep the group insets and preview breakpoint identical to the settings popup.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = popup_width(self.0, cx) - 26.;
        let inner = width
            - f32::from(crate::design::font_w_px(
                cx,
                crate::panels::common::POPUP_GROUP_INSET,
            ));
        let palette = MoonPalette::active(cx);
        let row = presets::Row {
            id: PresetId::builtin("style_moonbot"),
            name: rust_i18n::t!("presets.name.style_moonbot").to_string(),
            description: rust_i18n::t!("presets.description.style_moonbot").to_string(),
            active: true,
            edited: true,
            own: false,
        };
        let actions = self.2.clone();
        let mut body = moon_ui::v_flex()
            .w(px(width))
            .font_family(crate::design::ui_font())
            .child(presets::catalogue(
                &[row],
                &presets::Picker::default(),
                presets::Picker::default().problem(self.1, false),
                Rc::new(move |action, _, _| actions.borrow_mut().push(action)),
                super::picker::Room::new(width, window),
                palette,
                cx,
            ));
        for control in [LiteControl::SizeButtons, LiteControl::ChartLayout] {
            body = body.child(
                div().w(px(inner)).child(super::lite_columns(
                    div().w(px(22.)).into_any_element(),
                    super::control_name(control.key(), palette, cx)
                        .child(rust_i18n::t!(control.label_key()).to_string())
                        .into_any_element(),
                    div().into_any_element(),
                    super::stack_preview(inner, cx),
                    cx,
                )),
            );
        }
        body
    }
}

/// Mount the same disclosure as the popup, with an inert preview instead of a live backend.
struct ControlsProbe;

impl Render for ControlsProbe {
    /// Only the heading should take space until the operator asks for previews.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::controls_section(
            rust_i18n::t!("presets.name.mine").to_string(),
            &editable(Default::default()),
            MoonPalette::active(cx),
            window,
            cx,
            |body, _| body.child(div().debug_selector(|| "preview-probe".into()).h(px(32.))),
        )
    }
}

/// Check the first opening separately from toggling an already mounted section.
fn check_controls_disclosure(cx: &mut gpui::TestAppContext) {
    let window = cx.open_window(gpui::size(px(COMPACT_HEADER_W / 2.), px(250.)), |_, _| {
        ControlsProbe
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for expanded in [false, true, false] {
        visual.update(|w, c| {
            let _ = w.draw(c);
        });
        let heading = visual
            .debug_bounds("preset-controls-heading")
            .expect("summary");
        assert_eq!(visual.debug_bounds("preview-probe").is_some(), expanded);
        visual.simulate_click(heading.center(), gpui::Modifiers::none());
    }
    visual.update(|w, _| w.remove_window());
}

/// Selection and hover share one paint target in both palettes. GPUI test windows
/// expose layout bounds but not painted quads, so also pin the paint owner.
#[gpui::test]
fn live4_picker_selection_uses_one_full_row_fill(cx: &mut gpui::TestAppContext) {
    use moon_core::config::UiThemeMode;
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.),
                app,
            )
        });
        let window = cx.add_window(|w, c| {
            let input = c.new(|cx| moon_ui::MoonInputState::new(w, cx));
            let probe = c.new(|_| Probe(input, 1.));
            moon_ui::Root::new(probe, w, c)
        });
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.update(|w, c| {
            let _ = w.draw(c);
        });
        for (label, row) in [
            ("preset-name-1", "preset-row-1"),
            ("preset-name-0", "preset-row-0"),
        ] {
            let name = visual.debug_bounds(label).expect("name");
            let before = visual.debug_bounds(row).expect("row");
            visual.simulate_mouse_move(name.center(), None, gpui::Modifiers::none());
            visual.simulate_click(name.center(), gpui::Modifiers::none());
            visual.simulate_frame();
            assert_eq!(visual.debug_bounds(row), Some(before));
        }
        visual.update(|w, _| w.remove_window());
    }
    let source = include_str!("picker.rs");
    let selection = source
        .split_once("let select =")
        .unwrap()
        .1
        .split_once(".child(select)")
        .unwrap()
        .0;
    let (inner, row) = selection.split_once("preset-row-{index}").unwrap();
    assert!(!inner.contains(".bg("), "nested focus background");
    assert!(row.contains("!blocked && !row.active") && row.contains(".hover("));
}

/// Shape the full strings independently of any ellipsis or line limit used by their cells.
#[gpui::test]
fn picker_upgrade_labels_fit_every_locale(cx: &mut gpui::TestAppContext) {
    use crate::design;
    cx.update(moon_ui::init);
    use gpui::{Font, FontWeight, TextRun, font};
    use moon_core::config::{Language, UiThemeMode};
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    assert!(cx.update(|app| popup_width(2090., app)) <= 630.);
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        check_controls_disclosure(cx);
        for (viewport, writable) in [
            (COMPACT_HEADER_W / 2., true),
            (COMPACT_HEADER_W, true),
            (COMPACT_HEADER_W, false),
            (2090., true),
        ] {
            let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
            let captured = actions.clone();
            let window = cx.add_window(move |_, _| LabelProbe(viewport, writable, captured));
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.update(|w, c| {
                let _ = w.draw(c);
            });
            let first = visual.debug_bounds("preset-builtins").expect("built-ins");
            let second = visual.debug_bounds("preset-personal").expect("personal");
            let row = visual
                .debug_bounds("preset-row-0")
                .expect("edited built-in");
            let reset = visual.debug_bounds("preset-reset").expect("inline reset");
            let empty = visual.debug_bounds("preset-empty").expect("empty hint");
            assert!(first.bottom() <= row.top() && row.bottom() <= second.top());
            assert!(reset.top() >= row.top() && reset.bottom() <= row.bottom());
            assert!(second.bottom() <= empty.top() && empty.size.height > px(0.));
            visual.simulate_click(reset.center(), gpui::Modifiers::none());
            if !writable {
                assert!(actions.borrow().is_empty());
                let warning = visual
                    .debug_bounds("preset-warning")
                    .expect("read-only on open");
                assert!(warning.bottom() <= first.top());
            } else {
                assert!(visual.debug_bounds("preset-warning").is_none());
                assert!(matches!(actions.borrow().as_slice(),
                    [presets::Action::Reset(id)] if *id == PresetId::builtin("style_moonbot")));
            }
            let name = visual.debug_bounds("preset-name-0").expect("name");
            let desc = visual
                .debug_bounds("preset-description-0")
                .expect("description");
            assert!(name.right() <= desc.left() || name.bottom() <= desc.top());
            for (id, key) in [
                ("preset-name-0", "presets.name.style_moonbot"),
                ("preset-description-0", "presets.description.style_moonbot"),
                (
                    "lite-name-toolbar.size_buttons",
                    LiteControl::SizeButtons.label_key(),
                ),
                (
                    "lite-name-chart.layout",
                    LiteControl::ChartLayout.label_key(),
                ),
            ] {
                let cell = visual.debug_bounds(id).expect("label");
                let text = rust_i18n::t!(key).to_string();
                let (width, height) = visual.update(|window, app| {
                    let size = if id.starts_with("preset") {
                        design::t_body_lg(app)
                    } else {
                        design::t_body(app)
                    };
                    let runs = [TextRun {
                        len: text.len(),
                        font: Font {
                            weight: if id == "preset-name-0" {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            },
                            ..font(design::ui_font())
                        },
                        ..TextRun::default()
                    }];
                    let lines = window
                        .text_system()
                        .shape_text(
                            text.clone().into(),
                            size,
                            &runs,
                            Some(cell.size.width),
                            None,
                        )
                        .expect("shape label");
                    let height = lines
                        .iter()
                        .map(|line| f32::from(line.size(design::line_px(app, 14.)).height))
                        .sum::<f32>();
                    (popup_width(viewport, app) - 26., height)
                });
                assert!(
                    cell.left() >= px(0.)
                        && cell.right() <= px(width + 0.5)
                        && cell.size.width > px(0.)
                        && cell.size.height >= px(height - 0.5),
                    "{language:?} at {viewport}: {text} needs {height}, got {cell:?}"
                );
            }
        }
    }
}

/// A real catalogue with a long user name and every action available.
struct Probe(Entity<moon_ui::MoonInputState>, f32);

impl Render for Probe {
    /// Reserve the same two borders and 12 px insets as the picker popover.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = COMPACT_HEADER_W / self.1;
        let width = popup_width(viewport, cx) - 26.;
        let list = [
            presets::Row {
                id: PresetId::builtin("arbitrage"),
                name: "Arbitrage".into(),
                description: "Compare prices".into(),
                active: false,
                edited: false,
                own: false,
            },
            presets::Row {
                id: PresetId::user("example"),
                name: "界".repeat(64),
                description: "W".repeat(160),
                active: true,
                edited: true,
                own: true,
            },
        ];
        let mut picker = presets::Picker::default();
        picker.editor = Some(self.0.clone());
        div().w(px(viewport)).h(px(COMPACT_HEIGHT / self.1)).child(
            div()
                .debug_selector(|| "picker".into())
                .w(px(popup_width(viewport, cx)))
                .border_1()
                .p(px(12.))
                .child(presets::catalogue(
                    &list,
                    &picker,
                    Some(presets::Problem::Name),
                    Rc::new(|_, _, _| {}),
                    super::picker::Room::new(width, window),
                    MoonPalette::active(cx),
                    cx,
                )),
        )
    }
}

/// Long names grow the scrollable list without overlapping rows or displacing actions sideways.
#[gpui::test]
fn narrow_picker_has_wrapping_rows_and_disjoint_actions(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        )
    });
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for zoom in [1., 1.25, 2.] {
            let window = cx.add_window(move |w, c| {
                Probe(c.new(|cx| moon_ui::MoonInputState::new(w, cx)), zoom)
            });
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|w, c| {
                    let _ = w.draw(c);
                });
            }
            let popup = visual.debug_bounds("picker").expect("picker");
            assert!(popup.size.width <= px(COMPACT_HEADER_W / zoom));
            let a = visual.debug_bounds("preset-row-0").expect("first row");
            let b = visual.debug_bounds("preset-row-1").expect("long row");
            assert!(
                b.top() >= a.bottom() && b.size.height > a.size.height,
                "{a:?} {b:?}"
            );
            let list = visual
                .debug_bounds("preset-personal-list")
                .expect("scroll area");
            let editor = visual.debug_bounds("preset-editor").expect("editor");
            let error = visual
                .debug_bounds("preset-name-error")
                .expect("inline error");
            assert!(list.size.height <= px(190.) && list.size.height > px(0.));
            assert!(editor.top() >= list.bottom());
            assert!(error.top() >= editor.top() && error.bottom() <= editor.bottom());
            for (selector, text, weight) in [
                ("preset-name-1", "界".repeat(64), gpui::FontWeight::SEMIBOLD),
                (
                    "preset-description-1",
                    "W".repeat(160),
                    gpui::FontWeight::NORMAL,
                ),
            ] {
                let cell = visual.debug_bounds(selector).expect("wrapped text");
                let height = visual.update(|w, app| {
                    let run = gpui::TextRun {
                        len: text.len(),
                        font: gpui::Font {
                            weight,
                            ..gpui::font(crate::design::ui_font())
                        },
                        ..Default::default()
                    };
                    w.text_system()
                        .shape_text(
                            text.into(),
                            crate::design::t_body_lg(app),
                            &[run],
                            Some(cell.size.width),
                            None,
                        )
                        .expect("full text")
                        .iter()
                        .map(|line| f32::from(line.size(crate::design::line_px(app, 14.)).height))
                        .sum::<f32>()
                });
                assert!(
                    cell.left() >= b.left()
                        && cell.right() <= b.right()
                        && cell.size.width > px(0.)
                        && cell.bottom() <= b.bottom()
                        && cell.size.height >= px(height - 0.5),
                    "{language:?} at {zoom}x: {selector} needs {height}, got {cell:?} in {b:?}"
                );
            }
            let actions = [
                "lite-tour",
                "preset-import",
                "preset-export",
                "preset-save-as",
                "preset-reset",
                "preset-save",
                "preset-cancel",
            ];
            for (i, key) in actions.iter().enumerate() {
                let hit = visual.debug_bounds(key).expect("action");
                assert!(
                    hit.size.width > px(0.)
                        && hit.left() >= popup.left() + px(13.)
                        && hit.right() <= popup.right() - px(13.),
                    "{language:?} at {zoom}x: {key} {hit:?} {popup:?}"
                );
                if matches!(
                    *key,
                    "preset-save-as" | "preset-import" | "preset-export" | "lite-tour"
                ) {
                    assert!(hit.top() >= editor.bottom(), "{key} overlaps editor");
                }
                for other in &actions[..i] {
                    let prev = visual.debug_bounds(other).expect("earlier action");
                    assert!(
                        hit.left() >= prev.right()
                            || prev.left() >= hit.right()
                            || hit.top() >= prev.bottom()
                            || prev.top() >= hit.bottom(),
                        "{key} and {other}"
                    );
                }
            }
        }
    }
}

/// Shortening either numbered strip must not count as another hidden checkbox.
#[test]
fn visibility_summary_counts_only_hidden_toggles() {
    let mut cfg = editable(Default::default());
    let total = LiteControl::ALL.len() - 2;
    assert_eq!(super::hidden_count(&cfg), (0, total));
    cfg.set_sell_buttons(1);
    cfg.set_size_buttons(1);
    for control in [LiteControl::Clock, LiteControl::Balance] {
        cfg.set_shown(control.key(), control.lite_default(), false);
    }
    assert_eq!(super::hidden_count(&cfg), (2, total));
}

/// Hiding a single Full control cannot silently turn on the newcomer's other restrictions.
#[test]
fn editing_full_starts_from_everything_visible() {
    let cfg = editable(Default::default());
    assert_eq!(cfg.sell_buttons(), 6);
    assert_eq!(cfg.size_buttons(), 6);
    assert!(
        LiteControl::ALL
            .iter()
            .all(|c| !crate::chrome::lite::stored_hides(Some(&cfg), *c))
    );
}

/// Inspect the actual picker dispatch boundaries that require a live window to execute.
fn picker_source() -> &'static str {
    concat!(
        include_str!("presets.rs"),
        "\n",
        include_str!("../notices.rs")
    )
}

/// The real Shell must schedule a repaint when a layout event drops the cache.
#[test]
fn picker_regression_layout_repaints_visible_rows() {
    let init = include_str!("../init.rs");
    let layout = init
        .split_once("DockEvent::LayoutChanged =>")
        .expect("layout event")
        .1;
    let arm = layout.split_once("if auto").expect("dock persistence").0;
    assert!(arm.contains("picker.invalidate()") && arm.contains("cx.notify()"));
    let select = picker_source()
        .split_once("Action::Select(id) =>")
        .unwrap()
        .1
        .split_once("Action::SaveAs =>")
        .unwrap()
        .0;
    assert!(!select.contains(".cached"));
    assert!(picker_source().contains("key.accepts("));
}

/// A chrome repaint alone reuses the old edited marker and Reset action.
#[test]
fn picker_regression_order_and_lite_notifications_refresh_rows() {
    let order = include_str!("../init.rs")
        .split_once("let size_changed =")
        .unwrap()
        .1
        .split_once("let due =")
        .unwrap()
        .0;
    let lite = include_str!("../lite.rs")
        .split_once("fn on_lite_bus(")
        .unwrap()
        .1
        .split_once("cx.notify()")
        .unwrap()
        .0;
    assert!(lite.contains("picker.invalidate()"));
    assert!(order.contains("if size_changed") && order.contains("picker.invalidate()"));
}

/// The real dispatch must forward the results to the tested message builders.
#[test]
fn picker_regression_dispatch_forwards_restore_and_activation_results() {
    let source = picker_source();
    let register = source
        .split_once("fn register_preset(")
        .expect("register")
        .1
        .split_once("fn import_preset(")
        .expect("import")
        .0;
    assert!(register.contains("Problem::Unavailable(reason)"));
    let undo = source
        .split_once("fn undo_picker(")
        .expect("undo")
        .1
        .split_once("fn preset_toast(")
        .expect("toast")
        .0;
    assert!(undo.contains("restore_notice("));
    assert!(!undo.contains("label(&removed.preset.name)"));
}

/// No view change, including the Lite slot clamp, can precede a successful file operation.
#[test]
fn p3_fix_delete_commits_disk_first() {
    let arm = picker_source()
        .split_once("Action::Delete(id) =>")
        .expect("delete")
        .1
        .split_once("Action::Reset(id) =>")
        .expect("reset")
        .0;
    assert!(!arm.contains("self.switch_preset("));
    let transition = include_str!("../presets.rs")
        .split_once("fn transition(")
        .expect("delete transaction")
        .1;
    assert!(
        transition.find(".remove_user(").expect("commit")
            < transition.find("ctx.apply(").expect("apply")
    );
}

/// Save-as must only select, never install a representative chart over other stacks.
#[test]
fn p3_fix_save_as_does_not_reapply() {
    let register = picker_source()
        .split_once("fn register_preset(")
        .expect("register")
        .1
        .split_once("fn import_preset(")
        .expect("import")
        .0;
    assert!(!register.contains("self.switch_preset("));
    let adopt = include_str!("../presets.rs")
        .split_once("fn adopt_copy(")
        .expect("adopt")
        .1
        .split_once("fn switch_preset(")
        .expect("switch")
        .0;
    assert!(!adopt.contains("ctx.apply("));
}

/// A shared personal selection must appear even if the initiating group alone was migrated.
#[test]
fn p3_fix_shared_personal_selection_is_listed() {
    let rows = picker_source()
        .split_once("fn rows(")
        .expect("catalogue")
        .1
        .split_once("for p in state.users")
        .expect("users")
        .0;
    assert!(rows.contains("active == personal"));
    crate::test_locale::warm();
    use moon_core::config::presets::{PresetMode, PresetState};
    let mut state = PresetState::default();
    let id = state.active_auto.clone();
    state
        .baselines
        .entry("GROUP_B".into())
        .or_default()
        .insert(id.clone(), Default::default());
    let list = presets::rows(state, "GROUP_A", PresetMode::Auto, [520., 340.], &[]);
    assert_eq!(list.iter().find(|r| r.active).expect("selection").id, id);
}

/// Skip messages must not admit hard line breaks from foreign identifiers.
#[test]
fn p3_fix_unknown_names_are_one_line() {
    use moon_core::config::presets::{PresetMode, Sections, user};
    let preset = user::snapshot(
        "Example",
        PresetMode::Manual,
        Sections::from([("chart_tabs".into(), serde_json::json!(["main", "x\ny"]))]),
    )
    .expect("definition");
    let text = moon_core::config::presets::to_json(&preset);
    assert!(moon_core::config::presets::parse_preset(&text).is_err());
}

/// A blocked gesture must display a localized explanation.
#[test]
fn p3_fix_order_guard_feedback() {
    assert!(picker_source().contains("presets.blocked"));
}

/// A cached render cannot capture and clone the whole profile before looking up the revision.
#[test]
fn p3_fix_picker_reuses_capture() {
    let render = picker_source()
        .split_once("fn preset_picker(")
        .expect("render")
        .1;
    assert!(
        render
            .split("self.preset_snapshot(")
            .next()
            .expect("cache check")
            .contains("revision")
    );
}

/// An import notification cannot reset the original expiry or erase the undo slot.
#[test]
fn p3_fix_import_does_not_replace_undo() {
    let notice = picker_source()
        .split_once("fn picker_notice(")
        .expect("notice")
        .1
        .split_once("fn show_notice(")
        .expect("undo")
        .0;
    assert!(!notice.contains("self.show_notice(text, None"));
}

/// File restoration is final even when the subsequent optional selection fails.
#[test]
fn p3_fix_delete_undo_is_single_use() {
    assert!(!picker_source().contains("restored && (!switch || self.switch_preset"));
}

/// A preview must report a narrow window instead of starting an invisible flash.
#[gpui::test]
fn compact_header_preview_tracks_rendered_controls(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        );
        let needs = crate::chrome::terminal_chrome::HeaderNeeds {
            selectors: 160.,
            fixed: 240.,
            manual: 300.,
            gear: 26.,
            market: 60.,
            balance: [190., 320.],
            ticker: [130., 300.],
            clock: 110.,
        };
        let narrow = needs.fit(COMPACT_HEADER_W, &Default::default(), app);
        let wide = needs.fit(2090., &Default::default(), app);
        for control in [
            LiteControl::MarketBadge,
            LiteControl::ManualStrategy,
            LiteControl::Quiet,
            LiteControl::Balance,
            LiteControl::Ticker,
            LiteControl::Clock,
        ] {
            assert!(!control.fits(&narrow), "{control:?}");
            assert!(control.fits(&wide));
        }
        assert!(LiteControl::CoreGear.fits(&narrow));
    });
}

/// A consumed or superseded reset may not leave its old button actionable.
#[test]
fn p3_fix_toast_checks_reset_generation() {
    let toast = picker_source()
        .split_once("fn preset_toast(")
        .expect("toast")
        .1;
    assert!(toast.contains("generation"));
}

/// A native save prompt uses the OS user directory, including nonstandard home locations.
#[test]
fn p3_fix_native_home() {
    assert!(!picker_source().contains("USERPROFILE"));
}

/// Each mode has a distinct name, including in the approved Russian catalogue.
#[test]
fn workspace_modes_have_distinct_catalogue_names() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    for code in ["ru", "en", "tr", "es", "pt", "vi", "zh", "uk"] {
        let text = std::fs::read_to_string(root.join(code).join(format!("presets.{code}.yml")))
            .expect("locale");
        let value = |key: &str| text.lines().find_map(|s| s.strip_prefix(key)).expect("key");
        if code == "ru" {
            assert_eq!(value("presets.name.style_moonbot: "), r#""Классика""#);
            assert_eq!(value("presets.name.full_auto: "), r#""Автопилот""#);
        }
        assert_ne!(
            value("presets.name.style_moonbot: "),
            value("presets.name.full_auto: ")
        );
    }
}

/// Aggregate notices cannot describe a list with singular grammar.
#[test]
fn p3_fix_aggregate_messages() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    for (code, singular) in [("es", "no está disponible"), ("pt", "indisponível nesta")] {
        let text = std::fs::read_to_string(root.join(code).join(format!("presets.{code}.yml")))
            .expect("locale");
        assert!(
            !text
                .lines()
                .find(|line| line.starts_with("presets.skipped:"))
                .expect("notice")
                .contains(singular)
        );
    }
}

/// Render a real stepper and both notice types in the logical viewport after content zoom.
struct CompactProbe(f32);

impl Render for CompactProbe {
    /// Keep a full-width undo hitbox even with a long collision suffix in another message.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = COMPACT_HEADER_W / self.0;
        let inner = popup_width(width, cx)
            - 26.
            - f32::from(crate::design::font_w_px(
                cx,
                crate::panels::common::POPUP_GROUP_INSET,
            ));
        let undo = div()
            .flex_none()
            .debug_selector(|| "undo-hit".into())
            .child("Undo")
            .into_any_element();
        let preview = div()
            .debug_selector(|| "stepper-hit".into())
            .flex_none()
            .child(moon_ui::MoonStepper::new("probe-count").render())
            .into_any_element();
        div()
            .relative()
            .w(px(width))
            .h(px(COMPACT_HEIGHT / self.0))
            .debug_selector(|| "viewport".into())
            .child(
                div()
                    .w(px(inner))
                    .debug_selector(|| "controls".into())
                    .child(super::lite_columns(
                        div().into_any_element(),
                        div().truncate().child("W".repeat(80)).into_any_element(),
                        preview,
                        super::stack_preview(inner, cx),
                        cx,
                    )),
            )
            .child(presets::notices(
                Some(&format!("{} 2 AUTO", "界".repeat(64))),
                Some((&"W".repeat(64), undo)),
                MoonPalette::active(cx),
                cx,
            ))
    }
}

/// The deferred popup closes before a toast appears. No row or undo hitbox crosses the window.
#[gpui::test]
fn p3_fix_scaled_picker_overlays(cx: &mut gpui::TestAppContext) {
    let source = picker_source();
    for method in ["fn picker_notice(", "fn show_notice("] {
        let body = source
            .split_once(method)
            .expect("notification")
            .1
            .split_once("cx.notify()")
            .expect("repaint")
            .0;
        assert!(body.contains("self.lite_settings_open = false"));
    }
    for theme in [
        moon_core::config::UiThemeMode::Light,
        moon_core::config::UiThemeMode::Dark,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.),
                app,
            )
        });
        for zoom in [1., 1.25, 2.] {
            let window = cx.add_window(move |_, _| CompactProbe(zoom));
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|w, c| {
                    let _ = w.draw(c);
                });
            }
            for (host, control) in [("viewport", "undo-hit"), ("controls", "stepper-hit")] {
                let parent = visual.debug_bounds(host).expect("host");
                let child = visual.debug_bounds(control).expect("control");
                assert!(
                    child.size.width > px(0.)
                        && child.left() >= parent.left()
                        && child.right() <= parent.right()
                        && child.bottom() <= parent.bottom(),
                    "{control} {zoom} {parent:?} {child:?}"
                );
            }
        }
    }
}

/// Every shipped preset of one mode, then a one-letter name that is certain to take one line.
struct NamesProbe {
    mode: moon_core::config::presets::PresetMode,
    writable: bool,
    actions: Rc<std::cell::RefCell<Vec<presets::Action>>>,
}

impl Render for NamesProbe {
    /// Lay the real catalogue out at the width the popup gives it in this window.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = super::picker::content_limit(window.viewport_size().width.into(), cx);
        let mut list = presets::rows(Default::default(), "GROUP_A", self.mode, [1280., 720.], &[]);
        list.push(presets::Row {
            id: PresetId::user("example"),
            name: "X".into(),
            description: "X".into(),
            active: false,
            edited: false,
            own: true,
        });
        let actions = self.actions.clone();
        div().w(px(width)).child(presets::catalogue(
            &list,
            &presets::Picker::default(),
            presets::Picker::default().problem(self.writable, false),
            Rc::new(move |action, _, _| actions.borrow_mut().push(action)),
            super::picker::Room::new(width, window),
            MoonPalette::active(cx),
            cx,
        ))
    }
}

/// Mount the shipped catalogue in the light theme. `width` is what the scale leaves for the
/// content.
fn names_window(
    cx: &mut gpui::TestAppContext,
    probe: NamesProbe,
    width: f32,
    zoom: f32,
) -> gpui::VisualTestContext {
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        )
    });
    let window = cx.open_window(gpui::size(px(width * zoom), px(900. * zoom)), |_, _| probe);
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.update(|w, c| w.set_content_zoom(zoom, c));
    visual.simulate_frame();
    visual.simulate_frame();
    visual
}

/// A press on the circle selects its preset once. A locked catalogue ignores it.
#[gpui::test]
fn preset_circle_selects_exactly_once(cx: &mut gpui::TestAppContext) {
    // The descriptions above this row wrap differently in each language.
    // Hold its layout steady from measurement through mouse-up.
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        check_preset_circle(cx, language.code());
    }
}

/// Check both permission states on the same translated catalogue.
fn check_preset_circle(cx: &mut gpui::TestAppContext, language: &str) {
    use moon_core::config::presets::PresetMode;
    for writable in [true, false] {
        let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
        let probe = NamesProbe {
            mode: PresetMode::Manual,
            writable,
            actions: actions.clone(),
        };
        let mut visual = names_window(cx, probe, 1280., 1.);
        let circle = visual
            .debug_bounds("preset-radio-builtin.scalping:box")
            .expect("circle");
        visual.simulate_click(circle.center(), gpui::Modifiers::none());
        if writable {
            assert!(
                matches!(actions.borrow().as_slice(),
                    [presets::Action::Select(id)] if *id == PresetId::builtin("scalping")),
                "{language}: {} actions",
                actions.borrow().len()
            );
        } else {
            assert!(
                actions.borrow().is_empty(),
                "{language}: locked preset acted"
            );
        }
        visual.update(|w, _| w.remove_window());
    }
}

/// Every shipped name takes one line. In the narrowest window a name of several words may wrap
/// between them, and a single word still stays whole.
#[gpui::test]
fn builtin_preset_names_stay_on_one_line_at_every_scale(cx: &mut gpui::TestAppContext) {
    use moon_core::config::presets::PresetMode;
    crate::test_locale::warm();
    const NAMES: [&str; 5] = [
        "preset-name-0",
        "preset-name-1",
        "preset-name-2",
        "preset-name-3",
        "preset-name-4",
    ];
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for mode in [PresetMode::Manual, PresetMode::Auto] {
            for zoom in [1., 1.15, 1.25, 1.3, 1.5, 2.] {
                for width in [COMPACT_HEADER_W / 2., COMPACT_HEADER_W, 1280.] {
                    let probe = NamesProbe {
                        mode,
                        writable: true,
                        actions: Default::default(),
                    };
                    let list =
                        presets::rows(Default::default(), "GROUP_A", mode, [1280., 720.], &[]);
                    let mut visual = names_window(cx, probe, width, zoom);
                    let cells: Vec<_> = NAMES
                        .into_iter()
                        .filter_map(|id| visual.debug_bounds(id))
                        .collect();
                    let (line, shipped) = cells.split_last().expect("reference row");
                    assert_eq!(shipped.len(), list.len());
                    for (cell, row) in shipped.iter().zip(&list) {
                        if width < COMPACT_HEADER_W && row.name.contains(' ') {
                            continue;
                        }
                        assert_eq!(
                            cell.size.height, line.size.height,
                            "{language:?} {} at {width} x{zoom}: {cell:?}",
                            row.name
                        );
                    }
                    visual.update(|w, _| w.remove_window());
                }
            }
        }
    }
}

/// Press and release one key, as a keyboard does.
fn press_key(visual: &mut gpui::VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).expect("key");
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    visual.simulate_frame();
}

/// The row lights up over its whole area, so every part of it selects, once. The delete button
/// standing in the row only deletes, and a locked catalogue takes no press at all.
#[gpui::test]
fn the_whole_lit_row_selects_exactly_once(cx: &mut gpui::TestAppContext) {
    use moon_core::config::presets::PresetMode;
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    for writable in [true, false] {
        let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
        let probe = NamesProbe {
            mode: PresetMode::Manual,
            writable,
            actions: actions.clone(),
        };
        let mut visual = names_window(cx, probe, 1280., 1.);
        let row = visual.debug_bounds("preset-row-1").expect("row");
        let name = visual.debug_bounds("preset-name-1").expect("name");
        let inset = gpui::point(px(3.), px(3.));
        for at in [
            row.origin + inset,
            row.bottom_right() - inset,
            gpui::point(row.left() + px(3.), row.center().y),
            name.center(),
        ] {
            actions.borrow_mut().clear();
            visual.simulate_click(at, gpui::Modifiers::none());
            let taken = actions.borrow();
            if writable {
                assert!(
                    matches!(taken.as_slice(), [presets::Action::Select(_)]),
                    "{at:?} in {row:?}: {} actions",
                    taken.len()
                );
            } else {
                assert!(taken.is_empty(), "a locked row acted at {at:?}");
            }
        }
        actions.borrow_mut().clear();
        let delete = visual.debug_bounds("preset-delete").expect("delete");
        visual.simulate_click(delete.center(), gpui::Modifiers::none());
        if writable {
            assert!(matches!(
                actions.borrow().as_slice(),
                [presets::Action::Delete(_)]
            ));
        } else {
            assert!(actions.borrow().is_empty());
        }
        visual.update(|w, _| w.remove_window());
    }
}

/// GPUI clicks a focused element when Enter or Space is released. A handler that also acted on
/// the press would select twice.
#[gpui::test]
fn one_key_press_selects_a_row_once(cx: &mut gpui::TestAppContext) {
    use moon_core::config::presets::PresetMode;
    let _locale = crate::test_locale::force("en");
    for key in ["enter", "space"] {
        let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
        let probe = NamesProbe {
            mode: PresetMode::Manual,
            writable: true,
            actions: actions.clone(),
        };
        let mut visual = names_window(cx, probe, 1280., 1.);
        visual.update(|w, c| w.focus_next(c));
        visual.simulate_frame();
        press_key(&mut visual, key);
        assert!(
            matches!(actions.borrow().as_slice(), [presets::Action::Select(_)]),
            "{key}: {} actions",
            actions.borrow().len()
        );
        visual.update(|w, _| w.remove_window());
    }
}

/// Acting on both the press and the release opens the controls and closes them again.
#[gpui::test]
fn one_key_press_toggles_the_controls_once(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let window = cx.open_window(gpui::size(px(COMPACT_HEADER_W / 2.), px(250.)), |_, _| {
        ControlsProbe
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_frame();
    visual.update(|w, c| w.focus_next(c));
    visual.simulate_frame();
    for (key, open) in [("enter", true), ("space", false), ("space", true)] {
        press_key(&mut visual, key);
        assert_eq!(
            visual.debug_bounds("preview-probe").is_some(),
            open,
            "{key}"
        );
    }
}

/// The preset list and the mode list draw their titles alike. A heading that names no face of its
/// own takes the popup's, and the preset popup inherits the terminal's mono.
#[gpui::test]
fn both_picker_titles_share_one_face(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    cx.update(|cx| {
        let mut heading = super::picker::heading(
            "Title".into(),
            "close",
            |_, _, _| {},
            MoonPalette::active(cx),
            cx,
        );
        assert_eq!(
            heading.text_style().font_family.as_deref(),
            Some(crate::design::ui_font()).as_deref()
        );
    });
    // Each title is the first argument of that one heading, which also sets its size and weight.
    let flat = |source: &str| source.split_whitespace().collect::<String>();
    let presets = flat(include_str!("../lite_popup.rs"));
    assert_eq!(presets.matches("\"presets.title\"").count(), 1);
    assert!(presets.contains("letmuttitle=t!(\"presets.title\")"));
    assert!(presets.contains("picker::heading(title,"));
    let modes = flat(include_str!("../../chrome/terminal_chrome.rs"));
    assert_eq!(modes.matches("\"workspace.mode.title\"").count(), 1);
    assert!(modes.contains("picker::heading(t!(\"workspace.mode.title\")"));
}
