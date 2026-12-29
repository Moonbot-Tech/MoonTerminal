//! Native input and output for problem reports.

#[cfg(any(windows, target_os = "macos", test))]
pub mod capture;
pub mod clipboard;
pub mod covers;
mod facts;
pub mod frame;
mod known;
pub mod model;
mod picture;
pub(crate) mod startup;
mod state;
mod view;
mod window;
pub mod work;

pub(crate) use window::front::{self, hotkey, report_object};
pub(crate) use window::open;

/// The report symbol belongs to the terminal's own embedded assets.
pub(crate) const REPORT_ICON: &str = "icons/message-square-warning.svg";

/// Resolve the report symbol for MoonButton and delegate the rest to MoonUI.
pub(crate) struct TerminalAssets;

impl gpui::AssetSource for TerminalAssets {
    /// Keep a single source for the status bar and the trade button.
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == REPORT_ICON {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../../../../assets/icons/message-square-warning.svg"
            ))));
        }
        gpui::AssetSource::load(&moon_ui::MoonAssets, path)
    }

    /// Preserve MoonUI's prefix lookup for asset discovery.
    fn list(&self, path: &str) -> anyhow::Result<Vec<gpui::SharedString>> {
        let mut paths = gpui::AssetSource::list(&moon_ui::MoonAssets, path)?;
        if REPORT_ICON.starts_with(path) {
            paths.push(REPORT_ICON.into());
        }
        Ok(paths)
    }
}

#[cfg(all(test, windows))]
mod probe;
