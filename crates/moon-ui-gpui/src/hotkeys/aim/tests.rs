use super::*;

fn market(core: CoreId, name: &str) -> (CoreId, String) {
    (core, name.to_string())
}

/// Regression target: removing the hovered preference routes a key pressed over an AddToChart chart
/// to the window's own target, so Cancel Buy or Panic Sell executes on another core and market than
/// the cursor shows.
#[test]
fn hovered_group_chart_wins_for_market_hotkeys() {
    let hovered = market(7, "XALPHAUSDT");
    for window in [
        WindowTarget::Market(market(9, "XBETAUSDT")),
        WindowTarget::SeveralCharts,
        WindowTarget::NoChart,
    ] {
        assert_eq!(
            select_target(Some(hovered.clone()), true, window.clone()),
            WindowTarget::Market(hovered.clone())
        );
        let foreign = Some(market(11, "XGAMMAUSDT"));
        assert_eq!(select_target(foreign, false, window.clone()), window);
        assert_eq!(select_target(None, false, window.clone()), window);
    }
}
