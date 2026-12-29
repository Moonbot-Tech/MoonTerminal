//! Drive the live update row alongside the history fixture in the full dock.

use super::super::{columns, live_row, updates_table};
use super::core;
use crate::panels::CoreStatusView;
use gpui::{AnyElement, App, AppContext, Entity, IntoElement, ParentElement, Styled, Window};
use moon_core::{feed::CoreEndpoint, session::core_update::CoreUpdatePhase};
use moon_ui::{MoonDataTable, MoonDataTableState, MoonPalette};

impl CoreStatusView {
    /// Give the virtualized history a full-height slot independent of the caught-up header.
    pub(crate) fn history_fixture(
        backend: Entity<crate::Backend>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let view = cx.new(|cx| Self::new(backend, "UNIT_01".into(), false, window, cx));
        view.update(cx, |panel, cx| {
            let model = panel.frame_updates(panel.backend.read(cx));
            assert_eq!(model.history.len(), 1);
            moon_ui::v_flex()
                .size_full()
                .child(updates_table(
                    "core-status-updates",
                    model.live_rows.clone(),
                    model.history.clone(),
                    model.history_newest.clone(),
                    model.phases.clone(),
                    model.server_names.clone(),
                    &panel.updates_table_state,
                    &model.zone,
                    std::time::Instant::now(),
                    &panel.backend,
                    cx,
                ))
                .into_any_element()
        })
    }

    /// Give the queued update a stable endpoint without starting an update campaign.
    pub(crate) fn queued_fixture(
        endpoint: CoreEndpoint,
        server: String,
        name: String,
        cx: &mut App,
    ) -> AnyElement {
        let state = cx.new(|_| MoonDataTableState::new());
        let mut row = core(&name, Some(770), None);
        row.endpoint = Some(endpoint);
        row.update = Some(CoreUpdatePhase::Queued {
            lane: endpoint.address,
            held: false,
            not_ready_since: None,
        });
        let servers = std::collections::HashMap::from([(endpoint.address, server)]);
        MoonDataTable::new("queued-fixture", 1, move |_, _, _| {
            live_row(
                0,
                &row,
                &servers,
                &jiff::tz::TimeZone::UTC,
                std::time::Instant::now(),
            )
        })
        .columns(columns())
        .state(&state)
        .style(crate::design::table_style(MoonPalette::active(cx)))
        .into_any_element()
    }
}
