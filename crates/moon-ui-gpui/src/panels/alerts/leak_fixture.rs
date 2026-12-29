//! Populate the virtual list without a drawing subscription.

use super::{AlertsPanel, FigRow};

impl AlertsPanel {
    /// Use the confirmed branch that actually displays the assigned strategy.
    pub(crate) fn show_alert_fixture(&mut self, core_name: String, strategy: String) {
        self.rows = std::rc::Rc::new(vec![FigRow {
            core: 1,
            core_name,
            market: "XALPHA".into(),
            coin: "XALPHA".into(),
            figure: "Line".into(),
            price: 37.25,
            time_ms: 1_700_000_000_000,
            alertable: true,
            from_server: true,
            armed: true,
            alert_state: moon_core::figures::AlertState::Confirmed,
            can_arm: true,
            shared: false,
            core_online: true,
            id: 8,
            strategy_id: 1,
            strategy,
        }]);
    }
}
