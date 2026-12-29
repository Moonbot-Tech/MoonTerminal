//! Feed a resolved episode into the real warnings table row.

use super::{AlarmsList, warnings_table};
use crate::backend::core_warn::WarnEpisode;
use crate::panels::CoreStatusView;
use gpui::{AnyElement, App, AppContext, Window};
use moon_ui::{MoonDataTableState, MoonVirtualListScrollHandle};
use std::collections::HashMap;

impl CoreStatusView {
    /// Use the table renderer so truncation and the Where column keep their actual geometry.
    pub(crate) fn warnings_fixture(
        episode: WarnEpisode,
        server: String,
        name: String,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let state = cx.new(|_| MoonDataTableState::new());
        let servers = HashMap::from([(episode.server_ip.expect("IP").to_string(), server)]);
        let names = HashMap::from([(episode.core_id.expect("core"), name)]);
        warnings_table(
            "warnings-fixture",
            &AlarmsList::new(vec![episode], &[], &servers, names),
            &state,
            &MoonVirtualListScrollHandle::new(),
            &jiff::tz::TimeZone::UTC,
            window,
            cx,
        )
    }
}
