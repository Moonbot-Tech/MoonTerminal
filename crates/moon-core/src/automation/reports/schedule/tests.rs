//! What a call may ask of the time search, and how its answer is spelled.

use super::*;
use crate::db::tuner::TimeSuggest;

fn args(more: Value) -> ScheduleArgs {
    let mut all = json!({"core":"1","strategy_id":"7","from_ms":1,"to_ms":2});
    for (key, value) in more.as_object().unwrap() {
        all[key] = value.clone();
    }
    serde_json::from_value(all).unwrap()
}

/// A field that is not searched holds the search inside the window given for it, and a window for a
/// field the search is to rewrite is a contradiction rather than something dropped in silence.
#[test]
fn a_window_is_kept_only_for_a_field_that_is_not_searched() {
    let axes = axes_of(&args(json!({"axes":["day"],"working_week_time":"1-5"}))).unwrap();
    assert_eq!((axes.week, axes.day, axes.hour), (false, true, false));
    assert_eq!(axes.fixed_week, Some((0, 5 * 1440 - 1)));
    let axes = axes_of(&args(json!({"axes":["week"],"working_time":"22:00-06:30"}))).unwrap();
    assert_eq!(axes.fixed_tod, Some(TimeWindow::Day(1320, 389)));
    // No restriction, whichever way it is spelled.
    for free in ["", "1-7"] {
        let axes = axes_of(&args(json!({"axes":["day"],"working_week_time":free}))).unwrap();
        assert_eq!(axes.fixed_week, None, "{free}");
    }
    for wrong in [
        json!({"working_week_time":"1-5"}),
        json!({"axes":["hour"],"working_time":"5-40"}),
        json!({"axes":["day"],"working_week_time":"mon-fri"}),
        json!({"axes":[]}),
    ] {
        assert!(axes_of(&args(wrong.clone())).is_err(), "{wrong}");
    }
}

#[test]
fn a_window_that_leaves_nothing_out_is_no_suggestion() {
    let found = |week_span, tod| TimeEvaluation {
        suggestion: TimeSuggest { week_span, tod },
        train: Some(Tally::default()),
        ..Default::default()
    };
    let of = |found: &TimeEvaluation| told(found, Money::Usdt, TimeAxes::default());
    let whole = of(&found(Some((0, 10_079)), Some(TimeWindow::Hour(0, 59))));
    assert_eq!(whole["state"], "nothing_better");
    let some = of(&found(Some((0, 7199)), Some(TimeWindow::Day(540, 1109))));
    assert_eq!(some["state"], "found");
    assert_eq!(
        some["suggestion"],
        json!({"WorkingWeekTime":"1-5","WorkingTime":"09:00-18:30"})
    );
    assert_eq!(of(&TimeEvaluation::default())["state"], "too_few_trades");
}

/// A close is a whole second: the one a window starts inside is before it.
#[test]
fn the_window_takes_the_seconds_that_lie_in_it() {
    assert_eq!([0, 1, 1000, 1001].map(ceil_secs), [0, 1, 1, 2]);
}

/// Live check against a copy of a real replica: the tool finds what the page's own search does.
/// `MT_REPORTS_ROOT` is the folder holding `data/reports.sqlite`, `MT_SCHEDULE_ASK` the arguments.
#[test]
#[ignore = "needs a copy of a real replica"]
fn the_search_agrees_with_the_page_on_a_real_replica() {
    let Ok(root) = std::env::var("MT_REPORTS_ROOT") else {
        return;
    };
    assert!(crate::config::paths::set_data_dir_override(root.into()));
    let _permit = crate::db::report_recovery::prepare();
    let ask: Value = serde_json::from_str(&std::env::var("MT_SCHEDULE_ASK").unwrap()).unwrap();
    let args: ScheduleArgs = serde_json::from_value(ask).unwrap();
    let core: u64 = args.core.as_ref().unwrap().parse().unwrap();
    let axes = axes_of(&args).unwrap();
    let page = Query {
        from: ceil_secs(args.from_ms.unwrap()),
        to: ceil_secs(args.to_ms.unwrap()),
        emulator: (!args.include_emulator).then_some(false),
        strategies: vec![(
            args.strategy_id.as_ref().unwrap().parse::<u64>().unwrap() as i64,
            Some(core),
        )],
        prefer_usdt: true,
        ..Query::default()
    };
    let min_n = args.min_trades.map(i64::from);
    let share = 1.0 - f64::from(args.holdout_pct) / 100.0;
    let page = tuner::suggest_time_checked(&page, min_n, true, axes, share).unwrap();
    let scope = Scope {
        cores: vec![core],
        ..Default::default()
    };
    let started = Instant::now();
    let answer = run(&scope, None, args).unwrap();
    println!("{} ms\n{answer:#}", started.elapsed().as_millis());
    let page = told(&page, Money::Usdt, axes);
    for key in [
        "state",
        "suggestion",
        "trades",
        "train",
        "holdout",
        "fact_holdout",
    ] {
        assert_eq!(answer[key], page[key], "{key}");
    }
}
