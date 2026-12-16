//! The AI access page: its layout in every language, and what a switch tells the user.
//!
//! Explicit imports (no `use super::*`, which would bring in gpui's `test` macro).

use gpui::{
    Context, IntoElement, Modifiers, ParentElement, Render, Styled, VisualTestContext, Window, div,
    point, px, size,
};
use moon_core::ai_clients::AiApp;
use moon_core::config::UiThemeMode;
use moon_core::station_api::mcp::{AdminState, GrantInfo};
use moon_ui::{MoonTheme, v_flex};
use rust_i18n::t;

use super::blocks::{self, AppLine};
use super::switch_text;
use crate::backend::ai_apps::{AppState, words};
use crate::backend::ai_switch::AiWay;
use crate::settings::general::probe_host::{host, stub, window_text};
use crate::settings::layout_probe::{ProbeSpec, sweep};

/// The page with everything on it: both cards, every state of an application, both folds open.
/// Nothing may leave the body, overlap or lose a line, in any language at any window size.
#[gpui::test]
fn the_page_fits_the_body(cx: &mut gpui::TestAppContext) {
    let states = || {
        vec![
            (AiApp::ClaudeDesktop, AppState::Confirm),
            (AiApp::ClaudeCode, AppState::Restart),
            (AiApp::ChatGpt, AppState::RestartToLeave),
            (AiApp::Antigravity, AppState::Foreign),
            (
                AiApp::Cursor,
                AppState::Elsewhere(r"D:\Trading\MoonTerminal\MoonTerminal.exe".into()),
            ),
            (AiApp::VsCode, AppState::Read(1_790_000_000)),
        ]
    };
    let zone = jiff::tz::TimeZone::UTC;
    let text = move |app, state: &AppState| words::state(app, state, &zone, 1_790_090_000);
    let drawn = text.clone();
    sweep(
        cx,
        move |window, view, size| {
            let drawn = drawn.clone();
            host(move |_, cx| {
                let cards = [AiWay::Station, AiWay::Computer]
                    .map(|way| blocks::way_card(way, true, false, Some(12), |_, _, _| {}, cx));
                let under = blocks::muted(t!("ai_access.one_way").to_string(), cx);
                let lines = states()
                    .into_iter()
                    .map(|(app, state)| {
                        AppLine {
                            id: app.id().to_owned(),
                            name: app.name().to_owned(),
                            note: words::note(app, &state),
                            state: drawn(app, &state),
                            tone: blocks::tone(&state),
                        }
                        .draw(
                            vec![stub(
                                leak(format!("button-{}", app.id())),
                                // Another copy has two: connect this one, and disconnect.
                                if app == AiApp::Cursor { 260.0 } else { 150.0 },
                                24.0,
                            )],
                            cx,
                        )
                    })
                    .collect();
                let all = t!("station_mcp.select_all").to_string();
                let ticks = blocks::core_ticks(
                    blocks::core_tick("tick-all", all, false, true, |_, _, _| {}, cx),
                    vec![blocks::core_tick(
                        "tick-1",
                        "BinF1".into(),
                        true,
                        false,
                        |_, _, _| {},
                        cx,
                    )],
                    cx,
                );
                let other = blocks::other_line(
                    "ask",
                    t!("ai_access.other.ask").to_string(),
                    None,
                    stub("button-ask", 100.0, 24.0),
                    cx,
                );
                let count = t!("ai_access.cores.count", n = 12, total = 56).to_string();
                let page = v_flex()
                    .w_full()
                    .gap(gpui::px(12.0))
                    .child(blocks::way_box(cards, vec![under], cx))
                    .child(blocks::apps_box(lines, cx))
                    .child(blocks::question_box(
                        t!("ai_access.question").to_string(),
                        stub("button-question", 150.0, 24.0),
                        cx,
                    ))
                    .child(blocks::fold(
                        "probe-cores",
                        t!("ai_access.cores.some").to_string(),
                        count,
                        Some(ticks),
                        |_, _, _| {},
                        cx,
                    ))
                    .child(blocks::fold(
                        "probe-other",
                        t!("ai_access.other.title").to_string(),
                        t!("ai_access.other.hint").to_string(),
                        Some(other),
                        |_, _, _| {},
                        cx,
                    ));
                window_text(page.into_any_element(), cx)
            })(window, view, size)
        },
        move |_| {
            let mut spec = ProbeSpec {
                container: "probe-body",
                inside: [
                    "ai-way-station",
                    "ai-way-computer",
                    "ai-question-text",
                    "button-question",
                    "probe-cores-title",
                    "probe-cores-right",
                    "probe-other-title",
                    "probe-other-right",
                    "ai-other-ask-label",
                    "button-ask",
                ]
                .map(String::from)
                .to_vec(),
                no_overlap: vec![
                    ["ai-way-station", "ai-way-computer"]
                        .map(String::from)
                        .to_vec(),
                    ["ai-question-text", "button-question"]
                        .map(String::from)
                        .to_vec(),
                    ["probe-cores-title", "probe-cores-right"]
                        .map(String::from)
                        .to_vec(),
                    ["probe-other-title", "probe-other-right"]
                        .map(String::from)
                        .to_vec(),
                ],
                wraps: vec![
                    (
                        "ai-way-station-works".into(),
                        t!("ai_access.way.station_works").to_string(),
                    ),
                    (
                        "ai-question-text".into(),
                        t!("ai_access.question").to_string(),
                    ),
                ],
                last: Some("ai-other-ask".into()),
                ..Default::default()
            };
            for (app, state) in states() {
                let part = |part: &str| format!("ai-app-{}-{part}", app.id());
                let button = format!("button-{}", app.id());
                spec.inside
                    .extend([part("name"), part("state"), button.clone()]);
                spec.no_overlap
                    .push(vec![part("name"), part("state"), button]);
                spec.wraps.push((part("state"), text(app, &state)));
            }
            spec
        },
    );
}

