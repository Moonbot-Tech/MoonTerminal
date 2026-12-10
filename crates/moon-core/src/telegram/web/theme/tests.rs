//! The generated theme against the terminal's configuration defaults, and the preview's copy.

use std::path::Path;

use super::{ORDER_LINES, line_pen, theme_css};
use crate::config::orders::OrdersStyleSet;
use crate::config::theme::ChartThemeSet;

/// `#rrggbb` of an RGB triple, written here again so the oracle is not the generator's own helper.
fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// The Mini App draws every chart line in the terminal's own colour and pen: the order lines from
/// the `orders.toml` defaults, the mark line and the liquidation prints from the chart theme's,
/// for the dark and the light set alike, and the grid at the terminal's brightness. `/theme.css`
/// declares them; the page's stylesheets only read them.
///
/// The oracle is the terminal's configuration defaults read field by field here, not the
/// generator: a colour, a width or a dash changed in `OrdersStyleSet` or `ChartThemeSet` shows
/// up on the phone with no copy to update, and a generator that dropped or swapped a line fails.
///
/// Mutation: write the light set's colours under the dark names, take the entry's colour for its
/// pending or placed line, write `solid` for the pending entry or `dashed` for the placed one, or
/// average the grid share over two channels.
#[test]
fn the_theme_carries_the_terminals_lines_and_grid() {
    let css = theme_css();
    let orders = OrdersStyleSet::default();
    let theme = ChartThemeSet::default();
    for (set, o, t) in [
        ("dark", &orders.dark, &theme.dark),
        ("light", &orders.light, &theme.light),
    ] {
        let lines = [
            ("entry", o.buy.color),
            ("entry-pending", o.buy.pending_color.unwrap_or(o.buy.color)),
            ("entry-placed", o.buy.pending_color.unwrap_or(o.buy.color)),
            ("short", o.buy_short.color),
            (
                "short-pending",
                o.buy_short.pending_color.unwrap_or(o.buy_short.color),
            ),
            (
                "short-placed",
                o.buy_short.pending_color.unwrap_or(o.buy_short.color),
            ),
            ("take", o.sell.color),
            ("take-short", o.sell_short.color),
            ("trail-take", o.take_profit.color),
            ("stop", o.stop.color),
            ("mark", t.mark_line),
            ("liq", t.tick_liq),
        ];
        for (line, rgb) in lines {
            let declared = format!("--term-{set}-{line}: {};", hex(rgb));
            assert!(
                css.contains(&declared),
                "/theme.css must declare `{declared}`"
            );
        }
        let share = (0..3)
            .map(|c| {
                let bg = f32::from(t.bg[c]);
                let span = f32::from(t.axis_label[c]) - bg;
                (f32::from(t.grid[c]) - bg) / span * t.grid_alpha
            })
            .sum::<f32>()
            / 3.0;
        let declared = format!("--term-{set}-grid-share: {share:.2};");
        assert!(
            css.contains(&declared),
            "/theme.css must declare `{declared}`"
        );
    }
    let pens = [
        ("entry", orders.dark.buy.thickness, orders.dark.buy.dashed),
        (
            "entry-pending",
            orders.dark.buy.thickness,
            orders.dark.buy.dashed || orders.dark.pending_dashed,
        ),
        // A placed entry with no buy condition: the unfilled colour, but the entry's own pen.
        (
            "entry-placed",
            orders.dark.buy.thickness,
            orders.dark.buy.dashed,
        ),
        (
            "short-placed",
            orders.dark.buy_short.thickness,
            orders.dark.buy_short.dashed,
        ),
        ("stop", orders.dark.stop.thickness, orders.dark.stop.dashed),
        (
            "trail-take",
            orders.dark.take_profit.thickness,
            orders.dark.take_profit.dashed,
        ),
    ];
    for (line, width, dashed) in pens {
        let declared = format!(
            "--term-line-{line}: {width}px {};",
            if dashed { "dashed" } else { "solid" }
        );
        assert!(
            css.contains(&declared),
            "/theme.css must declare `{declared}`"
        );
    }
}

/// The page holds one pen per line for both sets, so the two sets must agree on every pen.
///
/// Mutation: give the light set a dashed stop. The dark pen would then be drawn for both, and
/// the light chart would not match the light terminal.
#[test]
fn both_sets_draw_each_line_with_one_pen() {
    let orders = OrdersStyleSet::default();
    for (line, pick, phase) in ORDER_LINES {
        assert_eq!(
            line_pen(&orders.dark, pick, phase),
            line_pen(&orders.light, pick, phase),
            "the `{line}` pen differs between the sets; /theme.css holds one for both"
        );
    }
}

/// The preview (`tools/miniapp_preview`) serves `/theme.css` from a committed copy, since it runs
/// no Rust. That copy must be exactly what the host serves.
///
/// Refresh it after a palette change with
/// `MOON_UPDATE_THEME_SNAPSHOT=1 cargo test -p moon-core --lib -- theme_snapshot`.
///
/// Mutation: change a default colour without refreshing the copy. The preview's screenshots
/// would then show the old colour while the WebView shows the new one.
#[test]
fn the_preview_theme_snapshot_matches_the_generator() {
    let snapshot = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/miniapp_preview/theme.snapshot.css");
    if std::env::var_os("MOON_UPDATE_THEME_SNAPSHOT").is_some() {
        std::fs::write(&snapshot, theme_css()).expect("the snapshot is writable");
    }
    let committed = std::fs::read_to_string(&snapshot)
        .unwrap_or_else(|err| panic!("{}: {err}", snapshot.display()));
    assert_eq!(
        committed.replace("\r\n", "\n"),
        theme_css(),
        "tools/miniapp_preview/theme.snapshot.css is stale; refresh it (see this test's doc)"
    );
}
