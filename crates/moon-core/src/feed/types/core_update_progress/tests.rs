use super::*;

/// The N6 boundary inside the 7.73 series, the versions on either side, and the forms a core
/// reports without a usable letter.
#[test]
fn only_7_73_n6_and_later_versions_take_the_addressed_path() {
    assert!(addressed_update_supported(Some(773), Some("N6")));
    assert!(addressed_update_supported(Some(773), Some("n12")));
    assert!(addressed_update_supported(Some(774), Some("")));
    assert!(addressed_update_supported(Some(774), None));

    assert!(!addressed_update_supported(Some(773), Some("N5")));
    // The 7.73 release predates the N series that adds the request.
    assert!(!addressed_update_supported(Some(773), Some("")));
    assert!(!addressed_update_supported(Some(773), None));
    assert!(!addressed_update_supported(Some(773), Some("L9")));
    assert!(!addressed_update_supported(Some(773), Some("N")));
    assert!(!addressed_update_supported(Some(772), Some("N9")));
    assert!(!addressed_update_supported(None, Some("N6")));
}

/// The restart request starts four test builds later: N9 must not offer it, N10 and every later
/// version must.
#[test]
fn only_7_73_n10_and_later_versions_restart_on_request() {
    assert!(core_restart_supported(Some(773), Some("N10")));
    assert!(core_restart_supported(Some(773), Some("n11")));
    assert!(core_restart_supported(Some(774), None));

    assert!(!core_restart_supported(Some(773), Some("N9")));
    assert!(!core_restart_supported(Some(773), Some("N6")));
    assert!(!core_restart_supported(Some(773), Some("")));
    assert!(!core_restart_supported(Some(772), Some("N12")));
    assert!(!core_restart_supported(None, Some("N10")));
}

/// The Compact switch is taken from N7: N6 would drop it unanswered, N7 and every later version
/// take it.
#[test]
fn only_7_73_n7_and_later_versions_switch_compact_on_request() {
    assert!(core_extreme_memory_supported(Some(773), Some("N7")));
    assert!(core_extreme_memory_supported(Some(773), Some("N10")));
    assert!(core_extreme_memory_supported(Some(774), None));

    assert!(!core_extreme_memory_supported(Some(773), Some("N6")));
    assert!(!core_extreme_memory_supported(Some(773), Some("")));
    assert!(!core_extreme_memory_supported(Some(772), Some("N9")));
    assert!(!core_extreme_memory_supported(None, Some("N7")));
}

/// The saved trade chart is served from N12: N11 stays silent on the request, N12 and every
/// later version answer it.
#[test]
fn only_7_73_n12_and_later_versions_serve_the_saved_trade_chart() {
    assert!(report_chart_supported(Some(773), Some("N12")));
    assert!(report_chart_supported(Some(773), Some("n13")));
    assert!(report_chart_supported(Some(774), None));

    assert!(!report_chart_supported(Some(773), Some("N11")));
    assert!(!report_chart_supported(Some(773), Some("")));
    assert!(!report_chart_supported(Some(772), Some("N12")));
    assert!(!report_chart_supported(None, Some("N12")));
}

/// The deployer switch is offered from N13, the first build that refuses it over open orders or
/// a position: N12 takes the command unguarded and must not get the picker.
#[test]
fn only_7_73_n13_and_later_versions_are_offered_a_deployer_switch() {
    assert!(dex_switch_supported(Some(773), Some("N13")));
    assert!(dex_switch_supported(Some(773), Some("n14")));
    assert!(dex_switch_supported(Some(774), None));

    assert!(!dex_switch_supported(Some(773), Some("N12")));
    assert!(!dex_switch_supported(Some(773), Some("")));
    assert!(!dex_switch_supported(Some(773), None));
    assert!(!dex_switch_supported(Some(772), Some("N13")));
    assert!(!dex_switch_supported(None, Some("N13")));
}