/// `debug_selector` stubs take a `'static` name.
fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// Who loses access is named before the switch; with nobody connected nothing is claimed, and a
/// station that was not read is never taken for one without clients.
#[test]
fn a_switch_names_who_loses_access() {
    let _locale = crate::test_locale::force("en");
    let mut station = AdminState::default();
    let nobody = switch_text(AiWay::Computer, Some(&station), &[]);
    assert_eq!(nobody, t!("ai_access.switch.then_computer"));
    assert!(switch_text(AiWay::Computer, None, &[]).contains("revoked"));
    station.grants = vec![GrantInfo {
        id: "g".into(),
        client_name: "Claude".into(),
        access: Vec::new(),
        created_ms: 0,
        last_access_ms: None,
        requested: None,
    }];
    let named = switch_text(AiWay::Computer, Some(&station), &[]);
    assert!(named.contains("Claude") && named.contains("revoked"));
    let back = switch_text(AiWay::Station, Some(&station), &["Cursor".to_owned()]);
    assert!(back.contains("Cursor") && !back.contains("Claude"));
}

/// A window with one fold, and how often it was toggled.
struct Folded {
    toggled: usize,
}

impl Render for Folded {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = cx.listener(|this, _: &(), _, cx| {
            this.toggled += 1;
            cx.notify();
        });
        let fold = blocks::fold("probe", "Title".into(), "1".into(), None, toggle, cx);
        div().size_full().p(px(20.0)).child(fold)
    }
}

/// The caret once toggled the fold on its own and the row under it a second time, so a click aimed
/// at the arrow did nothing at all.
#[gpui::test]
fn a_click_anywhere_on_a_fold_toggles_it_once(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        let config = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0);
        MoonTheme::install_config(config, app);
    });
    let window = cx.open_window(size(px(400.0), px(200.0)), |_, _| Folded { toggled: 0 });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.update(|window, app| {
        let _ = window.draw(app);
    });
    let head = visual.debug_bounds("probe-head").expect("the fold's row");
    let title = visual
        .debug_bounds("probe-title")
        .expect("the fold's title");
    // The caret stands between the row's edge and the title.
    let caret = point((head.left() + title.left()) / 2.0, head.center().y);
    for (clicks, at) in [(1, caret), (2, title.center())] {
        visual.simulate_click(at, Modifiers::default());
        visual.run_until_parked();
        let toggled = window
            .update(&mut visual, |fold, _, _| fold.toggled)
            .unwrap();
        assert_eq!(toggled, clicks, "clicked at {at:?}");
    }
}

/// A user without a station must not meet the word on this page, in any language. Only the choice
/// and the switch name it, and they are drawn where there is one.
#[test]
fn without_a_station_the_page_never_mentions_one() {
    let about_it = ["way.", "switch.", "both", "one_way", "keep_station"];
    let locales = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    for (language, word) in [
        ("ru", "станци"),
        ("en", "station"),
        ("es", "estaci"),
        ("uk", "станці"),
        ("tr", "stasyon"),
        ("pt", "estaç"),
        ("vi", "trạm"),
        ("zh", "服务站"),
    ] {
        let file = locales
            .join(language)
            .join(format!("ai_access.{language}.yml"));
        let text = std::fs::read_to_string(&file).expect("the page's dictionary");
        let mut named = 0;
        for line in text.lines() {
            let Some((key, value)) = line
                .strip_prefix("ai_access.")
                .and_then(|line| line.split_once(": "))
            else {
                continue;
            };
            let says = value.to_lowercase().contains(word);
            if about_it.iter().any(|start| key.starts_with(start)) {
                named += usize::from(says);
            } else {
                assert!(!says, "{language} {key}: {value}");
            }
        }
        // The word itself is right: the choice uses it.
        assert!(named > 3, "{language}: {word}");
    }
}
