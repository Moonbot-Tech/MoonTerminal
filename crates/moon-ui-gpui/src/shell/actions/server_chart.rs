//! Toasts for manual ChartServer loads — the coin menu's «Загрузить историю с сервера».
//!
//! The menu row only sends; the core answers about a second later, and this tells the user what
//! came of it: how deep the loaded history reaches, or why the core refused. A refusal by code is
//! worded for the trader: 403 is a core whose license has no ChartServer downloads, 400 a core
//! older than 7.73 N6, 503 a core already busy with four downloads, 504 ChartServer silent past
//! the core's ten seconds, 404 a market ChartServer does not keep. Anything else prints the core's
//! own text.

use gpui::*;
use moon_core::feed::ChartArchiveAnswer;
use moon_core::market::ServerChartResult;
use rust_i18n::t;

use super::super::Shell;

impl Shell {
    /// Drain answered manual ChartServer loads into toasts.
    ///
    /// Guarded like the Engine-action toasts and for the same reason: the queue lives on the
    /// shared market source, so every group window observing the Backend would otherwise show the
    /// same toast.
    pub(in crate::shell) fn drain_server_chart_toasts(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let toasts: Vec<(String, ServerChartResult)> = self.backend.update(cx, |b, _| {
            let results = b.session.market_source().take_server_chart_results();
            results
                .into_iter()
                .map(|result| {
                    let name = b
                        .session
                        .sessions()
                        .iter()
                        .find(|session| session.id == result.core)
                        .map(|session| session.name.clone())
                        .unwrap_or_default();
                    (name, result)
                })
                .collect()
        });
        if toasts.is_empty() {
            return;
        }
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, move |_, window, app| {
                use moon_ui::MoonWindowExt as _;
                for (core, result) in toasts {
                    window.push_notification(notification(&core, &result), app);
                }
            });
        });
    }
}

/// The toast for one answered load.
///
/// Args:
///     core: Display name of the core the user clicked.
///     result: What the core answered.
///
/// Returns:
///     A success toast with the loaded depth, or a warning that names the reason.
fn notification(core: &str, result: &ServerChartResult) -> moon_ui::MoonNotification {
    let market = crate::display_text::flatten_lines(&result.market);
    let title = crate::display_text::flatten_lines(core);
    match &result.answer {
        ChartArchiveAnswer::Merged { trades, range_ms } => {
            let minutes = range_ms.map_or(0, |(first, last)| (last - first).max(0) / 60_000);
            moon_ui::MoonNotification::success(
                t!(
                    "shell.server_history.loaded",
                    market = market.as_str(),
                    trades = trades,
                    minutes = minutes
                )
                .to_string(),
            )
            .title(title)
        }
        failed @ ChartArchiveAnswer::Failed { error } => {
            let text = match failed.code() {
                Some(403) => t!("shell.server_history.denied", core = title.as_str()),
                Some(400) => t!("shell.server_history.old_core", core = title.as_str()),
                Some(404) => t!("shell.server_history.no_market", market = market.as_str()),
                Some(503) => t!("shell.server_history.busy", core = title.as_str()),
                Some(504) => t!("shell.server_history.timeout"),
                _ => t!("shell.server_history.failed", error = error.as_str()),
            };
            moon_ui::MoonNotification::warning(text.to_string())
                .title(title)
                .autohide(false)
        }
    }
}
