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

/// Behind another tab the Levels page runs nothing, and nor does the preview of the coin table once it
/// is off screen. Their tasks are their fields, so every one of them has to be dropped by the notice —
/// a task added later and forgotten there would rank every market of every exchange once a minute
/// behind the coin table, or read a coin's candles behind the grid.
#[test]
fn a_hidden_page_of_charts_drops_every_task() {
    for (file, view, tasks) in [
        ("screener/level/mod.rs", "struct LevelView", 3),
        ("screener/level/preview.rs", "struct CoinPreview", 3),
    ] {
        let page = code_only(&read_src(file));
        let hide = braced_body(&page, "fn set_shown(");
        let fields: Vec<&str> = braced_body(&page, view)
            .lines()
            .filter(|line| line.contains("Option<Task<"))
            .filter_map(|line| line.split(':').next())
            .map(str::trim)
            .collect();
        assert_eq!(fields.len(), tasks, "{view}: {fields:?}");
        for field in fields {
            assert!(
                hide.contains(&format!("self.{field} = None;")),
                "{view}: {field}"
            );
        }
        assert!(hide.contains("cell.rest("), "{view}");
    }
}

/// The coin table repaints about once a second and is read from `Backend`; what stands beside it is
/// drawn from what it holds. A `Backend` read in either draw would repaint four charts and the news for
/// every order in the terminal.
#[test]
fn the_preview_and_the_news_draw_without_the_backend() {
    let preview = code_only(&read_src("screener/level/preview.rs"));
    let stats = code_only(&read_src("screener/level/preview/stats.rs"));
    let news = code_only(&read_src("screener/news.rs"));
    for (file, body) in [
        (&preview, "impl Render for CoinPreview"),
        (&preview, "fn header("),
        (&preview, "fn counts("),
        (&preview, "fn timeframes(&self, cx"),
        (&stats, "fn stats_line("),
        (&news, "impl Render for CoinNews"),
        (&news, "fn header("),
    ] {
        assert!(!braced_body(file, body).contains("backend"), "{body}");
    }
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
