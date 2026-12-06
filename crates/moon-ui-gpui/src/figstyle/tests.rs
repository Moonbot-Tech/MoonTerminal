//! Figure-style value and workspace-authority regressions.

// Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
// shadows the built-in attribute and makes `#[test]` expand recursively.
use super::{
    FILL_OPACITY, FigStyleTarget, LINE_OPACITY, THICKNESS, Target, WorkspaceAuthority, alpha_pct,
    pct_alpha, set_fill_opacity, set_line_opacity, set_thickness,
};
use moon_core::figures::{DEFAULT_FILL_ALPHA, DrawStyle, FigureTool};

/// Every whole per cent stores back as the same per cent, so a value the user set reads the same
/// on the next render and the 18% factory fill and a 39% import show as such.
///
/// The oracle is the percentages themselves, not the byte arithmetic: a rounding that lands one
/// byte off would show as a slider that reads 38 after being set to 39.
#[test]
fn every_whole_percent_stores_back_as_itself() {
    for pct in 0..=100 {
        let pct = pct as f32;
        assert_eq!(alpha_pct(pct_alpha(pct)), pct, "{pct}% does not round-trip");
    }
}

/// A line opacity the user can set is one of the stepper's: multiples of five from 5% to 100%,
/// whatever the slider hands over, a wheel notch from an off-grid 39% included. 0% is not one.
#[test]
fn line_opacity_lands_on_the_five_per_cent_grid_above_the_floor() {
    for raw in 0..=100 {
        let mut style = DrawStyle::default();
        set_line_opacity(&mut style, raw as f32);
        let shown = alpha_pct(style.color[3]);
        assert!(
            (5.0..=100.0).contains(&shown) && shown % 5.0 == 0.0,
            "{raw} stored as {shown}%"
        );
    }
    let mut style = DrawStyle::default();
    assert!(set_line_opacity(&mut style, 0.0));
    assert_eq!(alpha_pct(style.color[3]), LINE_OPACITY.min);
    assert!(!set_line_opacity(&mut style, LINE_OPACITY.min));
}

/// The fill slider drives the "No fill" state: 0% is off, and the first step above it is a fill at
/// 5%, not at the factory fill, which belongs to the check and the swatch.
#[test]
fn fill_opacity_zero_is_no_fill_and_five_is_a_fill() {
    let mut style = DrawStyle::default();
    assert!(set_fill_opacity(&mut style, FILL_OPACITY.min));
    assert!(!style.has_fill());
    assert!(set_fill_opacity(&mut style, 5.0));
    assert!(style.has_fill());
    assert_eq!(alpha_pct(style.fill[3]), 5.0);
    assert_ne!(style.fill[3], DEFAULT_FILL_ALPHA);
    // A notch from the factory 18% lands on the grid beside it.
    let mut factory = DrawStyle::default();
    assert!(set_fill_opacity(&mut factory, 23.0));
    assert_eq!(alpha_pct(factory.fill[3]), 25.0);
}

/// A stray fill byte of 1 reads as 0% yet paints; a move to zero must clear it, not agree with it.
#[test]
fn a_move_to_zero_clears_a_stray_fill_byte() {
    let mut style = DrawStyle::default();
    style.fill[3] = 1;
    assert_eq!(alpha_pct(style.fill[3]), 0.0);
    assert!(set_fill_opacity(&mut style, 0.0));
    assert!(!style.has_fill());
}

/// A move onto the per cent a byte already shows leaves the byte alone, so touching the slider in
/// place never rewrites a stored value the grid cannot name.
#[test]
fn a_move_onto_the_shown_percent_writes_nothing() {
    let mut style = DrawStyle::default();
    // 100 of 255 reads as 39%, off the grid; 102 reads as 40%, on it.
    style.color[3] = 102;
    assert!(!set_line_opacity(&mut style, 40.0));
    assert_eq!(style.color[3], 102);
    style.color[3] = 100;
    assert!(set_line_opacity(&mut style, 40.0));
    assert_eq!(alpha_pct(style.color[3]), 40.0);
}

/// Thickness lands on the half-pixel grid inside 0.5..=6.0; one outside it keeps its value until
/// the first move and is pulled inside by that move.
#[test]
fn thickness_snaps_to_the_half_pixel_grid_and_pulls_an_outlier_in() {
    let mut style = DrawStyle::default();
    assert!(set_thickness(&mut style, 0.4));
    assert_eq!(style.thickness, 0.5);
    assert!(set_thickness(&mut style, 2.3));
    assert_eq!(style.thickness, 2.5);
    assert!(set_thickness(&mut style, 2.2));
    assert_eq!(style.thickness, 2.0);
    assert!(!set_thickness(&mut style, 2.0));

    style.thickness = 20.0;
    assert!(set_thickness(&mut style, 100.0));
    assert_eq!(style.thickness, THICKNESS.max);
    style.thickness = 0.2;
    assert!(set_thickness(&mut style, 0.0));
    assert_eq!(style.thickness, THICKNESS.min);
}

/// Removing the group/figure mapping from `WorkspaceAuthority::guarded_core` would let an Alerts
/// settings callback edit the previously selected core after the Auto workspace moved elsewhere.
#[test]
fn alerts_authority_guards_its_figure_core_only() {
    let target = Target::Figure(FigStyleTarget {
        core: 41,
        market: "BTCUSDT".to_string(),
        id: 7,
    });
    let authority = WorkspaceAuthority::Group("desk".to_string());
    assert_eq!(authority.guarded_core(&target), Some(("desk", 41)));

    let unscoped = WorkspaceAuthority::Unscoped;
    assert_eq!(unscoped.guarded_core(&target), None);

    let defaults = Target::ToolDefaults(FigureTool::HLine);
    assert_eq!(authority.guarded_core(&defaults), None);
}

/// Removing the authority check from any of the three write funnels would leave one family of style
/// controls able to mutate a stale Alerts target even though the other family stays protected.
#[test]
fn every_style_and_switch_write_funnel_applies_workspace_authority() {
    let source = include_str!("mod.rs");
    assert_eq!(source.matches("if !authority.allows(b, target)").count(), 3);
}
