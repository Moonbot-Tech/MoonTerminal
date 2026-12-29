//! Exercise the real dust header without sending a command or connecting to a venue.

use super::{AssetsView, core_header, dust_button, dust_target};
use moon_core::venue::CoreVenue;

impl AssetsView {
    /// Select the supported spot venue with its ordinary action and caption.
    pub(crate) fn dust_fixture(core: u64, name: String, cx: &gpui::App) -> gpui::Div {
        let venue = CoreVenue::identify(3, "", None);
        let token = dust_target(Some(&venue)).expect("spot conversion");
        core_header(
            core,
            name,
            crate::controls::venue_section_label(Some(&venue)),
            dust_button(core, token),
            cx,
        )
    }
}
