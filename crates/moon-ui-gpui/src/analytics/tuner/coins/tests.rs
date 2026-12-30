use super::{CoinsBody, coins_body, no_match_text, plural_key};

/// Without a strategy the table asks for one, whatever the reads hold — it never falls back
/// to listing every coin of every strategy.
#[test]
fn no_strategy_shows_the_empty_state() {
    assert_eq!(coins_body(false, true, 40), CoinsBody::NoStrategy);
    assert_eq!(coins_body(false, false, 0), CoinsBody::NoStrategy);
    assert_eq!(coins_body(true, false, 0), CoinsBody::Note);
    assert_eq!(coins_body(true, true, 0), CoinsBody::NoMatch);
    assert_eq!(coins_body(true, true, 3), CoinsBody::Rows);
}

/// An empty table caused by the trade threshold names that rule; otherwise it is a plain
/// "nothing matched".
#[test]
fn an_all_hidden_table_names_the_hide_rule() {
    let _locale = crate::test_locale::force("en");
    let hidden = no_match_text(7);
    assert!(
        hidden.contains('7') && !hidden.contains("analytics."),
        "{hidden}"
    );
    assert_ne!(hidden, no_match_text(0));
}

/// Count-dependent messages pick the form by the count, Slavic three-way.
#[test]
fn count_messages_pick_their_plural_form() {
    let _locale = crate::test_locale::force("ru");
    let base = "analytics.coins.all_hidden";
    for (n, form) in [
        (1, "one"),
        (3, "few"),
        (5, "many"),
        (11, "many"),
        (21, "one"),
        (24, "few"),
    ] {
        assert_eq!(plural_key(base, n), format!("{base}_{form}"), "n={n}");
    }
    assert!(no_match_text(1).contains("монета"), "{}", no_match_text(1));
    assert!(no_match_text(3).contains("монеты"));
    assert!(no_match_text(5).contains("монет "));
    drop(_locale);
    let _locale = crate::test_locale::force("en");
    assert_eq!(plural_key(base, 1), format!("{base}_one"));
    assert_eq!(plural_key(base, 2), format!("{base}_many"));
    assert!(no_match_text(1).contains("1 coin is"));
}

/// The Auto heading says what a finished pick found instead of the dash that reads as
/// "never ran"; before a pick it keeps the dash.
#[test]
fn the_auto_heading_names_a_finished_empty_verdict() {
    use super::auto_idle_sub;
    use super::state::PickState;
    use moon_core::db::metrics::Tally;
    use moon_core::db::tuner::coin_pick::{CoinPick, NoiseReason, PickVerdict};
    let _locale = crate::test_locale::force("en");
    let done = |verdict| PickState::Done {
        excluded: Default::default(),
        adopted: false,
        awaiting_save: false,
        pick: std::sync::Arc::new(CoinPick {
            black: Vec::new(),
            white: Vec::new(),
            train_n: 70,
            holdout_n: 30,
            fact_holdout: Tally::default(),
            manual_holdout: Tally::default(),
            pick_holdout: Tally::default(),
            verdict,
        }),
        lists_rev: 0,
        holdout_pct: 30,
    };
    assert_eq!(auto_idle_sub(&PickState::Idle), "—");
    let nothing = auto_idle_sub(&done(PickVerdict::NothingFound));
    let few = auto_idle_sub(&done(PickVerdict::TooFewTrades));
    for word in [&nothing, &few] {
        assert!(word != "—" && !word.contains("analytics."), "{word}");
    }
    assert_ne!(nothing, few);
    assert_eq!(
        auto_idle_sub(&done(PickVerdict::Noise(NoiseReason::FewHoldout))),
        few
    );
}

/// One production coin row, recording what it does instead of acting on the Analytics view.
struct RowProbe(std::rc::Rc<std::cell::RefCell<Vec<String>>>);

impl gpui::Render for RowProbe {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        let (toggles, picks) = (self.0.clone(), self.0.clone());
        let row = super::CoinRow {
            list_only: false,
            name: "XALPHA".into(),
            stat: Default::default(),
            black: false,
            white: false,
            changed: false,
            picked: false,
            auto: None,
        };
        let acts = super::RowActs {
            toggle: std::rc::Rc::new(move |black, coin, _| {
                toggles.borrow_mut().push(format!("list {black} {coin}"))
            }),
            pick: std::rc::Rc::new(move |coin, multi, _| {
                picks.borrow_mut().push(format!("pick {coin} {multi}"))
            }),
        };
        let row_h = super::coin_row_h(cx);
        gpui::div().size_full().child(super::coin_row(
            &row,
            acts,
            moon_ui::MoonPalette::active(cx),
            1.0,
            row_h,
            cx,
        ))
    }
}

/// A tick that let its press through to the row would also select the coin, and a plain select
/// drops the selection built with Ctrl.
#[gpui::test]
fn a_list_tick_does_not_select_the_coin(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let done = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = done.clone();
    let window = cx.open_window(gpui::size(gpui::px(900.), gpui::px(80.)), move |_, _| {
        RowProbe(log)
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_frame();
    let row = visual.debug_bounds("an-coinrow").expect("row");
    let mut click = |at| {
        done.borrow_mut().clear();
        visual.simulate_click(at, gpui::Modifiers::none());
        done.borrow().clone()
    };
    let on_name = gpui::point(row.left() + gpui::px(20.), row.center().y);
    assert_eq!(click(on_name), ["pick XALPHA false"]);
    for (cell, expected) in [
        ("an-coin-bl-cell", "list true XALPHA"),
        ("an-coin-wl-cell", "list false XALPHA"),
    ] {
        let at = visual.debug_bounds(cell).expect("tick").center();
        done.borrow_mut().clear();
        visual.simulate_click(at, gpui::Modifiers::none());
        assert_eq!(*done.borrow(), [expected]);
    }
}
