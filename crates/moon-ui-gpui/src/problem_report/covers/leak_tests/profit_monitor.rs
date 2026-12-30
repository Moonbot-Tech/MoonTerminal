//! Compare the actual cached monitor body across two unrelated sets of account values.

use super::*;
use crate::analytics::profit_monitor::leak_fixture::{Scene, window as monitor};

/// A wall-clock tick is independent of account data. Check it is public before comparing the rest.
fn without_clock(mut frame: Draw) -> Draw {
    let clock = |g: &Glyph| {
        let text = &*g.text;
        matches!(text.len(), 5 | 8)
            && text.bytes().enumerate().all(|(i, b)| match i {
                2 | 5 => b == b':',
                _ => b.is_ascii_digit(),
            })
    };
    for glyph in frame.glyphs.iter().filter(|g| clock(g)) {
        assert!(!frame.covers(glyph), "clock hidden: {glyph:?}");
    }
    frame.glyphs.retain(|g| !clock(g));
    frame
}

/// Expose a missing name, sum or diagnostic cover, including in the stale month and split footer.
#[test]
fn monitor_masks_results_but_preserves_dates_and_counts() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::monitor_masks_results_but_preserves_dates_and_counts"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                tools::reject_settings(crate::analytics::profit_monitor::leak_fixture::settings);
                for scene in [
                    Scene::Core,
                    Scene::Narrow,
                    Scene::Groups,
                    Scene::Exchanges,
                    Scene::Percent,
                    Scene::Split,
                    Scene::SplitExchange,
                    Scene::Days,
                    Scene::StaleDays,
                    Scene::EmptyDays,
                    Scene::LoadingDays,
                    Scene::FailedDays,
                    Scene::Failed,
                    Scene::Loading,
                    Scene::NotReady,
                    Scene::PendingDays,
                    Scene::Incomparable,
                    Scene::OutOfRange,
                ] {
                    let width = if matches!(scene, Scene::Narrow | Scene::StaleDays) {
                        310.
                    } else {
                        1100.
                    };
                    let [a, b] = ['A', 'B'].map(|suffix| {
                        without_clock(draw_scene(1.5, width, None, |window, cx| {
                            let backend = super::super::tests::dock_backend(suffix == 'B', cx);
                            Surface::Hosted(monitor(scene, suffix, backend, window, cx))
                        }))
                    });
                    if matches!(scene, Scene::Core | Scene::Days | Scene::Percent) {
                        let long = without_clock(draw_scene(1.5, width, None, |window, cx| {
                            let backend = super::super::tests::dock_backend(false, cx);
                            Surface::Hosted(monitor(scene, 'L', backend, window, cx))
                        }));
                        tools::check_pair(&format!("{scene:?} long amounts"), &a, &long, &[], &[]);
                    }
                    let (private, public): (&[&str], &[&str]) = match scene {
                        Scene::Core => (
                            &[
                                "CORE_", "WIRE_", "IDLE_", "31.", "41.", "51.", "93.", ".0%", "2.",
                            ],
                            &["Grand total", "Win rate", "PF", "Trades"],
                        ),
                        Scene::Narrow => (&["CORE_", "WIRE_", "31."], &["Profit"]),
                        Scene::Groups => (
                            &["TEAM_", ": total", "62.", "CORE_", "IDLE_"],
                            &["Ungrouped", "Grand total"],
                        ),
                        Scene::Exchanges => (
                            &["VENUE_", "DEX_", "31.", "51."],
                            &["Binance Spot", "Win rate"],
                        ),
                        Scene::Percent => (
                            &["CORE_", "WIRE_", "51.", "31.", ".0%"],
                            &["Win rate", "PF"],
                        ),
                        Scene::Split => (
                            &["TEAM_", ": total", "WIRE_", "IDLE_", "61.", "71."],
                            &["USDT", "Ungrouped", "Trades"],
                        ),
                        Scene::SplitExchange => {
                            (&["VENUE_", "DEX_", "61.", "71."], &["Binance Spot", "USDT"])
                        }
                        Scene::Days | Scene::StaleDays => (
                            &["81.", "91."],
                            &["2024-03-10", "17", "Total for period", "Unavailable"],
                        ),
                        Scene::Failed | Scene::FailedDays => (&["FILE_", "DETAIL_"], &["By core"]),
                        Scene::EmptyDays => (&[], &["No closed trades"]),
                        Scene::LoadingDays => (&[], &["Calculating"]),
                        Scene::Loading => (&[], &["Refreshing"]),
                        Scene::NotReady | Scene::PendingDays => (&[], &["Waiting for the first"]),
                        Scene::Incomparable => (&[], &["mixed or unknown"]),
                        Scene::OutOfRange => (&[], &["Period outside"]),
                    };
                    tools::check_pair(&format!("{scene:?}"), &a, &b, private, public);
                }
            });
        },
    );
}
