//! Cover singleton and aggregate accounts, both query echoes and retained mini charts.

use super::*;
use crate::screener::leak_fixture::{Scene, window as screener};

/// A second unguarded spelling in a preview, a cached caption or an empty row leaks the query or name.
#[test]
fn screener_keeps_public_market_data_visible() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::screener_keeps_public_market_data_visible"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                tools::reject_settings(crate::screener::leak_fixture::settings);
                for scene in [
                    Scene::Single,
                    Scene::PerCore,
                    Scene::Grouped,
                    Scene::Filtered,
                    Scene::DifferentFloors,
                    Scene::Levels,
                    Scene::Scanning,
                    Scene::NoExchanges,
                ] {
                    let [a, b] = ['A', 'B'].map(|suffix| {
                        draw(1.5, |window, cx| {
                            let backend = super::super::tests::dock_backend(suffix == 'B', cx);
                            Surface::Hosted(screener(scene, suffix, backend, window, cx))
                        })
                    });
                    let (private, public): (&[&str], &[&str]) = match scene {
                        Scene::Filtered | Scene::DifferentFloors => {
                            (&["QZ"], &["Market", "No rows match"])
                        }
                        Scene::Single => (
                            &["C1_", "71.", "72.", "73."],
                            &["XALPHA", "Binance Spot", "54.25", "7 /"],
                        ),
                        Scene::PerCore => (
                            &["C1_", "C2_", "EX_", "71.", "72.", "73."],
                            &["XALPHA", "54.25", "7 /"],
                        ),
                        Scene::Grouped => (
                            &["EX_", "142.", "144.", "146."],
                            &["XALPHA", "54.25", "7 /", "2 cores"],
                        ),
                        Scene::Levels => (&["EX_", "LINE_"], &["XALPHA"]),
                        Scene::Scanning => (&["EX_"], &["50", "Looking for coins"]),
                        Scene::NoExchanges => (&[], &["50", "No exchange connected"]),
                    };
                    tools::check_pair(&format!("{scene:?}"), &a, &b, private, public);
                    let venues = a.plates.iter().filter(|p| p.kind == Kind::Whole).count();
                    match scene {
                        Scene::PerCore => assert!(venues >= 3, "two rows and a preview"),
                        Scene::Grouped => assert!(venues >= 2, "one row and a preview"),
                        Scene::Levels => assert!(venues >= 3, "selector, cell and named caption"),
                        _ => {}
                    }
                }
            });
        },
    );
}
