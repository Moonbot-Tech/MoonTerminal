//! Coverage for shared snapshot projection, masked writes and payload round trips.

use moonproto::shared_config::SharedConfig;

use super::{FieldMask, apply_core_config, core_config_from_proto, rejection_within_mask};

/// Omitting the borrowing projection falsely refuses margin orders; copying it back from a
/// settings draft would silently disable the core's borrowing during an unrelated edit. Only the
/// Special page — the one surface that draws the row — may write it.
#[test]
fn manual_quote_guard_borrowing_is_written_only_by_the_special_page() {
    let mut wire = SharedConfig::default();
    wire.trading.moonbot_config.auto_margin_borrow = true;
    let mut draft = core_config_from_proto(&wire);
    assert!(draft.special.auto_margin_borrow);
    draft.special.auto_margin_borrow = false;
    draft.general.take_profit_pct = 4.5;
    let mut sent = wire.clone();
    apply_core_config(&mut sent, &draft, FieldMask::RENDERED_SECTIONS);
    assert_eq!(sent.trading.g_take_profit, 4.5);
    assert!(sent.trading.moonbot_config.auto_margin_borrow);
    apply_core_config(&mut sent, &draft, FieldMask::EMPTY.with_special());
    assert!(!sent.trading.moonbot_config.auto_margin_borrow);
    wire.trading.moonbot_config.auto_margin_borrow = false;
    assert!(!core_config_from_proto(&wire).special.auto_margin_borrow);
}

/// The chart-window checkbox decides whether detached charts rise with the main window (#850):
/// the projection must carry it with MoonBot's default of on, and an unrelated settings edit must
/// never write the terminal's copy back over the core's. Only the expert window's appearance area
/// — the one surface that draws the row — may write it.
#[test]
fn charts_stay_on_top_defaults_on_and_is_written_only_by_the_view_area() {
    let mut wire = SharedConfig::default();
    let mut draft = core_config_from_proto(&wire);
    assert!(draft.view.charts_stay_on_top);
    draft.view.charts_stay_on_top = false;
    let mut sent = wire.clone();
    apply_core_config(&mut sent, &draft, FieldMask::RENDERED_SECTIONS);
    assert!(sent.visual.charts_settings.stay_on_top);
    apply_core_config(&mut sent, &draft, FieldMask::EMPTY.with_view());
    assert!(!sent.visual.charts_settings.stay_on_top);
    wire.visual.charts_settings.stay_on_top = false;
    assert!(!core_config_from_proto(&wire).view.charts_stay_on_top);
}

/// Every appearance field must reach the wire under the view mask and come back: the write
/// rebuilds the whole snapshot, so a field the projection reads but the applier forgets is a field
/// the next OK reverts — and with over a hundred of them, only a sweep of the table catches one.
#[test]
fn every_view_field_round_trips_through_the_projection() {
    let base = core_config_from_proto(&SharedConfig::default());
    let mut wanted = base.clone();
    for field in crate::CORE_FIELDS {
        if field.area == crate::CoreConfigArea::View {
            field.perturb(&mut wanted);
        }
    }
    for field in crate::CORE_FIELDS {
        if field.area == crate::CoreConfigArea::View {
            assert!(
                field.differs(&base, &wanted),
                "{} did not move, so this test cannot see it",
                field.key
            );
        }
    }

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_view());

    let echoed = core_config_from_proto(&written);
    for field in crate::CORE_FIELDS {
        if field.area == crate::CoreConfigArea::View {
            assert!(
                !field.differs(&echoed, &wanted),
                "{} was not written or not read back",
                field.key
            );
        }
    }
}

/// The compact popup draws none of Moonbot's appearance, so its mask must carry none of it.
#[test]
fn an_unnamed_view_is_not_written() {
    let mut wanted = core_config_from_proto(&SharedConfig::default());
    wanted.view.show_vert_volume = !wanted.view.show_vert_volume;
    wanted.view.current_style = 4;
    wanted.view.ai_card_model = "x".to_string();

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(
        core_config_from_proto(&written).view,
        core_config_from_proto(&SharedConfig::default()).view
    );
}

