use super::SampleSnapshot;
use moon_core::db::tuner::VarStats;

/// A missing completed-run baseline must never label startup report generations as new trades.
#[test]
fn no_baseline_is_never_materially_stale() {
    let snapshot = SampleSnapshot::default();
    let stats = vec![VarStats {
        n: 1000,
        ..Default::default()
    }];
    assert!(!snapshot.materially_changed(None, 86_400));
    assert!(!snapshot.materially_changed(Some(&stats), 172_800));
}

/// A first post-fit KPI response already includes new trades. It must not move the baseline.
#[test]
fn post_run_refresh_uses_the_original_sample() {
    let snapshot = SampleSnapshot::from_count(110, 100);
    let fresh = vec![VarStats {
        n: 116,
        ..Default::default()
    }];
    assert!(!snapshot.materially_changed(None, 100));
    assert!(snapshot.materially_changed(Some(&fresh), 100));
}

/// A generation-only warning would fire on one trade; floor rounding would fire before five percent.
#[test]
fn polish_only_material_scoped_growth_or_a_new_day_warns() {
    let stats = |n| {
        vec![VarStats {
            n,
            ..Default::default()
        }]
    };
    for (sample, below, enough) in [(20, 4, 5), (201, 10, 11)] {
        let snapshot = SampleSnapshot::from_count(sample, 100);
        assert!(!snapshot.materially_changed(Some(&stats(sample + 1)), 101));
        assert!(!snapshot.materially_changed(Some(&stats(sample + below)), 102));
        assert!(snapshot.materially_changed(Some(&stats(sample + enough)), 103));
        assert!(!snapshot.materially_changed(Some(&stats(sample)), 86_399));
        assert!(snapshot.materially_changed(Some(&stats(sample)), 86_400));
    }
}
