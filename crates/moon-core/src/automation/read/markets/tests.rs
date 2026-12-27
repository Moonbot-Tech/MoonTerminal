use super::*;

fn row(name: &str, volume: Option<f64>) -> Row {
    let stats = volume.map(|volume_24h| MarketStats {
        volume_24h,
        ..Default::default()
    });
    Row {
        name: name.into(),
        base: "TOKEN".into(),
        quote: "USDT".into(),
        classic_name: "TOKENUSDT".into(),
        stats,
        rank: stats.and_then(|s| metric(s, "volume_24h")),
    }
}

fn fixture() -> Vec<Row> {
    vec![
        row("ZUSDT", Some(0.0)),
        row("MUSDT", None),
        row("@206", Some(7.0)),
        row("AUSDT", Some(7.0)),
    ]
}

#[test]
fn agent_market_catalogue_paginates_ties_zero_unknown_and_native_identity() {
    let mut query = MarketCatalogueQuery {
        columns: vec!["volume_24h".into()],
        sort_by: Some("volume_24h".into()),
        limit: Some(2),
        ..Default::default()
    };
    let scope = (7, 1, 5);
    let first = page(fixture(), &query, "volume_24h", "", 2, json!({}), scope).unwrap();
    assert_eq!(first["rows"][0]["market"], "@206");
    assert_eq!(first["rows"][0]["classic_name"], "TOKENUSDT");
    assert_eq!(first["rows"][1]["market"], "AUSDT");
    assert_eq!(first["next_offset"], 2);
    query.offset = 2;
    assert!(page(fixture(), &query, "volume_24h", "", 2, json!({}), scope).is_err());
    query.page_revision = first["page_revision"].as_str().map(str::to_owned);
    let mut reread = fixture();
    reread[0].stats.as_mut().unwrap().volume_1m = 42.0;
    let next = page(reread, &query, "volume_24h", "", 2, json!({}), scope).unwrap();
    assert_eq!(next["rows"][0]["stats"]["volume_24h"], 0.0);
    assert!(next["rows"][1]["stats"]["volume_24h"].is_null());
    assert!(next["next_offset"].is_null());
    assert!(page(fixture(), &query, "volume_24h", "", 2, json!({}), (8, 1, 5)).is_err());
    let mut changed = fixture();
    changed[0].name = "OTHER".into();
    assert!(page(changed, &query, "volume_24h", "", 2, json!({}), scope).is_err());
    let mut moved = fixture();
    moved[0].rank = Some(8.0);
    assert!(page(moved, &query, "volume_24h", "", 2, json!({}), scope).is_err());
}

#[test]
fn agent_market_leverage_never_calls_sdk_one_actual() {
    assert_eq!(
        balance_leverage(1)["provenance"],
        "sdk_default_or_reported_balance"
    );
    assert_eq!(
        balance_leverage(5)["provenance"],
        "retained_nondefault_sdk_balance"
    );
    assert!(balance_leverage(0)["retained_value"].is_null());
    assert!(balance_leverage(20)["source_at_ms"].is_null());
}

#[test]
fn agent_market_catalogue_ascending_sign_and_changed_rank_value_restart() {
    let query = MarketCatalogueQuery {
        sort_by: Some("delta_1h".into()),
        sort_dir: Some(SortDirection::Asc),
        ..Default::default()
    };
    let mut rows = fixture();
    rows[0].rank = Some(-2.0);
    rows[2].rank = Some(-1.0);
    rows[3].rank = Some(-3.0);
    let mut changed = fixture();
    changed[0].rank = Some(-2.1);
    changed[2].rank = Some(-1.0);
    changed[3].rank = Some(-3.0);
    let scope = (7, 1, 5);
    let first = page(rows, &query, "delta_1h", "", 4, json!({}), scope).unwrap();
    let also_ordered = page(changed, &query, "delta_1h", "", 4, json!({}), scope).unwrap();
    let expected = vec!["AUSDT", "ZUSDT", "@206", "MUSDT"];
    for result in [&first, &also_ordered] {
        let names: Vec<_> = result["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["market"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected);
    }
    assert_ne!(first["page_revision"], also_ordered["page_revision"]);
}

/// The answer promises a fraction and a UTC stamp, and the wire carries neither.
///
/// The figures are the reference terminal's own reading of one market (BICO on OKX Futures,
/// 2026-08-24, a machine at UTC+2): the wire's `-0.2313` was shown as -0.23 %, a fraction of
/// -0.002313, and the charge was due two hours before its client-local stamp read as UTC.
///
/// Regression target: passing the wire pair through states a -23.13 % funding under the answer's
/// `0.0001 = 0.01%` unit, and a next charge one time zone late.
#[test]
fn agent_market_funding_is_a_fraction_and_a_utc_time() {
    let offset_ms = 2 * 3_600_000;
    let due_utc_ms = 1_756_000_000_000;
    let (rate, next) = funding_answer(-0.2313, due_utc_ms + offset_ms, offset_ms);
    assert!((rate - -0.002313).abs() < 1e-12, "fraction, got {rate}");
    assert_eq!(next, Some(due_utc_ms));
    // A market that charges no funding has no next charge, whatever the machine's zone.
    assert_eq!(funding_answer(0.0, 0, offset_ms), (0.0, None));
}
