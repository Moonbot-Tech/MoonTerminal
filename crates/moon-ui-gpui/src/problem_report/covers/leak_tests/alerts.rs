//! A confirmed figure with a named strategy in the production Alerts dock.

use crate::panels::AlertsPanel;
use gpui::{App, Entity};

/// The alert's owner and strategy vary independently of the active chart.
pub(super) fn seed(view: Entity<AlertsPanel>, suffix: char, cx: &mut App) {
    view.update(cx, |panel, _| {
        panel.show_alert_fixture(format!("CORE_{suffix}"), format!("RULE_{suffix}"))
    });
}
