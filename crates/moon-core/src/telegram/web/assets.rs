//! Every static file of the Mini App, embedded at build time: the page's ES modules and its
//! stylesheets. The host serves exactly this table (plus `/`, `/theme.css` and the API).
//!
//! A listed file that is missing does not compile. A file under `web/js` or `web/css` that is not
//! listed here would never be served: `assets/tests.rs` fails on it, and checks that every
//! `import` names a listed module, that the modules form no cycle and keep their layers, that
//! every CSS variable read is declared, and that `index.html` links exactly the stylesheets below,
//! in this order.

/// One embedded file: the path it is served at, its content type and its bytes.
pub(super) struct Asset {
    /// URL path, `/js/...` or `/css/...`.
    pub path: &'static str,
    /// The `content-type` header it is served with.
    pub content_type: &'static str,
    /// The file's text.
    pub body: &'static str,
}

/// Content type of a JavaScript module; a module script refuses any non-JavaScript type.
pub(super) const JS: &str = "text/javascript; charset=utf-8";
/// Content type of a stylesheet.
pub(super) const CSS: &str = "text/css; charset=utf-8";

/// An embedded ES module at `web/<path>`, served at `/<path>`.
macro_rules! js {
    ($path:literal) => {
        Asset {
            path: concat!("/", $path),
            content_type: JS,
            body: include_str!($path),
        }
    };
}

/// An embedded stylesheet at `web/<path>`, served at `/<path>`.
macro_rules! css {
    ($path:literal) => {
        Asset {
            path: concat!("/", $path),
            content_type: CSS,
            body: include_str!($path),
        }
    };
}

/// The page's modules (any order: the browser follows the imports) and its stylesheets in
/// cascade order, the order `index.html` links them in.
pub(super) const ASSETS: &[Asset] = &[
    js!("js/app.js"),
    js!("js/chart/book.js"),
    js!("js/chart/coin-view.js"),
    js!("js/chart/constants.js"),
    js!("js/chart/data.js"),
    js!("js/chart/draw.js"),
    js!("js/chart/frame.js"),
    js!("js/chart/gestures.js"),
    js!("js/chart/grid.js"),
    js!("js/chart/history.js"),
    js!("js/chart/levels.js"),
    js!("js/chart/marks.js"),
    js!("js/chart/stream.js"),
    js!("js/chart/style.js"),
    js!("js/chart/tick-chart.js"),
    js!("js/chart/view.js"),
    js!("js/core/api.js"),
    js!("js/core/dom.js"),
    js!("js/core/format.js"),
    js!("js/core/haptics.js"),
    js!("js/core/i18n.js"),
    js!("js/core/nav.js"),
    js!("js/core/storage.js"),
    js!("js/core/store.js"),
    js!("js/core/telegram.js"),
    js!("js/tabs/chart/detects.js"),
    js!("js/tabs/chart/drawer.js"),
    js!("js/tabs/chart/picker.js"),
    js!("js/tabs/chart/stage.js"),
    js!("js/tabs/chart/tab.js"),
    js!("js/tabs/commands.js"),
    js!("js/tabs/cores.js"),
    js!("js/tabs/deals.js"),
    js!("js/tabs/detects.js"),
    js!("js/tabs/gestures.js"),
    js!("js/tabs/market-link.js"),
    js!("js/tabs/order-actions.js"),
    js!("js/tabs/orders.js"),
    js!("js/tabs/report.js"),
    js!("js/tabs/settings.js"),
    js!("js/tabs/sheets/chart-slot.js"),
    js!("js/tabs/sheets/order-sheet.js"),
    js!("js/tabs/sheets/trade-sheet.js"),
    js!("js/tabs/shell.js"),
    js!("js/tabs/strategies.js"),
    js!("js/tabs/trades.js"),
    js!("js/trade/bar.js"),
    js!("js/trade/market.js"),
    js!("js/trade/order.js"),
    js!("js/trade/prefs.js"),
    js!("js/trade/presets.js"),
    js!("js/trade/scale.js"),
    js!("js/trade/stop.js"),
    js!("js/ui/button.js"),
    js!("js/ui/chip.js"),
    js!("js/ui/cmd-line.js"),
    js!("js/ui/detail-line.js"),
    js!("js/ui/frame.js"),
    js!("js/ui/group.js"),
    js!("js/ui/header.js"),
    js!("js/ui/money.js"),
    js!("js/ui/name.js"),
    js!("js/ui/sheet.js"),
    js!("js/ui/slider.js"),
    js!("js/ui/state.js"),
    js!("js/ui/toast.js"),
    js!("js/ui/toggle.js"),
    js!("js/ui/updated.js"),
    css!("css/tokens.css"),
    css!("css/base.css"),
    css!("css/ui/card.css"),
    css!("css/ui/figures.css"),
    css!("css/ui/segments.css"),
    css!("css/tabs/report.css"),
    css!("css/ui/state.css"),
    css!("css/tabs/cores-summary.css"),
    css!("css/ui/numbers.css"),
    css!("css/ui/nav.css"),
    css!("css/ui/controls.css"),
    css!("css/ui/group.css"),
    css!("css/tabs/orders.css"),
    css!("css/ui/group-heads.css"),
    css!("css/ui/pill.css"),
    css!("css/tabs/cores.css"),
    css!("css/tabs/strategies.css"),
    css!("css/tabs/trades.css"),
    css!("css/ui/sheet.css"),
    css!("css/tabs/settings.css"),
    css!("css/chart.css"),
    css!("css/ui/motion.css"),
    css!("css/tabs/detects.css"),
    css!("css/trade.css"),
    css!("css/tabs/chart.css"),
    css!("css/ui/choices.css"),
    css!("css/trade-sheets.css"),
    css!("css/tabs/chart-picker.css"),
];

/// The embedded file served at `path`, if any.
pub(super) fn find(path: &str) -> Option<&'static Asset> {
    if !(path.starts_with("/js/") || path.starts_with("/css/")) {
        return None;
    }
    ASSETS.iter().find(|asset| asset.path == path)
}

/// `<link rel="modulepreload">` lines for every module, so the browser fetches the whole graph at
/// once instead of one import level per round trip.
pub(super) fn module_preloads() -> String {
    ASSETS
        .iter()
        .filter(|asset| asset.content_type == JS)
        .map(|asset| format!("    <link rel=\"modulepreload\" href=\"{}\">\n", asset.path))
        .collect()
}

#[cfg(test)]
mod tests;