/// Regression target: a field added to one of the four popup-rendered `CoreConfig` sections but
/// forgotten in `apply_core_config` reads back with the core's old value, so the echo never
/// matches what was queued and every OK press burns the retry budget before being dropped.
#[test]
fn every_rendered_field_survives_a_write_and_read_back() {
    let base = SharedConfig::default();
    let mut wanted = core_config_from_proto(&base);

    wanted.auto_start.auto_start = !wanted.auto_start.auto_start;
    wanted.auto_start.work_time_from_min = 615;
    wanted.auto_start.auto_stop_loss = 1234.5;
    wanted.auto_start.errors_level = 9;
    wanted.btc_blink.blink_btc = !wanted.btc_blink.blink_btc;
    wanted.btc_blink.blink_btc_delta = -2.25;
    wanted.btc_blink.alarm_type = 3;
    wanted.general.take_profit_on = !wanted.general.take_profit_on;
    wanted.general.take_profit_pct = 3.8;
    wanted.general.trailing_on = !wanted.general.trailing_on;
    wanted.general.trailing_pct = -0.7;
    wanted.general.vstop_on = !wanted.general.vstop_on;
    wanted.general.vol_drop_level = -12;
    wanted.general.buy_iceberg = !wanted.general.buy_iceberg;
    wanted.general.sell_iceberg = !wanted.general.sell_iceberg;
    // The blacklist is the one pair the General area does NOT write — `apply_general` says why —
    // so the projection is asked to change it and the round trip below asserts it did not.
    wanted.general.blacklist_on = !wanted.general.blacklist_on;
    wanted.general.blacklist_text = "ALPACA,hmstr".to_string();
    wanted.general.exclude_blacklisted_from_deltas =
        !wanted.general.exclude_blacklisted_from_deltas;
    wanted.leverage.auto_max_order = !wanted.leverage.auto_max_order;
    wanted.leverage.auto_isolated = !wanted.leverage.auto_isolated;
    wanted.leverage.fix_lev = 25;
    wanted.leverage.auto_fix_lev = true;
    wanted.leverage.lev_control = "x2".to_string();
    // Every one of the six differs from its partner, so a sell/buy swap or a level/sound mix-up in
    // `apply_signals` shows up as a mismatch instead of round-tripping through itself.
    wanted.signals.play_sell_alert = true;
    wanted.signals.sell_alert_level = 3;
    wanted.signals.signal_sound_2 = 7;
    wanted.signals.play_buy_alert = true;
    wanted.signals.buy_alert_level = 5;
    wanted.signals.buy_signal_sound = 6;

    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);
    let round_tripped = core_config_from_proto(&written);
    assert_eq!(round_tripped.auto_start, wanted.auto_start);
    assert_eq!(round_tripped.btc_blink, wanted.btc_blink);
    assert_eq!(
        written.trading.use_coins_black_list, base.trading.use_coins_black_list,
        "the safe-share write must leave the blacklist flag to the compact channel"
    );
    assert_eq!(
        written.trading.coins_black_list_text, base.trading.coins_black_list_text,
        "the safe-share write must leave the blacklist text to the compact channel"
    );
    let mut general = wanted.general.clone();
    general.blacklist_on = base.trading.use_coins_black_list;
    general.blacklist_text = base.trading.coins_black_list_text.clone();
    assert_eq!(round_tripped.general, general);
    assert_eq!(round_tripped.leverage, wanted.leverage);
    assert_eq!(round_tripped.signals, wanted.signals);
}

