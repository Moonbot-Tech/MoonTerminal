use super::*;

/// An offset plot must invert the shader's snapped coordinate within half a pixel.
#[test]
fn price_at_inverts_the_plotted_row() {
    let rows = super::PriceRows {
        top: 60.,
        bottom: 560.,
        view_price0: 12.5,
        price_to_px: 25.,
    };
    for (y, price) in [(60., 32.5), (260., 24.5), (560., 12.5)] {
        assert_eq!(rows.price_at(y), price);
        assert_eq!(rows.row(price as f32, 0.), y);
    }
}

/// A 100 px plot from y = 0 to y = 100, price 100 at the bottom, one pixel per 0.01.
fn rows() -> PriceRows {
    PriceRows {
        top: 0.0,
        bottom: 100.0,
        view_price0: 100.0,
        price_to_px: 100.0,
    }
}

const AMBER: [f32; 4] = [0.8, 0.6, 0.36, 0.82];

fn level(price: f32) -> LineInstance {
    wanted_level(true, Some(price), AMBER, 1.0).expect("a usable price draws a level")
}

/// Breakage: dropping the switch or the price filter would draw a level the user turned off, or a
/// line at zero across the bottom of every chart that has no price yet.
#[test]
fn no_level_without_the_switch_or_a_usable_price() {
    assert!(wanted_level(false, Some(100.5), AMBER, 1.0).is_none());
    assert!(wanted_level(true, None, AMBER, 1.0).is_none());
    assert!(wanted_level(true, Some(0.0), AMBER, 1.0).is_none());
    assert!(wanted_level(true, Some(f32::NAN), AMBER, 1.0).is_none());
    let line = level(100.5);
    assert_eq!(
        line.style, LEVEL_STYLE_DASHED,
        "dashed, never read as an order"
    );
    assert_eq!(
        line.color, AMBER,
        "the theme's price-line colour, alpha included"
    );
}

/// The stroke is one LOGICAL pixel: two physical on a 2x display, never thinner than one.
#[test]
fn the_stroke_follows_the_display_scale() {
    assert_eq!(
        wanted_level(true, Some(1.0), AMBER, 2.0).unwrap().thickness,
        2.0
    );
    assert_eq!(
        wanted_level(true, Some(1.0), AMBER, 0.5).unwrap().thickness,
        1.0
    );
}

/// The render-model rule: a new trade that lands on the SAME pixel row uploads nothing and asks
/// for no present. Breakage: comparing prices instead of rows would re-upload and repaint on every
/// trade of a liquid market.
#[test]
fn a_price_inside_the_same_row_changes_nothing() {
    let drawn = level(100.500);
    assert!(level_update(Some(&drawn), Some(level(100.501)), rows()).is_none());
    assert!(level_update(Some(&drawn), Some(level(100.500)), rows()).is_none());
}

/// A price that crosses into another row replaces the instance.
#[test]
fn a_price_on_another_row_replaces_the_level() {
    let drawn = level(100.50);
    let next = level_update(Some(&drawn), Some(level(100.52)), rows())
        .expect("two rows apart")
        .expect("still drawn");
    assert_eq!(next.price, 100.52);
}

/// Breakage: keying the gate on the row under the scale the level was DRAWN at would leave a
/// stale price on screen after a zoom-in made the sub-pixel difference several pixels wide.
#[test]
fn a_zoom_rechecks_the_drawn_price_under_the_new_scale() {
    let drawn = level(100.500);
    let wanted = level(100.501);
    assert!(level_update(Some(&drawn), Some(wanted), rows()).is_none());
    // Zoomed in a hundredfold around the price: 0.001 is now ten rows.
    let zoomed = PriceRows {
        price_to_px: 10_000.0,
        view_price0: 100.495,
        ..rows()
    };
    assert!(level_update(Some(&drawn), Some(wanted), zoomed).is_some());
}

/// Above or below the plot the level cannot be seen, so its moves there upload nothing.
#[test]
fn moves_outside_the_plot_upload_nothing() {
    // Price 102 and 103 both sit far above a plot that shows 100.00..101.00.
    assert!(level_update(Some(&level(102.0)), Some(level(103.0)), rows()).is_none());
    // Coming back into view is a change.
    assert!(level_update(Some(&level(102.0)), Some(level(100.5)), rows()).is_some());
}

/// Switching on, switching off and a theme change each replace the instance.
#[test]
fn appearance_and_presence_changes_replace_the_level() {
    assert!(matches!(
        level_update(None, Some(level(100.5)), rows()),
        Some(Some(_))
    ));
    assert!(matches!(
        level_update(Some(&level(100.5)), None, rows()),
        Some(None)
    ));
    assert!(level_update(None, None, rows()).is_none());
    let light = wanted_level(true, Some(100.5), [0.65, 0.43, 0.18, 0.82], 1.0);
    assert!(level_update(Some(&level(100.5)), light, rows()).is_some());
}

/// A view that is not set up yet must not report a different row on every sync.
#[test]
fn an_unset_view_reports_a_stable_row() {
    let unset = PriceRows {
        price_to_px: f32::NAN,
        ..rows()
    };
    assert!(level_update(Some(&level(100.5)), Some(level(100.9)), unset).is_none());
}
