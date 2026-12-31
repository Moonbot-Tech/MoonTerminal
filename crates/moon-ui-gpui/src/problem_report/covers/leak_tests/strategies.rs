//! Stamped Strategies windows with real MoonTree, editors, histories, schemes and tables.

use super::*;
use crate::strategies::leak_fixture::Scene::*;
use crate::strategies::{
    StrategiesView,
    leak_fixture::{Adjustment, Scene},
};

/// Fill the retained caches before arming. The second armed draw also exercises paint reuse.
fn capture(scene: Scene, suffix: char, zoom: f32) -> Result<Draw, Refusal> {
    let (mut app, glyphs) = recorder(zoom);
    let width = if matches!(scene, Blocks | TreePage) {
        460.
    } else {
        2400.
    };
    let handle = app
        .open_window(size(px(width * zoom), px(1100. * zoom)), |window, cx| {
            let (view, _) = StrategiesView::report_fixture(scene, suffix, window, cx);
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(view, window, cx).bordered(false))
            })
        })
        .expect("Strategies window");
    app.update_window(handle.into(), |_, window, cx| {
        let _ = window.draw(cx);
        window.render_to_image().expect("unarmed Strategies");
        if scene == Matrix {
            let name = format!("CORE_{suffix}");
            assert!(glyphs.borrow().iter().any(|g| g.text.contains(&name)));
            assert!(!glyphs.borrow().iter().any(|g| &*g.text == "#1"));
        }
    })
    .expect("warm Strategies");
    let request = app
        .update_window(handle.into(), |_, window, cx| {
            let request = arm(window, cx).expect("arm Strategies");
            let _ = window.draw(cx);
            let _ = window.draw(cx);
            window.render_to_image().expect("armed Strategies");
            request
        })
        .expect("draw Strategies");
    app.update_window(handle.into(), |_, window, cx| {
        let map = request.take_union(window, cx);
        window.remove_window();
        map.map(|map| {
            assert!(map.frames.len() >= 2, "{scene:?}: unstamped redraw");
            Draw {
                glyphs: glyphs.take(),
                plates: map.plates,
            }
        })
    })
    .expect("Strategies draw")
}

/// The recorder retains the full run on each glyph. Compare the visible letters and
/// coordinates alone so a public count can share a shaped line with a private profit.
fn visible(draw: &Draw) -> Vec<([u32; 4], char)> {
    draw.glyphs
        .iter()
        .filter(|g| !draw.covers(g))
        .map(|g| (g.edges, g.text[g.index..].chars().next().unwrap()))
        .collect()
}

/// Fail by planted value if a surface stopped painting, its plate shrank or a wrapper disappeared.
fn private(draw: &Draw, token: &str, scene: &str) {
    let mut found = false;
    let mut broken = Draw {
        glyphs: Vec::new(),
        plates: draw.plates.clone(),
    };
    for glyph in draw.glyphs.iter().filter(|g| g.text.contains(token)) {
        // Profit shares a run with public text in two different translations.
        if token.ends_with('.') && glyph.text.contains("USDT") {
            let start = glyph.text.find(token).unwrap().saturating_sub(1);
            let end = glyph.text.find("USDT").unwrap() + 4;
            if !(start..end).contains(&glyph.index) {
                continue;
            }
        }
        assert!(draw.covers(glyph), "{scene}: leaked {token}: {glyph:?}");
        if !found {
            assert!(
                draw.plates.iter().enumerate().any(|(i, plate)| {
                    broken.plates.remove(i);
                    let leaked = !broken.covers(glyph);
                    broken.plates.insert(i, *plate);
                    leaked
                }),
                "{scene}: no independent cover for {token}"
            );
            found = true;
        }
    }
    assert!(
        found,
        "{scene}: missing {token}: {:?}",
        draw.glyphs.iter().map(|g| &g.text).collect::<HashSet<_>>()
    );
}

/// An opaque pane, a private glyph drawn elsewhere, and an unmounted tab must all fail.
fn compare(scene: &str, a: &Draw, b: &Draw, secrets: &[&str], public: &[&str]) {
    for draw in [a, b] {
        for token in secrets {
            private(draw, token, scene);
        }
        for token in public {
            let mut matching = draw
                .glyphs
                .iter()
                .filter(|g| {
                    g.text
                        .find(*token)
                        .is_some_and(|at| (at..at + token.len()).contains(&g.index))
                })
                .peekable();
            assert!(
                matching.peek().is_some() && matching.all(|g| !draw.covers(g)),
                "{scene}: missing or obscured {token}: {:?}",
                draw.glyphs.iter().map(|g| &g.text).collect::<HashSet<_>>()
            );
        }
    }
    assert_eq!(
        a.plates, b.plates,
        "{scene}: private values changed the opaque picture"
    );
    assert_eq!(visible(a), visible(b), "{scene}: public pictures differ");
}

