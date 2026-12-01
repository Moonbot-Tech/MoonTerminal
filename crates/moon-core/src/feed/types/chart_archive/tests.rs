use super::*;

fn failed(error: &str) -> ChartArchiveAnswer {
    ChartArchiveAnswer::Failed {
        error: error.to_string(),
    }
}

/// The text MoonProto builds for a refused `RequestServerChart` (its own test pins this format):
/// a code parsed wrong would ask a licence-less core for every market, or never retry a busy one.
#[test]
fn reads_the_core_code_out_of_moonproto_refusal_text() {
    let denied = failed("RequestServerChart failed with code 403: ChartServer access denied");
    assert_eq!(denied.code(), Some(403));
    assert!(denied.refuses_core_wide());
    assert!(!denied.is_busy());

    let old_core = failed("RequestServerChart failed with code 400: Unknown method");
    assert!(old_core.refuses_core_wide());

    let busy = failed("RequestServerChart failed with code 503: Chart downloads busy; try again");
    assert!(busy.is_busy());
    assert!(!busy.refuses_core_wide());

    let missing =
        failed("RequestServerChart failed with code 404: Market not found on ChartServer");
    assert_eq!(missing.code(), Some(404));
    assert!(!missing.refuses_core_wide() && !missing.is_busy());
}

#[test]
fn a_refusal_without_a_core_code_is_neither_core_wide_nor_busy() {
    let local = failed("market BTCUSDT is not in the retained trades scope");
    assert_eq!(local.code(), None);
    assert!(!local.refuses_core_wide() && !local.is_busy());

    let merged = ChartArchiveAnswer::Merged {
        trades: 10,
        range_ms: Some((1, 2)),
    };
    assert_eq!(merged.code(), None);
}
