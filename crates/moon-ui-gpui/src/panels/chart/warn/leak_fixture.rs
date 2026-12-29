//! Populate both identity paths on the warning card.

use super::{ChartPanel, NewsMark, WarnCluster, cluster_card_body};
use gpui::{AnyElement, App};
use moon_ui::MoonPalette;

impl ChartPanel {
    /// Distinct names identify the reading and the affected-core list independently.
    pub(crate) fn warning_fixture(name: String, backend: &crate::Backend, cx: &App) -> AnyElement {
        let cluster = WarnCluster {
            id: 1,
            start_ms: 1_700_000_000_000,
            end_ms: None,
            reach: 1_700_000_000_000,
            cpu_peak: Some(81),
            mem_peak: None,
            ping_peak: None,
            exch_peak: None,
            conn: false,
            open: true,
            cores: vec![1],
            snap: Default::default(),
        };
        let mark = NewsMark::new(cluster.start_ms, [0]);
        cluster_card_body(
            &cluster,
            &mark,
            cluster.start_ms,
            Some((37, 46, 7, name)),
            None,
            None,
            None,
            false,
            backend,
            MoonPalette::active(cx),
            cx,
        )
    }
}
