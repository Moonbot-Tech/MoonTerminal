//! What the Screener and its mini charts must not do, checked in their sources.

use super::support::*;

/// Every production file of the Screener and of the mini charts, comments and strings aside.
fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&src.join("screener"), &mut files);
    rust_sources(&src.join("mini_chart"), &mut files);
    files
        .into_iter()
        .map(|path| {
            let rel = path.strip_prefix(&src).expect("under src");
            rel.to_string_lossy().replace('\\', "/")
        })
        .filter(|rel| !rel.contains("tests"))
        .map(|rel| {
            let code = code_only(&read_src(&rel));
            (rel, code)
        })
        .collect()
}

/// The Screener shows thousands of markets, so a request per market is a banned address. History
/// reaches it one way only: `moon_core::market::mini_bars::request_missing`, which hands a stretch
/// to the chart's own rate-limited service, for a coin in a cell and, one after another, for the
/// limited number of coins the Levels grid chooses from. The fetch layer, the trade window's replay
/// and an HTTP client of its own are all ways around that.
#[test]
fn the_screener_asks_no_exchange_by_itself() {
    let sources = sources();
    assert!(sources.len() > 20, "the walk must find the Screener");
    for (rel, code) in &sources {
        for banned in [
            "trade_replay",
            "fetch",
            "ureq",
            "reqwest",
            "kline_fill::shared().request",
        ] {
            assert!(
                !code.contains(banned),
                "{rel} reaches the network through `{banned}`"
            );
        }
    }
    let askers: Vec<_> = sources
        .iter()
        .filter(|(_, code)| code.contains("request_missing("))
        .map(|(rel, _)| rel.as_str())
        .collect();
    assert_eq!(askers, ["screener/level/load.rs"]);
}

/// Behind another tab the Levels page runs nothing. Its tasks are its fields, so every one of them
/// has to be dropped by the notice — a task added later and forgotten there would rank every market
/// of every exchange once a minute behind the coin table.
#[test]
fn a_hidden_levels_page_drops_every_task() {
    let page = code_only(&read_src("screener/level/mod.rs"));
    let hide = braced_body(&page, "fn set_shown(");
    let fields: Vec<&str> = braced_body(&page, "pub(super) struct LevelView")
        .lines()
        .filter(|line| line.contains("Option<Task<"))
        .filter_map(|line| line.split(':').next())
        .map(str::trim)
        .collect();
    assert_eq!(fields.len(), 3, "{fields:?}");
    for field in fields {
        assert!(hide.contains(&format!("self.{field} = None;")), "{field}");
    }
    assert!(hide.contains("cell.rest()"));
}

/// Whatever the Levels page reads while drawing it repaints for, and `Backend` notifies for every
/// order in the terminal. The auto-figures popup hangs in the page's row, so it is drawn from what
/// the page holds: both answers it takes from `Backend` by default have to be the page's own.
#[test]
fn the_levels_page_draws_without_the_backend() {
    let controls = code_only(&read_src("screener/level/controls.rs"));
    assert!(!controls.contains("backend"));
    let figures = code_only(&read_src("screener/level/figures.rs"));
    for (answer, held) in [
        ("fn figure_cfg(", "self.figures_popup"),
        ("fn figure_theme(", "self.style.theme"),
    ] {
        assert!(braced_body(&figures, answer).contains(held), "{answer}");
    }
}
