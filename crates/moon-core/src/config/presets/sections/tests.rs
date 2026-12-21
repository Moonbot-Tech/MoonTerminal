//! Section schema and workspace compatibility regressions.

use serde_json::json;

use super::columns::COLUMNS;
use super::manual_dock::MANUAL_DOCK;
use super::mode::MODE;
use super::*;
use crate::config::presets::CODECS;

/// A new field or mode restriction must not invalidate a section's initial value.
#[test]
fn factories_validate_in_every_supported_mode() {
    for section in CODECS {
        for &mode in section.modes() {
            let value = section.factory(mode);
            assert_eq!(section.validate(&value, mode), Ok(()), "{}", section.key());
        }
    }
}

/// A permissive table or wrapper would allow local widths into a shared preset.
#[test]
fn columns_refuse_widths_at_both_levels() {
    let table = json!({"visible": ["Price"], "order": ["Price"]});
    let wide = json!({"visible": ["Price"], "order": ["Price"], "widths": [100]});
    for value in [
        json!({"report": table, "orders": wide}),
        json!({"report": table, "orders": table, "widths": []}),
    ] {
        let reason = COLUMNS
            .validate(&value, PresetMode::Manual)
            .expect_err("widths must be excluded");
        assert!(reason.contains("widths"));
    }
}

/// Accepting either valid mode string would allow contradictory workspace selection.
#[test]
fn mode_must_match_the_envelope() {
    assert!(MODE.validate(&json!("auto"), PresetMode::Manual).is_err());
}

/// A valid manual dock must never replace the automatic layout.
#[test]
fn manual_dock_is_rejected_in_auto_mode() {
    let dock = MANUAL_DOCK.factory(PresetMode::Manual);
    assert!(MANUAL_DOCK.validate(&dock, PresetMode::Auto).is_err());
}

/// Zipping a shortened projection would silently import a partially decoded list.
#[test]
fn dropped_list_entry_rejects_the_entire_section() {
    let source = json!({"medium": {"slots": [{"right": true}, {"over": "invalid"}]}});
    let projected = json!({"medium": {"slots": [{"right": true}]}});
    assert_eq!(
        check_keys(&source, &projected),
        Err("list entries were dropped".into())
    );
}

/// Reject a malformed slot even when all other cards and the envelope are valid.
#[test]
fn detects_import_refuses_one_malformed_slot() {
    use crate::config::presets::{PresetError, parse_preset};

    let mut slots = vec![json!({}); crate::config::detect_view::DETECT_MAX_SLOTS];
    let file = |slots: &[Value]| {
        json!({
            "format": 1, "id": "user.sample", "name": {"text": "Sample"}, "mode": "manual",
            "sections": {"detects": {"medium": {"slots": slots}}}
        })
        .to_string()
    };
    assert!(parse_preset(&file(&slots)).is_ok());
    *slots.last_mut().expect("card has slots") = json!({"over": "invalid"});
    assert!(matches!(
        parse_preset(&file(&slots)),
        Err(PresetError::InvalidSection { key, .. }) if key == "detects"
    ));
}

/// Legacy live decoders must never turn malformed imported presentation settings into defaults.
#[test]
fn chart_import_rejects_nonportable_or_lossy_settings() {
    use super::{chart_tabs::CHART_TABS, chart_view::CHART_VIEW};
    assert_eq!(
        super::chart_tabs::split(&json!(["compare"])).expect("skipped compare"),
        (vec![], vec!["compare".to_string()])
    );
    for invalid in [json!([""]), json!(["main", "main"]), json!([{"add":7}])] {
        assert!(CHART_TABS.validate(&invalid, PresetMode::Manual).is_err());
    }
    for invalid in [
        json!({"main":{"auto_figures":[]}}),
        json!({"main":{"chart_graphics":{"last_price_line":"broken"}}}),
        json!({"main":{"candle_view":{"extra":false}}}),
    ] {
        assert!(CHART_VIEW.validate(&invalid, PresetMode::Manual).is_err());
    }
}

/// Only positive tab kinds and typed view settings may cross a profile boundary.
#[test]
fn chart_export_removes_private_text_and_routing() {
    use super::{
        chart_tabs::CHART_TABS,
        chart_view::{CHART_VIEW, ChartViews, KindView},
    };
    let mut tabs = json!(["main","add",{"add":7,"bucket":{"core":42}},"custom",{"coins":["XALPHA"],"title":"Private"},{"compare_anchor":"XALPHA"}]);
    CHART_TABS.sanitize(&mut tabs);
    assert_eq!(tabs, json!(["main", "add", "custom"]));
    let mut view = KindView::default();
    view.chart_labels.rows[0].name = "Private row".into();
    let mut value = json!(ChartViews {
        main: Some(view),
        ..Default::default()
    });
    assert!(value.to_string().contains("Private row"));
    CHART_VIEW.sanitize(&mut value);
    assert!(!value.to_string().contains("Private row"));
    CHART_VIEW
        .validate(&value, PresetMode::Auto)
        .expect("sanitized settings");
}
