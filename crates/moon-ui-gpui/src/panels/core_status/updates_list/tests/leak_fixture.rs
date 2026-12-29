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
            assert_eq!(model.history.len(), 2);
            // At the default width the localized failure prefix elides the private detail.
            panel.updates_table_state.update(cx, |state, _| {
                state.set_column_width("outcome", 440.);
            });
            let palette = MoonPalette::active(cx);
            let tagged = model
                .shares
                .iter()
                .find(|s| s.parts.tag.is_some())
                .expect("named version");
            let plain = crate::panels::core_status::presentation::build_parts(Some(774), None);
            moon_ui::v_flex()
                .size_full()
                .child(crate::panels::core_status::updates_pane::legend(
                    &model.shares,
                    palette,
                    cx,
                ))
                .child(crate::panels::core_status::version_mark::version_mark(
                    tagged.parts.clone(),
                    palette,
                    cx,
                    true,
                ))
                .child(crate::panels::core_status::version_mark::version_mark(
                    plain, palette, cx, true,
                ))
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

    /// Render a typed in-flight target beside the queued row without starting an update.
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
        let now = std::time::Instant::now();
        let mut sent = row.clone();
        sent.update = Some(CoreUpdatePhase::Sent {
            target: moon_core::feed::UpdateTarget::Named(format!(
                "Q_{}",
                name.chars().last().unwrap()
            )),
            from: Some(770),
            from_suffix: None,
            epoch0: 1,
            sent_at: moon_core::session::core_update::UpdateTime {
                unix_ms: 1_700_000_000_000,
                instant: now,
            },
            rejects0: 0,
            addressed: None,
        });
        MoonDataTable::new("queued-fixture", 2, move |ix, _, _| {
            live_row(
                ix,
                if ix == 0 { &row } else { &sent },
                &servers,
                &jiff::tz::TimeZone::UTC,
                now,
            )
        })
        .columns(columns())
        .state(&state)
        .style(crate::design::table_style(MoonPalette::active(cx)))
        .into_any_element()
    }
}
