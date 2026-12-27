use super::*;

const LATE: Duration = Duration::from_secs(600);
const EARLY: Duration = Duration::from_secs(3);

/// Both relative days move at local midnight, both month windows at the next month.
#[test]
fn mini_report_descriptor_tracks_grant_and_civil_boundary() {
    use ReportPeriodDto::{LastMonth, Month, Today, Yesterday};
    use TelegramReportAccess::{Owner, Viewer};

    let zone = TimeZone::fixed(jiff::tz::offset(-5));
    // At 00:01 UTC on January 3 it is still January 2 on the report clock.
    let now = 2 * 86400 + 60;
    for period in [Today, Yesterday, Month, LastMonth] {
        let day = if matches!(period, Today | Yesterday) {
            2
        } else {
            31
        };
        assert_eq!(
            valid_until_ms(period, now, &zone),
            Some((day * 86400 + 5 * 3600) * 1000)
        );
    }
    let scope = |access| report_scope(&access, &zone);
    assert_eq!(scope(Viewer(vec![3, 5])), scope(Viewer(vec![5, 3])));
    assert_ne!(scope(Viewer(vec![3])), scope(Viewer(vec![3, 5])));
    assert_ne!(scope(Owner), scope(Viewer(vec![])));
}

#[test]
fn another_chat_or_period_always_reads() {
    for age in [EARLY, LATE] {
        assert_eq!(reuse(false, age, true, Some(&1), Some(&1)), Reuse::Read);
        assert_eq!(reuse(false, age, false, Some(&1), Some(&1)), Reuse::Read);
    }
}

#[test]
fn within_the_ttl_the_inputs_are_not_compared() {
    assert_eq!(reuse(true, EARLY, true, Some(&1), Some(&2)), Reuse::Serve);
    assert_eq!(reuse::<u8>(true, EARLY, true, None, None), Reuse::Serve);
}

#[test]
fn another_grant_always_drops() {
    for age in [EARLY, LATE] {
        assert_eq!(reuse(true, age, false, Some(&1), Some(&1)), Reuse::Drop);
        assert_eq!(reuse(true, age, false, Some(&1), Some(&2)), Reuse::Drop);
    }
}

#[test]
fn past_the_ttl_only_unchanged_inputs_answer() {
    assert_eq!(reuse(true, LATE, true, Some(&1), Some(&1)), Reuse::Rebuild);
    assert_eq!(reuse(true, LATE, true, Some(&1), Some(&2)), Reuse::Refresh);
    assert_eq!(
        reuse(true, REPORT_CACHE_TTL, true, Some(&1), Some(&2)),
        Reuse::Refresh
    );
}

#[test]
fn past_the_ttl_an_unknown_revision_reads_as_before() {
    assert_eq!(reuse(true, LATE, true, None, Some(&1)), Reuse::Refresh);
    assert_eq!(reuse(true, LATE, true, Some(&1), None), Reuse::Refresh);
    assert_eq!(reuse::<u8>(true, LATE, true, None, None), Reuse::Refresh);
}

#[test]
fn a_moved_revision_or_language_is_a_change() {
    let inputs = |revision, locale: &str| ReportInputs {
        revision,
        locale: locale.to_string(),
        names: CoreNames::default(),
        venues: HashMap::new(),
        order: CoreOrder::new(&moon_core::config::AppConfig::headless(Vec::new())),
    };
    let rev = |a, b, c, d| ReportRevision::from_parts(a, b, c, d);
    let base = inputs(rev(1, 7, 3, 5), "en");
    assert_eq!(base, inputs(rev(1, 7, 3, 5), "en"));
    assert_ne!(base, inputs(rev(2, 7, 3, 5), "en"));
    assert_ne!(base, inputs(rev(1, 8, 3, 5), "en"));
    assert_ne!(base, inputs(rev(1, 7, 4, 5), "en"));
    assert_ne!(base, inputs(rev(1, 7, 3, 6), "en"));
    assert_ne!(base, inputs(rev(1, 7, 3, 5), "ru"));
}