/// Regression target: `apply_core_config` must not write the manual block AT ALL — the terminal
/// owns those values locally now and delivers them with the order, so a popup OK carrying a stale
/// projection of them must leave the core's own copy exactly as it found it.
#[test]
fn popup_commit_mask_preserves_manual_order_size_changed_after_seed() {
    let base = SharedConfig::default();
    let mut popup_draft = core_config_from_proto(&base);
    popup_draft.general.take_profit_on = true;

    let mut latest = base.clone();
    latest.ui.hotkeys_config.o_size[4] = 640.0;
    apply_core_config(&mut latest, &popup_draft, FieldMask::RENDERED_SECTIONS);

    assert!(latest.trading.use_g_take_profit);
    assert_eq!(latest.ui.hotkeys_config.o_size[4], 640.0);
}

/// The order-rules area reaches one field of the `signals` section — the startup analysis Moonbot
/// draws above its two columns — while the alert sounds in the same section belong to another mask
/// bit. Each must leave the other exactly as the core sent it, or the two surfaces revert each
/// other.
#[test]
fn the_order_rules_and_alert_halves_of_signals_do_not_cross() {
    let mut base = SharedConfig::default();
    base.signals.load_deep_history = !base.signals.load_deep_history;
    base.signals.play_buy_alert = !base.signals.play_buy_alert;
    base.signals.buy_alert_level = 7;
    base.signals.unknown_tail = vec![9, 9];

    let mut wanted = core_config_from_proto(&base);
    wanted.order_rules.analyze_on_start = !wanted.order_rules.analyze_on_start;
    wanted.signals.buy_alert_level = 0;

    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_order_rules());
    assert_eq!(
        written.signals.load_deep_history,
        wanted.order_rules.analyze_on_start
    );
    assert_eq!(written.signals.buy_alert_level, 7);
    assert_eq!(written.signals.play_buy_alert, base.signals.play_buy_alert);
    assert_eq!(written.signals.unknown_tail, vec![9, 9]);

    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_signals());
    assert_eq!(written.signals.buy_alert_level, 0);
    assert_eq!(
        written.signals.load_deep_history,
        base.signals.load_deep_history
    );
}

