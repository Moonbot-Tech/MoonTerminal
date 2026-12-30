//! Capture the active editor over a real group, including the three kinds of private inspector.

use super::{Surface, draw, fixtures};
use crate::{
    persistence::chart_persist::ChartTabSpec,
    shell::{
        Shell,
        editor::{Editor, gate, session},
    },
};
use gpui::{App, AppContext, Window};
use moon_core::{
    config::{
        ChartBucket, WorkspaceMode,
        presets::{DockEngine, PresetNode, PresetTopology, Sections, drafts::KeptDraft},
    },
    venue::CoreVenue,
};
use serde_json::json;

const GROUP: &str = "UNIT_01";

pub(super) mod own;

/// The live workspace has no copies. The draft must supply the public ordinal on its own.
fn draft(selected: &str) -> KeptDraft {
    let tree = PresetTopology {
        engine: Some(DockEngine::Editor),
        center: PresetNode::Tabs {
            panels: [
                "Orders",
                "Orders~copy",
                "ExchangeBooks",
                "ChartTabs",
                "Buttons",
            ]
            .map(str::to_owned)
            .into(),
            active: Some(selected.into()),
        },
        ..Default::default()
    };
    let blocks = json!({"entries": {
        "Buttons": {"label":"PANEL_A"},
        "Orders~copy": {"label":"COPY_A","settings":{"kind":"table","cores":{"uids":[1]}}},
        "ExchangeBooks": {"settings":{"kind":"books","coin":"shared"}},
        "ChartTabs": {"settings":{"kind":"chart","shown":"custom","strip":true,"tabs":[
            {"id":"main","kind":"main","core":"active","coin":"stack"},
            {"id":"add","kind":"add","core":"active","coin":"stack","set":1},
            {"id":"custom","kind":"custom","core":{"uid":1},"coin":{"fixed":"XALPHAUSDT"},"set":100000}
        ]}}
    }});
    let sections = Sections::from([
        ("manual_dock".into(), json!(tree)),
        ("blocks".into(), blocks),
    ]);
    crate::problem_report::work::tests::pending_preset(GROUP, sections)
}

/// Resume the saved draft through its real entry gate, without scheduling profile writes.
fn edited(selected: &'static str, window: &mut Window, cx: &mut App) -> Surface {
    let backend = super::super::tests::dock_backend(false, cx);
    backend.update(cx, |b, _| {
        b.session
            .seed_venue(1, CoreVenue::identify(255, "", Some("VEN_A")), "USDT");
        let mut tab = ChartTabSpec::new(GROUP.into(), 100_000, ChartBucket::Shared);
        tab.custom_label = Some("TAB_A".into());
        tab.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
        b.chart_specs.push(tab);
    });
    Surface::Shell(resume(selected, &backend, window, cx))
}

/// Open the real group on the same backend that owns the tool windows.
fn resume(
    selected: &'static str,
    backend: &gpui::Entity<crate::Backend>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Entity<Shell> {
    backend.update(cx, |b, _| {
        b.opening_group_windows.insert(GROUP.into());
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
    });
    let shell = cx.new(|cx| {
        Shell::new(
            backend.clone(),
            GROUP.into(),
            None,
            0.,
            Default::default(),
            window,
            cx,
        )
    });
    backend.update(cx, |b, _| {
        b.opening_group_windows.remove(GROUP);
        b.group_windows.insert(
            GROUP.into(),
            window.window_handle().downcast().expect("group root"),
        );
        b.presets.drafts.put(draft(selected));
        b.persist_allowed = true;
        b.presets_writable = true;
    });
    cx.observe_new::<Editor>(move |editor, _, cx| editor.select(Some(selected.into()), cx))
        .detach();
    shell.update(cx, |s, cx| {
        session::open(s, session::Entry::Resume, window, cx)
    });
    backend.update(cx, |b, _| b.persist_allowed = false);
    assert!(gate::is_edited(backend.read(cx), window.window_handle()));
    shell
}

/// The title is public during capture. Only the covered name field may still paint the user's text.
#[test]
fn button_panel_name_is_private_in_the_inspector() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::button_panel_name_is_private_in_the_inspector"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                for scale in [1., 1.5, 2.] {
                    let frame = draw(scale, |window, cx| edited("Buttons", window, cx));
                    let mut field = false;
                    for g in frame.glyphs.iter().filter(|g| g.text.contains("PANEL_A")) {
                        field |= g.edges[0] as f32 >= (2400. - 312.) * scale;
                        assert!(frame.covers(g), "exposed {g:?} at {scale}");
                    }
                    assert!(field, "the inspector omitted the name at {scale}");
                    assert!(frame.glyphs.iter().any(|g| g.text.contains("Button panel")));
                }
            })
        },
    );
}

