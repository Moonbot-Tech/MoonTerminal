//! A matched pair of registered Analytics windows with real control and table paint.

use super::*;

/// Warm caches before arming, then exercise a second draw in the same capture interval.
fn picture(case: &str, suffix: char) -> Result<Draw, Refusal> {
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
    assert!(!result.frames.is_empty());
    Ok(Draw {
        glyphs: glyphs.take(),
        plates: result.plates,
    })
}

/// A lost wrapper must identify the exact run even when every other class is protected.
fn compare(case: &str, here: &Draw, other: &Draw, required: &[&str], public: &[&str]) {
    let changed = here.private_against(other);
    let runs = || here.glyphs.iter().map(|g| &*g.text).collect::<HashSet<_>>();
    for glyph in &changed {
        assert!(here.covers(glyph), "{case} exposed {glyph:?}");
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
                    ("summary", &["RULE_", "CORE_", ".25"], &["XALPHA", "75"]),
                    ("new-loss", &["CORE_", ".25"], &["XALPHA"]),
                    ("summary-pct", &["RULE_", "CORE_"], &["XALPHA", "7.25%"]),
                    ("fold", &["CORE_", ".25"], &["XALPHA"]),
                    ("undated", &["CORE_", ".25"], &["XALPHA"]),
                    ("loading", &["MASK_"], &[]),
                    ("empty", &["MASK_"], &[]),
                    ("unavailable", &["MASK_"], &[]),
                    ("error", &["FILE_", "DRIVER_", "WRITE_"], &[]),
                    ("split", &[".25"], &[]),
                    ("day", &[".25"], &["75"]),
                    ("month", &[".25"], &["75"]),
                    ("year", &[".25"], &[]),
                    ("month-pct", &["MASK_"], &["7.25%"]),
                    ("previous-error", &["FILE_", "DRIVER_"], &[]),
                    ("filter", &["RULE_", "NODE_", "PICK_", ".25"], &["MoonShot"]),
                    ("folded", &["RULE_"], &["MoonShot"]),
                    ("coins", &["RULE_", "LIST_", ".25"], &["XALPHA"]),
                    ("auto", &["RULE_", ".25"], &["XALPHA"]),
                    ("coins-pct", &["RULE_"], &["XALPHA", "7.25%"]),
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
                for &(case, required, public) in cases {
                    let a = picture(case, 'A').unwrap_or_else(|e| panic!("{case}: {e:?}"));
                    let b = picture(case, 'B').unwrap_or_else(|e| panic!("{case}: {e:?}"));
                    compare(case, &a, &b, required, public);
                    compare(case, &b, &a, required, public);
                }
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
