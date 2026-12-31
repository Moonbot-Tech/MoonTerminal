//! A matched pair of registered Analytics windows with real control and table paint.

use super::*;

/// Warm caches before arming, then exercise a second draw in the same capture interval.
pub(super) fn picture(case: &str, suffix: char) -> Result<Draw, Refusal> {
    let (mut app, glyphs) = recorder(1.);
    let handle = app
        .open_window(size(px(2400.), px(1900.)), |window, cx| {
            let backend = super::super::tests::dock_backend(suffix == 'B', cx);
            let view = crate::analytics::leak_fixture::window(backend, case, suffix, window, cx);
            let host = cx.new(|_| Surface::Hosted(view));
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(host, window, cx).bordered(false))
            })
        })
        .expect("Analytics window");
    let result = app
        .update_window(handle.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let capture = arm(window, cx).expect("one active window");
            let _ = window.draw(cx);
            let _ = window.draw(cx);
            window.render_to_image().expect("Analytics scene");
            let map = capture.take_union(window, cx);
            window.remove_window();
            map
        })
        .expect("draw Analytics")?;
    if case == "summary" {
        // Only the plot spans most of the main column and both 250 + 100 px panes.
        // Removing its one plate must leave the entire painted curve unprotected.
        let plot = |p: &Plate| {
            p.right - p.left > result.width / 2 && p.bottom - p.top >= (350. * result.scale) as u32
        };
        let mut plates = result.plates.clone();
        let index = plates.iter().position(plot).expect("profit plot");
        plates.remove(index);
        assert!(!plates.iter().any(plot), "duplicate plot cover");
    }
    assert!(!result.frames.is_empty());
    Ok(Draw {
        glyphs: glyphs.take(),
        plates: result.plates,
    })
}

/// A lost wrapper must identify the exact run even when every other class is protected.
fn compare(case: &str, here: &Draw, other: &Draw, required: &[&str], public: &[&str]) {
    if case == "busy" {
        let path = moon_core::config::paths::db_dir_path()
            .display()
            .to_string();
        let mut path_glyphs = here
            .glyphs
            .iter()
            .filter(|g| g.text.contains(&path))
            .peekable();
        assert!(path_glyphs.peek().is_some(), "missing busy path");
        assert!(path_glyphs.all(|g| here.covers(g)), "exposed busy path");
    }
    let changed = here.private_against(other);
    let runs = || here.glyphs.iter().map(|g| &*g.text).collect::<HashSet<_>>();
    let exposed: HashSet<_> = changed
        .iter()
        .filter(|glyph| !here.covers(glyph))
        .map(|g| (&g.text, g.edges[1], g.edges[3]))
        .collect();
    assert!(exposed.is_empty(), "{case} exposed runs: {exposed:?}");
    if case == "summary" {
        for result in ["profitable 1", "losing 0"] {
            assert!(
                !here
                    .glyphs
                    .iter()
                    .any(|g| g.text.contains(result) && !here.covers(g)),
                "exposed result: {result}"
            );
        }
        // Both factors are above two, so this private verdict is identical in the pair.
        let mut verdict = here
            .glyphs
            .iter()
            .filter(|g| g.text.contains("excellent"))
            .peekable();
        assert!(verdict.peek().is_some(), "missing PF verdict");
        assert!(verdict.all(|g| here.covers(g)), "exposed PF verdict");
    }
    // The title occurs in both the parameter grid and the separate change card.
    if case == "schema" {
        let headings: HashSet<_> = changed
            .iter()
            .filter(|g| g.text.contains("SECTION_"))
            .map(|g| g.edges[1])
            .collect();
        assert!(
            headings.len() >= 2,
            "missing a schema heading: {headings:?}"
        );
    }
    for token in required {
        let glyph = changed
            .iter()
            .find(|g| g.text.contains(*token))
            .unwrap_or_else(|| panic!("{case} never drew private {token}: {:?}", runs()));
        let mut broken = Draw {
            glyphs: Vec::new(),
            plates: here.plates.clone(),
        };
        assert!(
            (0..here.plates.len()).any(|index| {
                let removed = broken.plates.remove(index);
                let leaked = !broken.covers(glyph);
                broken.plates.insert(index, removed);
                leaked
            }),
            "{case} needs an independent cover for {token}: {glyph:?}"
        );
    }
    for token in public {
        assert!(
            here.glyphs
                .iter()
                .any(|g| g.text.contains(*token) && !here.covers(g)),
            "{case} missing public {token}: {:?}",
            runs()
        );
    }
    let visible = |draw: &Draw| {
        draw.glyphs
            .iter()
            .filter(|g| !draw.covers(g))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        visible(here),
        visible(other),
        "{case} changed outside the covers"
    );
    assert_eq!(
        here.plates.iter().collect::<HashSet<_>>(),
        other.plates.iter().collect::<HashSet<_>>(),
        "{case} moved a cover"
    );
}