/// Private text must be painted under a plate or replaced before layout. Public coins stay legible.
#[test]
fn edited_window_covers_every_private_caption() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::edited_window_covers_every_private_caption"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                for selected in ["Orders~copy", "ExchangeBooks", "ChartTabs"] {
                    for scale in [1., 1.5, 2.] {
                        let frame = draw(scale, |window, cx| edited(selected, window, cx));
                        let drawn =
                            |token: &str| frame.glyphs.iter().any(|g| g.text.contains(token));
                        let mut expected = vec!["DRAFT_A", "CORE_A"];
                        // The draft name appears in both the editor strip and the header picker.
                        // A cover on the input alone must not excuse a leaked picker label.
                        let rows: std::collections::HashSet<_> = frame
                            .glyphs
                            .iter()
                            .filter(|g| g.index == 0 && g.text.contains("DRAFT_A"))
                            .map(|g| g.edges[1])
                            .collect();
                        assert!(
                            rows.len() >= 2,
                            "{selected} at {scale} omitted the draft picker: {rows:?}"
                        );
                        if selected == "ExchangeBooks" {
                            expected.push("VEN_A");
                        }
                        if selected == "ChartTabs" {
                            expected.extend(["TAB_A", "1-UNIT_01"]);
                        }
                        for token in expected {
                            assert!(
                                drawn(token),
                                "{selected} at {scale} omitted {token}: {:?}",
                                frame
                                    .glyphs
                                    .iter()
                                    .map(|g| &g.text)
                                    .collect::<std::collections::HashSet<_>>()
                            );
                        }
                        // A covered account in the group header cannot stand in for the inspector.
                        assert!(
                            frame.glyphs.iter().any(|g| g.text.contains("CORE_A")
                                && g.edges[0] as f32 >= (2400. - 312.) * scale
                                && g.edges[1] as f32 >= 100. * scale),
                            "{selected} at {scale} omitted the selected account in the inspector"
                        );
                        assert!(
                            !drawn("COPY_A"),
                            "private draft title entered the armed layout"
                        );
                        for glyph in &frame.glyphs {
                            if ["DRAFT_A", "CORE_A", "TAB_A", "VEN_A", GROUP]
                                .iter()
                                .any(|token| glyph.text.contains(token))
                            {
                                assert!(
                                    frame.covers(glyph),
                                    "{selected} at {scale} exposed {glyph:?}"
                                );
                            }
                        }
                        if selected == "ChartTabs" {
                            assert!(
                                frame
                                    .glyphs
                                    .iter()
                                    .any(|g| g.text.contains("XALPHAUSDT") && !frame.covers(g))
                            );
                        }
                    }
                }
            });
        },
    );
}

/// The same name is drawn in the common strip and in the zoomed workspace header.
/// A second conversion of the inspector's coordinates exposes the private account.
#[test]
fn mixed_scale_covers_reach_the_drawn_editor_ink() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::mixed_scale_covers_reach_the_drawn_editor_ink"
        ),
        || {
            fixtures::on_visual_stack(|| {
                use super::{Draw, arm, recorder};
                use gpui::{px, size};
                use moon_core::config::{
                    UiThemeMode,
                    presets::{EditOp, sections::look::LookSection},
                };

                let _en = crate::test_locale::force("en");
                let (mut app, glyphs) = recorder(1.);
                let handle = app
                    .open_window(size(px(2600.), px(1600.)), |w, cx| {
                        let backend = super::super::tests::dock_backend(false, cx);
                        cx.observe_new::<Editor>(|editor, _, cx| {
                            editor
                                .apply(
                                    EditOp::Look(LookSection::new(
                                        Some(UiThemeMode::Obsidian),
                                        Some(200),
                                    )),
                                    cx,
                                )
                                .unwrap();
                        })
                        .detach();
                        let shell = resume("Orders~copy", &backend, w, cx);
                        client_root(shell, w, cx)
                    })
                    .unwrap();
                app.run_until_parked();
                app.update_window(handle.into(), |_, w, cx| {
                    w.draw(cx).clear();
                    assert_eq!(w.content_zoom(), 2.);
                    assert_eq!(
                        moon_ui::MoonPalette::active(cx),
                        moon_ui::MoonPalette::OBSIDIAN
                    );
                    let capture = arm(w, cx).unwrap();
                    w.draw(cx).clear();
                    w.render_to_image().expect("editor image");
                    let map = capture.take_union(w, cx).expect("complete capture");
                    assert_eq!((map.width, map.height), (5200, 3200));
                    let scene = Draw {
                        glyphs: glyphs.take(),
                        plates: map.plates,
                    };
                    let names: std::collections::HashSet<_> = scene
                        .glyphs
                        .iter()
                        .filter(|g| g.index == 0 && g.text.contains("DRAFT_A"))
                        .map(|g| g.edges[1])
                        .collect();
                    assert!(
                        names.len() >= 2,
                        "missing common or workspace name: {names:?}"
                    );
                    let inspector_left = map.width - 312 * 2;
                    assert!(
                        scene
                            .glyphs
                            .iter()
                            .any(|g| g.text.contains("CORE_A") && g.edges[0] >= inspector_left),
                        "the inspector must draw the selected account"
                    );
                    for glyph in scene
                        .glyphs
                        .iter()
                        .filter(|g| g.text.contains("DRAFT_A") || g.text.contains("CORE_A"))
                    {
                        assert!(scene.covers(glyph), "uncovered ink: {glyph:?}");
                    }
                    w.remove_window();
                })
                .unwrap();
                app.run_until_parked();
                app.advance_clock(std::time::Duration::from_secs(5));
                app.run_until_parked();
            });
        },
    );
}

