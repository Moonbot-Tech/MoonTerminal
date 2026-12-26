//! Conditions in words: the short name a set cut by them gets, and all of them for a tooltip.

use moon_core::market::cut::{Bounds, Conditions};
use moon_core::util::fmt::{Form, compact, short};
use rust_i18n::t;

/// A number as it was typed: as many decimals as say something, no more than the fields take.
pub(super) fn number(value: f64) -> String {
    compact(value, 4)
}

/// "from 3", "to 5" or "3–5".
fn bounds(of: Bounds, number: impl Fn(f64) -> String) -> String {
    match (of.from.map(&number), of.to.map(&number)) {
        (Some(from), Some(to)) => format!("{from}–{to}"),
        (Some(from), None) => t!("backtest_conditions.from_n", n = from).to_string(),
        (None, Some(to)) => t!("backtest_conditions.to_n", n = to).to_string(),
        (None, None) => String::new(),
    }
}

/// A window of time: minutes, or whole hours from one up.
pub(super) fn window(seconds: i64) -> String {
    let minutes = seconds / 60;
    match minutes % 60 {
        0 => t!("backtest_conditions.hours", n = minutes / 60),
        _ => t!("backtest_conditions.minutes", n = minutes),
    }
    .to_string()
}

fn money(value: f64) -> String {
    short(value, Form::Label)
}

/// What a set cut by these is called until the user names it.
pub(crate) fn name(of: &Conditions) -> String {
    let mut parts = Vec::new();
    let (down, up) = (of.shot.down, of.shot.up);
    let shots = match (down.asks(), up.asks()) {
        (true, true) if down == up => vec![("backtest_conditions.name.shot", down)],
        _ => vec![
            ("backtest_conditions.name.shot_down", down),
            ("backtest_conditions.name.shot_up", up),
        ],
    };
    let moved = std::iter::once(("backtest_conditions.name.range", of.range.moved));
    for (key, of) in shots.into_iter().chain(moved) {
        if of.asks() {
            parts.push(t!(key, of = bounds(of, number)).to_string());
        }
    }
    let traded = of.turnover.traded;
    if traded.asks() {
        let traded = bounds(traded, money);
        parts.push(t!("backtest_conditions.name.turnover", of = traded).to_string());
    }
    if let Some(times) = of.burst {
        parts.push(t!("backtest_conditions.name.burst", n = number(times)).to_string());
    }
    parts.join(" · ")
}

/// All of them, a line each.
pub(crate) fn lines(of: &Conditions) -> Vec<String> {
    let mut out = Vec::new();
    for (key, side) in [
        ("backtest_conditions.line.shot_down", of.shot.down),
        ("backtest_conditions.line.shot_up", of.shot.up),
    ] {
        if side.asks() {
            let line = t!(key, of = bounds(side, number), s = of.shot.within_s);
            out.push(line.to_string());
        }
    }
    if of.range.moved.asks() {
        let line = t!(
            "backtest_conditions.line.range",
            of = bounds(of.range.moved, number),
            over = window(of.range.over.seconds())
        );
        out.push(line.to_string());
    }
    if of.turnover.traded.asks() {
        let line = t!(
            "backtest_conditions.line.turnover",
            of = bounds(of.turnover.traded, money),
            over = window(of.turnover.over.seconds())
        );
        out.push(line.to_string());
    }
    if let Some(times) = of.burst {
        out.push(t!("backtest_conditions.line.burst", n = number(times)).to_string());
    }
    let pads = t!(
        "backtest_conditions.line.around",
        before = of.before_min,
        after = of.after_min
    );
    out.push(pads.to_string());
    if of.shortest_min > 0 {
        out.push(t!("backtest_conditions.line.shortest", n = of.shortest_min).to_string());
    }
    out
}