/// Cover each active page, the unit switch, retained rows, fallback messages and inline layers.
#[test]
fn analytics_private_values_never_reach_a_picture() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::analytics_private_values_never_reach_a_picture"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let cases: &[(&str, &[&str], &[&str])] = &[
                    (
                        "summary",
                        &[
                            "RULE_",
                            "CORE_",
                            "total +",
                            ".25",
                            "winrate",
                            "Profit factor",
                            "was 1.",
                            ".0%",
                        ],
                        &["XALPHA", "Winrate", "PF"],
                    ),
                    ("new-loss", &["CORE_", ".25"], &["XALPHA"]),
                    ("summary-pct", &["RULE_", "CORE_"], &["XALPHA"]),
                    ("fold", &["CORE_", ".25"], &["XALPHA"]),
                    ("undated", &["CORE_", ".25"], &["XALPHA"]),
                    ("loading", &["MASK_"], &[]),
                    ("empty", &["MASK_"], &[]),
                    ("unavailable", &["MASK_"], &[]),
                    ("busy", &["FILE_"], &[]),
                    ("error", &["FILE_", "DRIVER_", "WRITE_"], &[]),
                    ("split", &[".25"], &[]),
                    ("day", &[".25", ".0%"], &["Winrate"]),
                    ("month", &[".25", ".0% ("], &["Winrate"]),
                    ("year", &[".25"], &[]),
                    ("month-pct", &["MASK_"], &[]),
                    ("previous-error", &["FILE_", "DRIVER_"], &[]),
                    (
                        "filter",
                        &["RULE_", "NODE_", "PICK_", ".25", "2.6", "2.7"],
                        &["MoonShot"],
                    ),
                    ("folded", &["RULE_"], &["MoonShot"]),
                    ("coins", &["RULE_", "LIST_", ".25"], &["XALPHA"]),
                    ("auto", &["RULE_", ".25"], &["XALPHA"]),
                    ("coins-pct", &["RULE_", ".25"], &["XALPHA"]),
                    ("threshold-pct", &[".25"], &[]),
                    ("time-pct", &[".25"], &["MoonShot"]),
                    ("count-pct", &[".25"], &["XALPHA"]),
                    ("trades-pct", &[".25"], &[]),
                    ("schema", &["SECTION_"], &["6.75"]),
                    ("time", &["RULE_", "EDIT_", ".25"], &["MoonShot"]),
                    (
                        "ticks",
                        &["RULE_", "UNIT_", "EXIT_", "TEXT_", "725", ".25"],
                        &["XALPHA", "6.75"],
                    ),
                    (
                        "ticks-pct",
                        &["RULE_", "EXIT_", "TEXT_"],
                        &["XALPHA", "6.75"],
                    ),
                    ("ticks-empty", &["RULE_", "TEXT_"], &["6.75"]),
                    ("backtest", &["SET_", "TEXT_", "EX_"], &["XALPHA", "6.75"]),
                    ("sets", &["SET_", "FAIL_"], &[]),
                    ("rename", &["SET_"], &[]),
                    ("manage", &["SET_"], &[]),
                    ("cut", &["SET_"], &[]),
                ];
                let mut failed = Vec::new();
                // A different number of digits must not move any protected metric or neighbour.
                for case in [
                    "summary", "month", "year", "day", "filter", "coins", "time", "ticks",
                ] {
                    let short = picture(case, 'A').expect("short amount");
                    let long = picture(case, 'L').expect("long amount");
                    if std::panic::catch_unwind(|| compare(case, &short, &long, &[], &[])).is_err()
                    {
                        failed.push(case);
                    }
                }
                for &(case, required, public) in cases {
                    if std::panic::catch_unwind(|| {
                        let a = picture(case, 'A').unwrap_or_else(|e| panic!("{case}: {e:?}"));
                        let b = picture(case, 'B').unwrap_or_else(|e| panic!("{case}: {e:?}"));
                        compare(case, &a, &b, required, public);
                        compare(case, &b, &a, required, public);
                    })
                    .is_err()
                    {
                        failed.push(case);
                    }
                }
                assert!(failed.is_empty(), "failed: {failed:?}");
                for case in ["hover", "save", "copy", "confirm", "popover"] {
                    assert!(
                        matches!(picture(case, 'A'), Err(Refusal::UnwrappedLayer)),
                        "{case} escaped its layer guard"
                    );
                }
            });
        },
    );
}
