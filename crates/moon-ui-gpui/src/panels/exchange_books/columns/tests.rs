//! Eligibility, ordering and empty-state regressions for exchange books.

use super::*;

/// The usual window, in which only the main chart draws its book.
fn build_columns(chart: &ChartMarket, cores: &[CoreFacts]) -> (Vec<ColumnSpec>, PanelState) {
    super::build_columns(chart, cores, &HashSet::from([chart.venue.clone()]))
}

/// A synthetic spot or futures book, independent of any connected session.
fn venue(exchange: &str, spot: bool) -> VenueKey {
    VenueKey {
        exchange: exchange.into(),
        spot,
    }
}

/// A chart that already includes the futures book on the first venue.
fn chart(coin: &str) -> ChartMarket {
    ChartMarket {
        core: 1,
        venue: venue("A", false),
        coin: coin.into(),
        quote: "USDT".into(),
    }
}

/// Keep market identifiers opaque so eligibility must use the raw listing tokens.
fn core(id: CoreId, exchange: &str, coin: &str, quote: &str) -> CoreFacts {
    CoreFacts {
        core: id,
        name: format!("CORE_{id}"),
        order: id as usize,
        venue: venue(exchange, false),
        connected: true,
        access: CoreAccess::Trade,
        listing: Listing::Listed {
            market: format!("@{id}"),
            coin: coin.into(),
            quote: quote.into(),
        },
        size_usdt: None,
    }
}

/// A negative listing cannot overwrite the actual reason another market is excluded.
#[test]
fn an_unlisted_venue_does_not_hide_other_quotes_or_workspace_exclusions() {
    let mut missing = core(2, "B", "XALPHA", "USDT");
    missing.listing = Listing::NotListed;
    let chart = chart("XALPHA");
    assert_eq!(
        build_columns(&chart, std::slice::from_ref(&missing)).1,
        PanelState::Nowhere
    );
    let mut other = core(3, "C", "XALPHA", "USDC");
    for reason in [Exclusion::Quote, Exclusion::Workspace] {
        if reason == Exclusion::Workspace {
            other.access = CoreAccess::None;
        }
        let (_, state) = build_columns(&chart, &[missing.clone(), other.clone()]);
        assert_eq!(
            state,
            PanelState::NoneFit {
                excluded: vec![("CORE_3".into(), reason)]
            }
        );
    }
}

/// Canonical coin matching or grouping before filtering could admit an unsafe picker entry.
#[test]
fn rejects_scaled_coins_other_quotes_and_forbidden_cores() {
    let mut cores = vec![
        core(1, "A", "PEPE", "USDT"),
        core(2, "B", "1000PEPE", "USDT"),
        core(3, "B", "PEPE", "USDC"),
        core(4, "B", "PEPE", "USDT"),
    ];
    cores[3].access = CoreAccess::None;
    assert_eq!(
        build_columns(&chart("PEPE"), &cores),
        (
            vec![],
            PanelState::NoneFit {
                excluded: vec![
                    ("CORE_2".into(), Exclusion::Scale),
                    ("CORE_3".into(), Exclusion::Quote),
                    ("CORE_4".into(), Exclusion::Workspace),
                ],
            }
        )
    );
    cores.push(core(5, "B", "PEPE", "USDT"));
    let (columns, state) = build_columns(&chart("PEPE"), &cores);
    assert_eq!(state, PanelState::Columns);
    assert_eq!(columns.len(), 1);
    assert_eq!(columns[0].cores, [5]);
    assert_eq!(columns[0].market.as_deref(), Some("@5"));
}

/// A folded family key would put a dated future on the underlying coin's ladder.
#[test]
fn dated_contract_is_a_distinct_instrument() {
    let cores = [
        core(1, "A", "SOL", "USDT"),
        core(2, "B", "SOL_0925", "USDT"),
    ];
    assert_eq!(
        build_columns(&chart("SOL"), &cores).1,
        PanelState::NoneFit {
            excluded: vec![("CORE_2".into(), Exclusion::Instrument)],
        }
    );
}

/// Switching the chart to the multiplied market must keep the original scale warning.
#[test]
fn numeric_prefix_on_the_chart_is_also_a_scale_difference() {
    let cores = [
        core(1, "A", "1000PEPE", "USDT"),
        core(2, "B", "PEPE", "USDT"),
    ];
    assert_eq!(
        build_columns(&chart("1000PEPE"), &cores).1,
        PanelState::NoneFit {
            excluded: vec![("CORE_2".into(), Exclusion::Scale)],
        }
    );
}