/// Losing a cover in a cached or virtual row exposes its private glyphs after refresh.
#[test]
fn strategies_pictures_keep_only_public_text() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::strategies_pictures_keep_only_public_text"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let cases: &[(Scene, &[&str], &[&str])] = &[
                    (
                        Overview,
                        &["CORE_", "DIR_", "RULE_", "GONE_"],
                        &["MoonShot", "Drops", "Group overview"],
                    ),
                    (Search, &["FIND_", "EX_", "RULE_"], &["MoonShot"]),
                    (NoSchema, &["RULE_"], &["schema not received"]),
                    (
                        Sections,
                        &[
                            "WIRE_",
                            "LIVE_",
                            "72",
                            "EXPR_",
                            "PICK_",
                            "FF1122",
                            "LIST",
                            "INVALID_",
                            "Remove RARE",
                            "Could not remove RARE",
                        ],
                        &["OrderSize", "9.875", "formula helper", "Bybit"],
                    ),
                    (
                        Full,
                        &[
                            "WIRE_",
                            "LIVE_",
                            "EXPR_",
                            "PICK_",
                            "INVALID_",
                            "Remove RARE",
                        ],
                        &["OrderSize", "9.875"],
                    ),
                    (Multi, &["WIRE_", "EXPR_", "LIST"], &["OrderSize", "9.875"]),
                    (Pending, &["WAIT_"], &["MShotPrice"]),
                    (Timeout, &["WAIT_"], &["MShotPrice"]),
                    (
                        History,
                        &["PREV_", "SNAP_", "LIVE_", "72", "73", "74"],
                        &["OrderSize", "7 trades"],
                    ),
                    (
                        FullHistory,
                        &["PREV_", "SNAP_", "LIVE_", "72", "73", "74"],
                        &["OrderSize"],
                    ),
                    (
                        Deleted,
                        &["GONE_", "PREV_", "SNAP_"],
                        &["OrderSize", "7 trades"],
                    ),
                    (Restored, &["DRAFT_"], &["fields filled in", "MShotPrice"]),
                    (Scheme, &["CORE_", "bundle · RULE_", "NEXT_"], &["MoonShot"]),
                    (
                        OpenPlaque,
                        &["bundle · RULE_", "NEXT_"],
                        &["TriggerKey", "17"],
                    ),
                    (Matrix, &["CORE_"], &["#1", "17"]),
                    (Blocks, &["CORE_"], &["17"]),
                    (TreePage, &["DIR_", "RULE_"], &["MoonShot"]),
                    (FreeKeys, &["CORE_"], &["The selection uses no keys"]),
                    (
                        EmptyScheme,
                        &["CORE_"],
                        &["No strategy on the visible cores"],
                    ),
                    (EmptyBoard, &["CORE_"], &["Select in the tree"]),
                    (
                        Distribution,
                        &["CORE_", "RULE_", "LIST"],
                        &["XALPHA", "Bybit"],
                    ),
                    (Loading, &["LIST"], &["Bybit", "loading trades"]),
                    (Errors, &["FOLD_", "READ_"], &["Bybit"]),
                    (
                        Trades,
                        &["PAST_", "RULE_", "EXIT_", "81.", "82.", "4.50%"],
                        &["XALPHA", "trades: 7"],
                    ),
                ];
                for &(scene, secrets, public) in cases {
                    let zoom = if matches!(scene, Full | Trades | Scheme) {
                        0.75
                    } else {
                        1.
                    };
                    let a = capture(scene, 'A', zoom).expect("first picture");
                    let b = capture(scene, 'B', zoom).expect("second picture");
                    if scene == Trades {
                        let loss = capture(LosingTrade, 'A', zoom).expect("loss");
                        private(&loss, "-91.25%", "distribution loss");
                        compare("distribution returns", &a, &loss, &[], public);
                    }
                    compare(&format!("{scene:?}"), &a, &b, secrets, public);
                    if matches!(scene, History | FullHistory | Deleted) {
                        private(&a, "91.", "history");
                        private(&b, "92.", "history");
                    }
                }
                for scene in [Settings, KeyPopup] {
                    assert!(
                        matches!(capture(scene, 'A', 1.), Err(Refusal::UnwrappedLayer)),
                        "{scene:?}: open popover was accepted"
                    );
                }
                let alert = |suffix| {
                    draw(1.5, |_, cx| {
                        Surface::View(cx.new(|_| Adjustment(suffix)).into())
                    })
                };
                compare(
                    "adjusted edit",
                    &alert('A'),
                    &alert('B'),
                    &["SENT_", "KEPT_"],
                    &[],
                );
            });
        },
    );
}
