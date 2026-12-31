//! Trade controls keep the owning shell's validated edit targets and slot state.

use gpui::{App, Entity};
use moon_ui::MoonPalette;

use super::{ControlHost, Drawn};
use crate::{Backend, shell::Shell};

/// The native and visiting rows compare the same values, including the market identity.
pub(crate) type Facts = std::rc::Rc<crate::controls::toolbar::ToolbarInputs>;

/// Use the same selection, overlay, guards and exchange limits as the trading row.
pub(super) fn facts(host: &ControlHost<'_>, backend: &Entity<Backend>, cx: &App) -> Facts {
    crate::controls::toolbar::ToolbarInputs::for_host(host, backend, cx)
}

/// Use the same buttons and validation as the native row. The editor is resolved
/// only when the chosen form is mounted, after the measuring host releases its lease.
pub(super) fn draw(
    inputs: Facts,
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    shell: Option<&Entity<Shell>>,
    palette: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    crate::controls::toolbar::draw_control(inputs, control, host, backend, shell, palette, cx)
}