/// Sorting by ID or dropping offline cores would change the default picker and column order.
#[test]
fn groups_by_exchange_and_kind_in_user_order() {
    let mut first = core(8, "B", "PEPE", "USDT");
    first.order = 1;
    first.connected = false;
    first.listing = Listing::NotListed;
    let mut spot = core(2, "A", "PEPE", "USDT");
    spot.venue.spot = true;
    spot.listing = Listing::NotListed;
    let mut later = core(3, "B", "PEPE", "USDT");
    later.size_usdt = Some(100.0);
    let cores = [later, spot, first, core(1, "A", "PEPE", "USDT")];
    let (columns, state) = build_columns(&chart("PEPE"), &cores);
    assert_eq!(state, PanelState::Columns);
    assert_eq!(
        columns,
        [
            ColumnSpec {
                venue: venue("B", false),
                cores: vec![8, 3],
                market: Some("@3".into()),
                loading: false,
            },
            ColumnSpec {
                venue: venue("A", true),
                cores: vec![2],
                market: None,
                loading: false,
            },
        ]
    );
}

/// The remaining venue keeps its own reason. Only a core outside this workspace is no venue of
/// the window, so it does not deny that all of them are open.
#[test]
fn every_venue_at_the_charts_does_not_hide_why_another_is_missing() {
    let chart = chart("XALPHA");
    let at_charts = HashSet::from([venue("A", false), venue("B", false)]);
    let open = [
        core(1, "A", "XALPHA", "USDT"),
        core(2, "B", "XALPHA", "USDT"),
    ];
    let state = |last: CoreFacts| {
        let mut cores = open.to_vec();
        cores.push(last);
        super::build_columns(&chart, &cores, &at_charts).1
    };
    assert_eq!(
        super::build_columns(&chart, &open, &at_charts),
        (vec![], PanelState::AllAtCharts)
    );
    let other_quote = core(3, "C", "XALPHA", "USDC");
    assert_eq!(
        state(other_quote.clone()),
        PanelState::NoneFit {
            excluded: vec![("CORE_3".into(), Exclusion::Quote)]
        }
    );
    let mut missing = other_quote.clone();
    missing.listing = Listing::NotListed;
    assert_eq!(state(missing), PanelState::Nowhere);
    let mut outside = other_quote;
    outside.access = CoreAccess::None;
    assert_eq!(state(outside), PanelState::AllAtCharts);
}

/// Counting connected cores would hide other configured venues during an outage.
#[test]
fn single_core_prompt_depends_on_configuration() {
    let mut cores = [core(1, "A", "PEPE", "USDT"), core(2, "B", "PEPE", "USDT")];
    assert_eq!(
        build_columns(&chart("PEPE"), &cores[..1]),
        (vec![], PanelState::OneCore)
    );
    cores[1].connected = false;
    let (columns, state) = build_columns(&chart("PEPE"), &cores);
    assert_eq!(state, PanelState::Columns);
    assert_eq!(columns[0].cores, [2]);
    cores[1].connected = true;
    cores[0].connected = false;
    assert_eq!(
        build_columns(&chart("PEPE"), &cores[..1]).1,
        PanelState::OneCore
    );
    assert_eq!(build_columns(&chart("PEPE"), &cores).1, PanelState::Columns);
    cores[0].connected = true;
    cores[1].venue = venue("A", false);
    assert_eq!(
        build_columns(&chart("PEPE"), &cores),
        (vec![], PanelState::AllAtCharts)
    );
}

/// A delayed catalog must not announce an absent coin or overwrite a known venue listing.
#[test]
fn loading_is_distinct_from_unlisted_and_resolves_per_venue() {
    let mut cores = [
        core(1, "A", "PEPE", "USDT"),
        core(2, "B", "PEPE", "USDT"),
        core(3, "B", "PEPE", "USDT"),
    ];
    cores[1].listing = Listing::Loading;
    let (columns, state) = build_columns(&chart("PEPE"), &cores[..2]);
    assert_eq!(state, PanelState::Columns);
    assert!(columns[0].loading);
    assert_eq!(columns[0].market, None);
    assert_eq!(columns[0].cores, [2]);

    let (listed, _) = build_columns(&chart("PEPE"), &cores);
    assert_eq!(listed[0].market.as_deref(), Some("@3"));
    assert!(!listed[0].loading);
    cores[2].listing = Listing::NotListed;
    assert!(build_columns(&chart("PEPE"), &cores).0[0].loading);
    cores[2].order = 1;
    assert!(build_columns(&chart("PEPE"), &cores).0[0].loading);
    cores[1].listing = Listing::NotListed;
    let (absent, _) = build_columns(&chart("PEPE"), &cores);
    assert!(!absent[0].loading);
    assert_eq!(absent[0].market, None);
}