/// The seven General rows below the compact popup's own must reach the wire and come back.
///
/// `deltas_by_trades` is deliberately among them: it is a TAIL field of the `trading` section, and
/// a projection that dropped it would look identical on a modern core until the first OK reverted
/// whatever the trader had set in Moonbot.
#[test]
fn the_order_rules_area_round_trips() {
    let mut base = SharedConfig::default();
    let t = &mut base.trading;
    t.trailing_float = 0.375;
    t.auto_sell_partial = 55;
    t.auto_cancel_buy_order = 44;
    t.cancel_buy_on_sell_fill = !t.cancel_buy_on_sell_fill;
    t.dont_buy_new_coins = 123;
    t.deltas_by_trades = !t.deltas_by_trades;
    t.sell_auto_move = !t.sell_auto_move;
    t.dont_buy_delisted = !t.dont_buy_delisted;
    t.manual_mode = !t.manual_mode;
    t.use_manual_balance = !t.use_manual_balance;
    t.fixed_trade_balance = 25.5;
    t.play_with = 333;
    t.x_ask = -7;
    t.use_current_ask = !t.use_current_ask;
    t.panic_if_price_drop = !t.panic_if_price_drop;
    t.price_drop_level = -3.5;
    base.signals.load_deep_history = !base.signals.load_deep_history;

    let projected = core_config_from_proto(&base);
    assert_ne!(
        projected.order_rules,
        core_config_from_proto(&SharedConfig::default()).order_rules,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(
        &mut written,
        &projected,
        FieldMask::EMPTY.with_order_rules(),
    );

    assert_eq!(
        core_config_from_proto(&written).order_rules,
        projected.order_rules
    );
    // And against the named wire slots, for the reason the gesture round trip states.
    assert_eq!(written.trading.trailing_float, 0.375);
    assert_eq!(written.trading.auto_sell_partial, 55);
    assert_eq!(written.trading.auto_cancel_buy_order, 44);
    assert_eq!(written.trading.dont_buy_new_coins, 123);
    assert_eq!(
        written.trading.deltas_by_trades,
        base.trading.deltas_by_trades
    );
    assert_eq!(
        written.signals.load_deep_history,
        base.signals.load_deep_history
    );
    assert_eq!(written.trading.fixed_trade_balance, 25.5);
    assert_eq!(written.trading.play_with, 333);
    assert_eq!(written.trading.x_ask, -7);
}

/// What the core would read back from `cfg`: moonproto serializes it and parses the bytes again.
fn wire_round_trip(cfg: &SharedConfig) -> SharedConfig {
    let bytes = moonproto::shared_config::serialize_payload(cfg).expect("the config serializes");
    moonproto::shared_config::parse_payload(&bytes).expect("and parses back")
}

/// The exit-cancel flag of Moonbot 7.73 N2 reaches the wire from the order-rules area, both ways.
///
/// Through the whole path — projection, page edit, writer, moonproto's own serializer and parser —
/// so a projection that dropped the field or a writer that never named it fails here, not on a
/// trader's core at its next shutdown.
#[test]
fn an_exit_cancel_edit_reaches_the_wire() {
    for on in [true, false] {
        let mut base = SharedConfig::default();
        base.trading.auto_start_2.cancel_buys_on_exit = Some(!on);
        let mut page = core_config_from_proto(&base);
        assert_eq!(page.order_rules.cancel_buys_on_exit, Some(!on));
        page.order_rules.cancel_buys_on_exit = Some(on);

        let mut written = base.clone();
        apply_core_config(&mut written, &page, FieldMask::EMPTY.with_order_rules());
        let parsed = wire_round_trip(&written);
        assert_eq!(parsed.trading.auto_start_2.cancel_buys_on_exit, Some(on));
        assert_eq!(
            core_config_from_proto(&parsed)
                .order_rules
                .cancel_buys_on_exit,
            Some(on)
        );
    }
}

/// A core older than 7.73 N2 sends no exit-cancel flag, and no write may invent one for it — not
/// even a bulk OK whose page came from a newer core that holds `Some(true)`.
///
/// Inventing it would append a byte to the old core's Trading section, and on a snapshot with an
/// unknown Trading tail moonproto refuses to serialize the field's absence, so the value written
/// must stay exactly what the core sent: absent.
#[test]
fn an_older_core_without_the_exit_cancel_flag_keeps_it_absent() {
    let mut old = SharedConfig::default();
    old.trading.auto_start_2.cancel_buys_on_exit = None;
    let projected = core_config_from_proto(&old);
    assert_eq!(projected.order_rules.cancel_buys_on_exit, None);

    // A page staged on a newer core, laid over this one: the flag arrives as `Some`.
    let mut wanted = projected.clone();
    wanted.order_rules.cancel_buys_on_exit = Some(true);
    wanted.order_rules.dont_buy_delisted = !wanted.order_rules.dont_buy_delisted;

    let mut written = old.clone();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_order_rules());
    assert_eq!(written.trading.auto_start_2.cancel_buys_on_exit, None);
    // The rest of the area still lands: the guard skips one field, not the page.
    assert_eq!(
        written.trading.dont_buy_delisted,
        wanted.order_rules.dont_buy_delisted
    );
    let parsed = wire_round_trip(&written);
    assert_eq!(parsed.trading.auto_start_2.cancel_buys_on_exit, None);
}