/// Keep all four registered clients alive while each produces its own covered frame.
#[test]
fn tool_captures_keep_their_own_stamps_beside_an_edited_group() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::tool_captures_keep_their_own_stamps_beside_an_edited_group"
        ),
        || {
            fixtures::on_visual_stack(check_tool_captures);
        },
    );
}

/// Use the same borderless client as the single-window glyph recorder.
fn client_root(
    view: impl Into<gpui::AnyView>,
    w: &mut Window,
    cx: &mut App,
) -> gpui::Entity<moon_ui::Root> {
    use crate::window::windowing;
    use moon_ui::Root;
    cx.new(|cx| windowing::frame(Root::new(view, w, cx).bordered(false)))
}

/// A pending draft must neither leak into a sibling picture nor make that client ineligible.
fn check_tool_captures() {
    use super::{Draw, arm, recorder};
    use crate::{
        analytics::{leak_fixture as analytics, profit_monitor::leak_fixture as monitor},
        screener::leak_fixture as screener,
        strategies::{StrategiesView, leak_fixture::Scene},
    };
    use gpui::{px, size};

    let _locale = crate::test_locale::force("en");
    let (mut app, glyphs) = recorder(1.);
    let area = size(px(2400.), px(1900.));
    let mut owner = None;
    let strategies = app
        .open_window(area, |w, cx| {
            let (view, backend) = StrategiesView::report_fixture(Scene::Overview, 'A', w, cx);
            owner = Some(backend);
            client_root(view, w, cx)
        })
        .unwrap();
    let backend = owner.unwrap();
    let group = app
        .open_window(size(px(1600.), px(900.)), |w, cx| {
            let shell = resume("Orders~copy", &backend, w, cx);
            client_root(shell, w, cx)
        })
        .unwrap();
    let analytics = app
        .open_window(area, |w, cx| {
            let view = analytics::window(backend.clone(), "summary", 'A', w, cx);
            client_root(view, w, cx)
        })
        .unwrap();
    let monitor = app
        .open_window(size(px(1100.), px(740.)), |w, cx| {
            let view = monitor::window(monitor::Scene::Core, 'A', backend.clone(), w, cx);
            client_root(view, w, cx)
        })
        .unwrap();
    let screener = app
        .open_window(area, |w, cx| {
            let view = screener::window(screener::Scene::Single, 'A', backend.clone(), w, cx);
            client_root(view, w, cx)
        })
        .unwrap();
    app.update_window(group.into(), |_, w, cx| {
        w.draw(cx).clear();
        w.render_to_image().unwrap();
        assert!(glyphs.borrow().iter().any(|g| g.text.contains("DRAFT_A")));
    })
    .unwrap();
    let clients = [
        (strategies, "RULE_", "Group overview"),
        (analytics, "CORE_", "Winrate"),
        (monitor, "CORE_", "Grand total"),
        (screener, "C1_", "XALPHA"),
    ];
    for (client, private, public) in clients {
        app.update_window(client.into(), |_, w, cx| {
            assert!(gate::is_edited(backend.read(cx), group.into()));
            assert!(!gate::is_edited(backend.read(cx), client.into()));
            w.draw(cx).clear();
            let capture = arm(w, cx).unwrap();
            for _ in 0..2 {
                w.draw(cx).clear();
            }
            w.render_to_image().expect("tool scene");
            let map = capture.take_union(w, cx).unwrap();
            assert!(map.frames.len() >= 2, "{public}: missing stamp");
            let scene = Draw {
                glyphs: glyphs.take(),
                plates: map.plates,
            };
            assert!(!scene.glyphs.iter().any(|g| g.text.contains("DRAFT_A")));
            assert!(
                scene
                    .glyphs
                    .iter()
                    .any(|g| g.text.contains(public) && !scene.covers(g)),
                "missing public {public}"
            );
            let mut hidden = scene
                .glyphs
                .iter()
                .filter(|g| g.text.contains(private))
                .peekable();
            assert!(hidden.peek().is_some(), "{public}: missing {private}");
            assert!(
                hidden.all(|g| scene.covers(g)),
                "{public}: exposed {private}"
            );
        })
        .unwrap();
    }
    for client in clients
        .map(|(client, _, _)| client)
        .into_iter()
        .chain([group])
    {
        app.update_window(client.into(), |_, w, _| w.remove_window())
            .unwrap();
    }
    app.run_until_parked();
    app.advance_clock(std::time::Duration::from_secs(5));
    app.run_until_parked();
}