/// An older core projects the exit-cancel flag as `Some(false)` while moonproto's compact overlay
/// is newer than its full snapshot, every full write to it carries that value, and its echo carries
/// nothing. An unrelated order-rules edit must still confirm against that echo — and both a tick
/// of the row there (the core will never act on it) and a newer core that answers with the other
/// value must still read as a rejection.
#[test]
fn an_echo_without_the_exit_cancel_flag_confirms_an_order_rules_edit() {
    let mask = FieldMask::EMPTY.with_order_rules();
    let mut sent = SharedConfig::default();
    sent.trading.auto_start_2.cancel_buys_on_exit = Some(false);
    sent.trading.manual_mode = !sent.trading.manual_mode;
    let expected = core_config_from_proto(&sent);

    let mut echo = sent.clone();
    echo.trading.auto_start_2.cancel_buys_on_exit = None;
    assert!(rejection_within_mask(&expected, &core_config_from_proto(&echo), mask).is_none());

    let mut ticked = sent.clone();
    ticked.trading.auto_start_2.cancel_buys_on_exit = Some(true);
    let ticked = core_config_from_proto(&ticked);
    assert!(rejection_within_mask(&ticked, &core_config_from_proto(&echo), mask).is_some());

    echo.trading.auto_start_2.cancel_buys_on_exit = Some(true);
    assert!(rejection_within_mask(&expected, &core_config_from_proto(&echo), mask).is_some());

    // The flag's leniency covers that flag alone: an echo without it that also lost the edit
    // itself is still a rejection.
    echo.trading.auto_start_2.cancel_buys_on_exit = None;
    echo.trading.manual_mode = !sent.trading.manual_mode;
    assert!(rejection_within_mask(&expected, &core_config_from_proto(&echo), mask).is_some());
}

/// An edit that does not set the exit-cancel flag leaves it as the core sent it.
///
/// Two ways to lose it: the AutoStart writer, which writes the same `auto_start_2` record, and an
/// order-rules write whose page carries no value for the flag (seeded from an older core) — which
/// must not turn the core's `Some` into `None`, the one change moonproto cannot serialize before an
/// unknown Trading tail.
#[test]
fn an_unrelated_edit_keeps_the_exit_cancel_flag_the_core_sent() {
    let mut base = SharedConfig::default();
    base.trading.auto_start_2.cancel_buys_on_exit = Some(true);
    base.trading.unknown_tail = vec![7, 7];

    let mut wanted = core_config_from_proto(&base);
    wanted.order_rules.cancel_buys_on_exit = Some(false);
    wanted.auto_start.rs_hours += 1;
    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_auto_start());
    assert_eq!(
        written.trading.auto_start_2.rs_hours,
        wanted.auto_start.rs_hours
    );
    assert_eq!(written.trading.auto_start_2.cancel_buys_on_exit, Some(true));

    let mut wanted = core_config_from_proto(&base);
    wanted.order_rules.cancel_buys_on_exit = None;
    wanted.order_rules.manual_mode = !wanted.order_rules.manual_mode;
    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_order_rules());
    assert_eq!(written.trading.auto_start_2.cancel_buys_on_exit, Some(true));
    let parsed = wire_round_trip(&written);
    assert_eq!(parsed.trading.auto_start_2.cancel_buys_on_exit, Some(true));
    assert_eq!(parsed.trading.unknown_tail, vec![7, 7]);
}

/// The compact popup draws the exits and the blacklist and NOT the seven rows beside them, so its
/// own mask must not carry them: an OK pressed there would otherwise stamp all seven back from a
/// draft frozen when the popup opened, over whatever Moonbot changed meanwhile.
///
/// This is the whole reason the General page is two areas rather than one, and the assertion that
/// keeps it that way.
#[test]
fn the_compact_popups_mask_does_not_carry_the_order_rules() {
    let mut base = SharedConfig::default();
    base.trading.auto_cancel_buy_order = 44;
    base.trading.dont_buy_new_coins = 123;
    base.signals.load_deep_history = !base.signals.load_deep_history;

    let mut wanted = core_config_from_proto(&base);
    wanted.order_rules.auto_cancel_buy_order = 0;
    wanted.order_rules.dont_buy_new_coins = 0;
    wanted.order_rules.analyze_on_start = !wanted.order_rules.analyze_on_start;
    // Something the popup DOES draw, so the write is not a no-op and the assertions below are
    // about the mask rather than about nothing having happened.
    wanted.general.take_profit_pct = 4.5;

    let mut written = base.clone();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(written.trading.g_take_profit, 4.5);
    assert_eq!(written.trading.auto_cancel_buy_order, 44);
    assert_eq!(written.trading.dont_buy_new_coins, 123);
    assert_eq!(
        written.signals.load_deep_history,
        base.signals.load_deep_history
    );
}
