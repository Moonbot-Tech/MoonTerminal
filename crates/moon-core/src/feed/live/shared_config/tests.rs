use moonproto::shared_config::SharedConfig;

use super::{
    FieldMask, MAX_ATTEMPTS, QueuedOp, SentAsk, SequenceAction, SharedConfigSequence,
    apply_core_config, core_config_from_proto, edit_satisfied, rejection_within_mask,
};
use crate::feed::{AutoStartSettings, CoreConfig, CoreConfigEditEvent, CoreConfigEditResult};

mod pin;

/// Core id these tests plan against. Only ever reaches the log line naming the core, so its value
/// is arbitrary; the planner's decisions do not read it.
const TEST_CORE: u64 = 1;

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
    for field in crate::feed::CORE_FIELDS {
        if field.area == crate::feed::CoreConfigArea::View {
            field.perturb(&mut wanted);
        }
    }
    for field in crate::feed::CORE_FIELDS {
        if field.area == crate::feed::CoreConfigArea::View {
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
    for field in crate::feed::CORE_FIELDS {
        if field.area == crate::feed::CoreConfigArea::View {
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

/// Build a write out of a base config's own projection, changed by `mutate`.
fn edit_from(cfg: &SharedConfig, mutate: impl FnOnce(&mut AutoStartSettings)) -> CoreConfig {
    let mut projected = core_config_from_proto(cfg);
    mutate(&mut projected.auto_start);
    projected
}

/// One sent packet's ask, for a test that only cares about the mask it carried.
fn ask(edit_count: usize, touched: FieldMask) -> SentAsk {
    SentAsk {
        touched,
        fav: Vec::new(),
        edit_count,
    }
}

/// Extract the next full config or fail with the unexpected action.
fn next_config(sequence: &mut SharedConfigSequence, base: &SharedConfig) -> SharedConfig {
    let mut events = Vec::new();
    match sequence.next_action(base, TEST_CORE, &mut events) {
        SequenceAction::Send { config, .. } => *config,
        SequenceAction::Idle => panic!("expected a shared config send"),
    }
}

/// Regression target: writing `work_time_from` back from the projected minute value on every OK
/// press walks the core's own boundary (0.9999 -> 0.99930...) even when the user never opened the
/// time control.
#[test]
fn unchanged_work_time_window_is_not_rewritten() {
    let mut base = SharedConfig::default();
    base.trading.auto_start.work_time_from = 0.0;
    base.trading.auto_start.work_time_to = 0.9999;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(
        edit_from(&base, |s| s.auto_stop_loss = 250.0),
        FieldMask::RENDERED_SECTIONS,
    );
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.trading.auto_start.work_time_to, 0.9999);
    assert_eq!(sent.trading.auto_start.auto_stop_loss, 250.0);
}

#[test]
fn changed_work_time_window_is_written() {
    let mut base = SharedConfig::default();
    base.trading.auto_start.work_time_to = 0.9999;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(
        edit_from(&base, |s| s.work_time_to_min = 720),
        FieldMask::RENDERED_SECTIONS,
    );
    let sent = next_config(&mut sequence, &base);

    assert!((sent.trading.auto_start.work_time_to - 0.5).abs() < f64::EPSILON);
}

/// Regression target: dropping the satisfied-edit check makes an OK press that changed nothing send
/// the whole config and wait for an echo that confirms nothing.
#[test]
fn edit_already_reflected_is_dropped_without_a_send() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(edit_from(&base, |_| {}), FieldMask::RENDERED_SECTIONS);

    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));
}

/// Regression target: the "already reflected" check is the same comparison as the confirmation, so
/// it must be scoped the same way.
///
/// An OK that changed nothing used to send the whole snapshot anyway whenever ANY projected field
/// had drifted since the surface seeded — the drift is in the surface's frozen copy of an area this
/// edit never named, and says nothing about whether the edit has work to do.
#[test]
fn a_no_op_edit_is_dropped_even_when_an_untouched_area_drifted() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    // The surface's copy: nothing changed on its own page.
    sequence.enqueue(edit_from(&base, |_| {}), FieldMask::RENDERED_SECTIONS);

    // Meanwhile the core moved something no mask here names.
    let drifted = {
        let mut cfg = base.clone();
        cfg.trading.multi_orders.buy_move_click = 7;
        cfg
    };
    let mut events = Vec::new();
    assert!(
        matches!(
            sequence.next_action(&drifted, TEST_CORE, &mut events),
            SequenceAction::Idle
        ),
        "the edit asks for nothing this core does not already hold"
    );
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
                CoreConfigEditEvent::Drained
            ]
        ),
        "dropping it without resolving leaves the toolbar cell pending forever, got {events:?}"
    );
}

/// Regression target: one core has ONE edit row, and `Confirmed` clears it outright, so a second
/// entry's success in the same pass must not erase the verdict the first one just earned.
///
/// Narrowing the echo comparison to the mask is what made this reachable: "the core already holds
/// this" went from near-impossible to common, and the drop that follows it used to announce itself
/// after a `GaveUp` had already been announced.
#[test]
fn a_satisfied_drop_does_not_erase_a_give_up_from_the_same_pass() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;

    // Spend the whole budget on an edit the core never reflects, WITHOUT letting the drain run
    // afterwards: the last packet's echo is timed out instead, so the pass under test carries a
    // give-up and no rejection beside it.
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);
    for _ in 0..MAX_ATTEMPTS {
        let sent = next_config(&mut sequence, &base);
        sequence.observe_send_success(&sent, ask(1, mask));
        sequence.observe_update();
    }
    sequence.observe_echo_timeout();

    // A second edit asking for nothing lands behind it and is drained in the same pass.
    sequence.enqueue(edit_from(&base, |_| {}), mask);
    let mut events = Vec::new();
    let _ = sequence.next_action(&base, TEST_CORE, &mut events);

    assert!(
        events.iter().any(|event| matches!(
            event,
            CoreConfigEditEvent::Resolved(CoreConfigEditResult::GaveUp)
        )),
        "the first edit exhausted its budget, got {events:?}"
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed)
        )),
        "a Confirmed beside it clears the row carrying the give-up, got {events:?}"
    );
}

/// A core holding a non-finite number in the AutoStart or BTC-blink area must still compare equal
/// to itself.
///
/// Both areas are in the compact popup's own mask, and the echo comparison is now the single
/// answer to "confirmed", "rejected" and "already satisfied" alike — so an area that cannot equal
/// itself makes every OK naming it unresolvable, three sends and a `GaveUp` at a time.
#[test]
fn a_non_finite_autostart_or_blink_number_still_equals_itself() {
    let mut base = SharedConfig::default();
    base.trading.auto_start.auto_stop_loss = f64::NAN;
    base.trading.auto_start.panic_btc_delta = f64::NAN;
    base.visual.blink_config.blink_btc_delta = f64::NAN;
    let projected = core_config_from_proto(&base);

    assert_eq!(projected.auto_start, projected.auto_start.clone());
    assert_eq!(projected.btc_blink, projected.btc_blink.clone());
    assert!(edit_satisfied(
        &base,
        &QueuedOp::Config {
            config: Box::new(projected.clone()),
            touched: FieldMask::RENDERED_SECTIONS,
        }
    ));
}

/// Regression target: removing the echo barrier lets a second OK press build on the pre-edit
/// snapshot, so the first press is silently reverted.
#[test]
fn send_waits_for_the_core_echo() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(
        edit_from(&base, |s| s.errors_level = 9),
        FieldMask::RENDERED_SECTIONS,
    );
    let sent = next_config(&mut sequence, &base);
    sequence.observe_send_success(&sent, ask(1, FieldMask::RENDERED_SECTIONS));

    // The core has not echoed yet, so the still-stale base must produce no second send.
    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));

    sequence.observe_update();
    let echoed = {
        let mut cfg = base.clone();
        cfg.trading.auto_start.errors_level = 9;
        cfg
    };
    assert!(matches!(
        sequence.next_action(&echoed, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));
}

/// Regression target: a packet whose echo never arrives must not be reported as a REFUSED write.
///
/// Before `observe_echo_timeout` dropped the confirmation with the barrier, the next plan compared
/// the sent packet against the pre-write base — a mismatch inside the mask by construction — and
/// resolved it as `NotApplied`, so a silent core produced a rejection naming a field it had never
/// answered about at all.
#[test]
fn an_echo_that_never_arrives_is_not_a_rejection() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);

    let sent = next_config(&mut sequence, &base);
    sequence.observe_send_success(&sent, ask(1, mask));
    sequence.observe_echo_timeout();

    // The base is unchanged — the core answered nothing — so this plan must only re-send.
    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Send { .. }
    ));
    assert!(
        events.is_empty(),
        "a timed-out echo must resolve nothing, got {events:?}"
    );
}

/// Regression target: a core-side change to a field this write never named must not cost the write
/// its confirmation.
///
/// The echo comparison used to be `actual == expected` over the WHOLE projection, so a trader
/// moving anything in Moonbot's own dialogs while a packet was in flight made the echo differ,
/// resolved nothing, and sent the whole snapshot again. Enough of them in a row and an edit that
/// LANDED is dropped as `GaveUp`. `rejection_within_mask` already knew the difference; the
/// confirmation did not ask it.
#[test]
fn a_concurrent_change_outside_the_mask_still_confirms_the_edit() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);

    let sent = next_config(&mut sequence, &base);
    sequence.observe_send_success(&sent, ask(1, mask));
    sequence.observe_update();

    // The core applied the edit AND changed a field this write never named — someone moved a mouse
    // gesture in Moonbot's own Hotkeys dialog while the packet was in flight.
    let echoed = {
        let mut cfg = base.clone();
        cfg.trading.auto_start.errors_level = 9;
        cfg.trading.multi_orders.buy_move_click = 7;
        cfg
    };
    let mut events = Vec::new();
    assert!(
        matches!(
            sequence.next_action(&echoed, TEST_CORE, &mut events),
            SequenceAction::Idle
        ),
        "the edit landed; nothing should be re-sent"
    );
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
                CoreConfigEditEvent::Drained
            ]
        ),
        "expected one Confirmed, got {events:?}"
    );
}

/// Regression target: an echo that lands AFTER its timeout still resolves the edit.
///
/// `observe_echo_timeout` drops the confirmation, so a late echo reaches the queue through
/// `edit_satisfied` instead of the comparison. That path must still emit `Confirmed`:
/// `CoreData::core_config_edit` clears on nothing else, so a silent drop leaves the toolbar cell
/// on its pending marker for the rest of the session while the write actually succeeded.
#[test]
fn an_echo_after_the_timeout_still_confirms_the_edit() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);

    let sent = next_config(&mut sequence, &base);
    sequence.observe_send_success(&sent, ask(1, mask));
    sequence.observe_echo_timeout();

    // The core did apply it, just later than the timeout allowed: its echo is the packet itself.
    let echoed = sent.clone();
    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&echoed, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
                CoreConfigEditEvent::Drained
            ]
        ),
        "a late echo must resolve as confirmed, got {events:?}"
    );
}

/// Regression target: a core that clamps or refuses a value never echoes what was queued, and an
/// unbounded retry then sends the full config on every drive for the rest of the session.
#[test]
fn unconfirmed_edit_is_dropped_after_three_attempts() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(
        edit_from(&base, |s| s.errors_level = 9),
        FieldMask::RENDERED_SECTIONS,
    );

    for _ in 0..MAX_ATTEMPTS {
        let sent = next_config(&mut sequence, &base);
        // Attempts are charged to a SENT packet, so a test that only plans one would loop forever.
        sequence.observe_send_success(&sent, ask(1, FieldMask::RENDERED_SECTIONS));
        sequence.observe_update();
    }
    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));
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

/// A snapshot whose interface fields all DIFFER from the wire's own defaults, so a projection that
/// dropped one, or crossed two, shows up as a mismatch rather than as a passing coincidence.
///
/// Every flag is negated rather than set to `true`: several of these default to `true` on the wire,
/// and writing `true` over them would have made the round-trip test blind to exactly those.
fn interface_base() -> SharedConfig {
    let mut cfg = SharedConfig::default();
    cfg.trading.buy_on_enter = !cfg.trading.buy_on_enter;
    cfg.trading.dbl_click_panic_sell = !cfg.trading.dbl_click_panic_sell;
    cfg.trading.chart_split_zones = !cfg.trading.chart_split_zones;
    cfg.trading.draw_stop = !cfg.trading.draw_stop;
    cfg.trading.pending_orders_spread = 0.125;
    cfg.trading.pending_orders_spread_h_delta = 0.0625;
    cfg.trading.pending_buy_price = !cfg.trading.pending_buy_price;
    cfg.trading.cashback_settings.hide_info = !cfg.trading.cashback_settings.hide_info;
    cfg.visual.hide_forum_label = !cfg.visual.hide_forum_label;
    cfg.visual.scrolling_charts = !cfg.visual.scrolling_charts;
    cfg.visual.startup_load_charts = !cfg.visual.startup_load_charts;
    cfg.visual.hide_right_chart_panel = !cfg.visual.hide_right_chart_panel;
    cfg.visual.left_chart_info = !cfg.visual.left_chart_info;
    cfg.visual.show_iceberg = !cfg.visual.show_iceberg;
    cfg.visual.show_orders_captions = !cfg.visual.show_orders_captions;
    cfg.visual.orders_captions_lower = !cfg.visual.orders_captions_lower;
    cfg.visual.hide_pnl = !cfg.visual.hide_pnl;
    cfg.visual.hide_buy_button = !cfg.visual.hide_buy_button;
    cfg.visual.hide_cashback_button = !cfg.visual.hide_cashback_button;
    cfg.visual.remember_chart_buttons = !cfg.visual.remember_chart_buttons;
    cfg.visual.show_filters.scale_tool = !cfg.visual.show_filters.scale_tool;
    cfg.visual.show_market_captions = !cfg.visual.show_market_captions;
    cfg.visual.show_usd_on_charts = !cfg.visual.show_usd_on_charts;
    cfg.visual.show_detects_tool = !cfg.visual.show_detects_tool;
    cfg.visual.auto_request_charts = !cfg.visual.auto_request_charts;
    cfg.visual.new_markets_max_scale = !cfg.visual.new_markets_max_scale;
    cfg.visual.icon_selection = 3;
    cfg.visual.colors.price_line_width = 4;
    cfg.visual.panic_sell_opacity = 55;
    cfg.visual.glass_opacity = 37;
    cfg.visual.book_cumulative_opacity = 60;
    cfg.visual.book_orders_opacity = 65;
    cfg.visual.book_orders_width = 7;
    cfg.signals.play_signal_sound = !cfg.signals.play_signal_sound;
    cfg.signals.auto_show_on_signal = !cfg.signals.auto_show_on_signal;
    cfg.signals.use_last_detect_caption = !cfg.signals.use_last_detect_caption;
    cfg.signals.full_screen_prevent_signals = !cfg.signals.full_screen_prevent_signals;
    cfg.ui.confirm_close = !cfg.ui.confirm_close;
    cfg.ui.hide_demo_button = !cfg.ui.hide_demo_button;
    cfg.ui.new_markets_on_top = !cfg.ui.new_markets_on_top;
    cfg
}

/// Every interface field must survive read -> write unchanged. A projection that forgets a field
/// silently REVERTS it on the next OK, because the write rebuilds the whole snapshot.
#[test]
fn the_interface_page_round_trips_through_the_projection() {
    let base = interface_base();
    let projected = core_config_from_proto(&base);
    // Without this the test could pass on a projection that read nothing: every field would then be
    // the default on both sides.
    assert_ne!(
        projected.interface,
        core_config_from_proto(&SharedConfig::default()).interface,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &projected, FieldMask::EMPTY.with_interface());

    assert_eq!(
        core_config_from_proto(&written).interface,
        projected.interface
    );
}

/// Changing one interface field must reach the wire, and must not disturb the section's neighbours.
#[test]
fn an_interface_edit_writes_its_own_field_and_leaves_the_section_alone() {
    let mut base = interface_base();
    base.trading.g_take_profit = 3.5;
    // A `visual` field no area projects at all — `glass_opacity` used to serve here and cannot
    // any more, now that the Interface page writes it.
    base.visual.hv_opacity = 0.42;
    base.ui.coins_sort_order = 2;
    base.visual.unknown_tail = vec![9, 9, 9];

    let mut wanted = core_config_from_proto(&base);
    wanted.interface.book_orders_width = 11;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_interface());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.visual.book_orders_width, 11);
    assert_eq!(sent.trading.g_take_profit, 3.5);
    assert_eq!(sent.visual.hv_opacity, 0.42);
    assert_eq!(sent.ui.coins_sort_order, 2);
    assert_eq!(sent.visual.unknown_tail, vec![9, 9, 9]);
}

/// The mask decides, not the projection: an edit that does not name the interface must not carry the
/// interface fields it happens to hold — the guard that stops the expert window's stale copy of a
/// page it never drew from being written back.
#[test]
fn an_unnamed_interface_is_not_written() {
    let base = interface_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.interface.book_orders_width = 11;
    wanted.interface.hide_pnl = false;

    let mut written = interface_base();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(written.visual.book_orders_width, 7);
    assert!(written.visual.hide_pnl);
}

/// A snapshot whose autobuy fields all DIFFER from the wire's own defaults, for the same reason
/// [`interface_base`] negates its flags: several of these default to `true`, and writing `true` over
/// them would leave the round-trip test blind to exactly those.
fn auto_buy_base() -> SharedConfig {
    let mut cfg = SharedConfig::default();
    let sig = &mut cfg.signals;
    sig.monitor_clipboard = !sig.monitor_clipboard;
    sig.clipboard_auto_buy = !sig.clipboard_auto_buy;
    sig.lower_case_token_cbd = !sig.lower_case_token_cbd;
    sig.look_full_link_cbd = !sig.look_full_link_cbd;
    sig.advanced_filter_clipboard = !sig.advanced_filter_clipboard;
    sig.telegram_auto_buy = !sig.telegram_auto_buy;
    sig.lower_case_token_tlg = !sig.lower_case_token_tlg;
    sig.look_full_link_tlg = !sig.look_full_link_tlg;
    sig.advanced_filter = !sig.advanced_filter;
    sig.dont_buy_reply = !sig.dont_buy_reply;
    // The other half of the same pair of message filters, which the wire keeps in `trading`.
    cfg.trading.dont_buy_forward = !cfg.trading.dont_buy_forward;
    sig.msg_keywords_long = "pump,long".to_string();
    sig.msg_keywords_short = "dump,short".to_string();
    sig.msg_black_words = "called,dont".to_string();
    sig.msg_token_tags = "@,%".to_string();
    sig.lower_price_words = "wait dip".to_string();
    let c = &mut sig.signal_config;
    c.use_keywords = !c.use_keywords;
    c.buy_key_dist = 7;
    c.use_black_words = !c.use_black_words;
    c.use_words_count = !c.use_words_count;
    c.words_count = 42;
    c.use_lower_price_words = !c.use_lower_price_words;
    c.x_lower_price = -3;
    c.x_found_price = 5;
    c.buy_if_price_found = !c.buy_if_price_found;
    c.use_price = !c.use_price;
    c.use_stops = !c.use_stops;
    c.only_1_token = !c.only_1_token;
    c.use_token_tags = !c.use_token_tags;
    c.tokens_no_tags = !c.tokens_no_tags;
    c.token_links = !c.token_links;
    c.special_formats = !c.special_formats;
    cfg.trading.auto_cancel_lower_buy = 15;
    cfg
}

/// Every autobuy field must survive read -> write unchanged: a projection that forgets one silently
/// REVERTS it on the next OK, because the write rebuilds the whole snapshot.
#[test]
fn the_auto_buy_page_round_trips_through_the_projection() {
    let base = auto_buy_base();
    let projected = core_config_from_proto(&base);
    assert_ne!(
        projected.auto_buy,
        core_config_from_proto(&SharedConfig::default()).auto_buy,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &projected, FieldMask::EMPTY.with_auto_buy());

    assert_eq!(
        core_config_from_proto(&written).auto_buy,
        projected.auto_buy
    );
}

/// The autobuy page and the alert sounds share the `signals` wire section but NOT a mask bit: an
/// autobuy write must leave the two price-approach alerts exactly as the core sent them, or the two
/// surfaces would revert each other.
#[test]
fn an_auto_buy_edit_leaves_the_alert_sounds_and_its_neighbours_alone() {
    let mut base = auto_buy_base();
    base.signals.play_sell_alert = true;
    base.signals.sell_alert_level = 3;
    base.signals.signal_sound_2 = 9;
    base.signals.play_signal_sound = true;
    base.signals.unknown_tail = vec![7, 7];
    base.trading.g_take_profit = 2.5;

    let mut wanted = core_config_from_proto(&base);
    wanted.auto_buy.words_count = 11;
    // What another surface would have staged, and what this write must NOT carry.
    wanted.signals.play_sell_alert = false;
    wanted.signals.sell_alert_level = 0;
    wanted.interface.play_signal_sound = false;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_auto_buy());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.signals.signal_config.words_count, 11);
    assert!(sent.signals.play_sell_alert);
    assert_eq!(sent.signals.sell_alert_level, 3);
    assert_eq!(sent.signals.signal_sound_2, 9);
    assert!(sent.signals.play_signal_sound);
    assert_eq!(sent.signals.unknown_tail, vec![7, 7]);
    assert_eq!(sent.trading.g_take_profit, 2.5);
}

/// The mask decides, not the projection: the compact popup's mask must not carry the autobuy page.
#[test]
fn an_unnamed_auto_buy_is_not_written() {
    let base = auto_buy_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.auto_buy.words_count = 11;
    wanted.auto_buy.msg_token_tags = "!".to_string();

    let mut written = auto_buy_base();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(written.signals.signal_config.words_count, 42);
    assert_eq!(written.signals.msg_token_tags, "@,%");
}

/// A snapshot whose Telegram fields all differ from the wire's own defaults, the same discipline
/// [`interface_base`] and [`auto_buy_base`] follow.
fn telegram_base() -> SharedConfig {
    let mut cfg = SharedConfig::default();
    cfg.signals.pump_channel = "primary".to_string();
    cfg.signals.pump_channels = vec!["extra_one".to_string(), "extra_two".to_string()];
    cfg.signals.multi_channels = !cfg.signals.multi_channels;
    cfg.signals.more_then_1_channel = !cfg.signals.more_then_1_channel;
    cfg.signals.listen_moon_channel = !cfg.signals.listen_moon_channel;
    let t = &mut cfg.trading;
    t.use_moon_bl = !t.use_moon_bl;
    t.moonbot_config.silent = !t.moonbot_config.silent;
    t.moonbot_config.group_delay = 4321;
    t.tm_send_only_share = !t.tm_send_only_share;
    t.tm_panic_sell_closed = !t.tm_panic_sell_closed;
    t.tm_cancel_closed = !t.tm_cancel_closed;
    t.tm_cancel_buy_on_fill = !t.tm_cancel_buy_on_fill;
    t.tm_send_first_sell = !t.tm_send_first_sell;
    t.tm_sell_if_master_not_filled = !t.tm_sell_if_master_not_filled;
    t.tm_max_order = 777.5;
    cfg
}

/// Every Telegram field must survive read -> write unchanged, the channel list included: the write
/// rebuilds the whole snapshot, so a field the projection forgets is a field the next OK reverts.
#[test]
fn the_telegram_page_round_trips_through_the_projection() {
    let base = telegram_base();
    let projected = core_config_from_proto(&base);
    assert_ne!(
        projected.telegram,
        core_config_from_proto(&SharedConfig::default()).telegram,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &projected, FieldMask::EMPTY.with_telegram());

    assert_eq!(
        core_config_from_proto(&written).telegram,
        projected.telegram
    );
}

/// The Telegram page and the autobuy page share the `signals` section but not a mask bit: editing
/// the channel list must leave the message filter exactly as the core sent it.
#[test]
fn a_telegram_edit_leaves_the_message_filter_alone() {
    let mut base = telegram_base();
    base.signals.signal_config.words_count = 33;
    base.signals.msg_keywords_long = "pump".to_string();
    base.signals.play_sell_alert = true;
    base.signals.unknown_tail = vec![5];
    base.trading.g_take_profit = 1.5;

    let mut wanted = core_config_from_proto(&base);
    wanted.telegram.pump_channels.push("added".to_string());
    // What another surface would have staged, and what this write must NOT carry.
    wanted.auto_buy.words_count = 0;
    wanted.auto_buy.msg_keywords_long = String::new();

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_telegram());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(
        sent.signals.pump_channels,
        vec![
            "extra_one".to_string(),
            "extra_two".to_string(),
            "added".to_string()
        ]
    );
    assert_eq!(sent.signals.signal_config.words_count, 33);
    assert_eq!(sent.signals.msg_keywords_long, "pump");
    assert!(sent.signals.play_sell_alert);
    assert_eq!(sent.signals.unknown_tail, vec![5]);
    assert_eq!(sent.trading.g_take_profit, 1.5);
}

/// The mask decides, not the projection: the compact popup's mask must not carry the channel list.
#[test]
fn an_unnamed_telegram_is_not_written() {
    let base = telegram_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.telegram.pump_channel = "hijacked".to_string();
    wanted.telegram.pump_channels.clear();

    let mut written = telegram_base();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(written.signals.pump_channel, "primary");
    assert_eq!(written.signals.pump_channels.len(), 2);
}

/// A snapshot whose Special fields all differ from the wire's own defaults, the discipline the other
/// page bases follow.
fn special_base() -> SharedConfig {
    let mut cfg = SharedConfig::default();
    let t = &mut cfg.trading;
    t.log_level = 4;
    t.auto_delete_logs = 21;
    t.chart_clean_up_time = 37;
    t.max_orders = 11;
    t.unlimited_orders = !t.unlimited_orders;
    t.random_price = !t.random_price;
    t.correct_order_price = !t.correct_order_price;
    t.use_book_ticker = !t.use_book_ticker;
    t.m_avg_use_vol_weight = !t.m_avg_use_vol_weight;
    t.auto_buy_bnb = !t.auto_buy_bnb;
    t.auto_buy_bnb_level = 0.125;
    t.auto_buy_bnb_volume = 0.75;
    t.auto_reduce_order = !t.auto_reduce_order;
    t.auto_close_zero_pos = !t.auto_close_zero_pos;
    t.auto_lower_lev = !t.auto_lower_lev;
    t.use_websocket_api = !t.use_websocket_api;
    t.futures_rules = !t.futures_rules;
    t.iceberg_step = 0.0625;
    t.sell_x2_level = 73;
    t.no_trades_markets_text = "BTC\nETH".to_string();
    t.multi_commands = !t.multi_commands;
    t.free_position_check = !t.free_position_check;
    t.binance_connection = 2;
    t.use_hl_fast_ioc = !t.use_hl_fast_ioc;
    t.auto_start_2.show_old_listing = !t.auto_start_2.show_old_listing;
    t.moonbot_config.auto_margin_borrow = !t.moonbot_config.auto_margin_borrow;
    t.moonbot_config.auto_margin_transfer = !t.moonbot_config.auto_margin_transfer;
    let shots = &mut t.send_shots_config;
    shots.may_send = !shots.may_send;
    shots.profit_abs = 12;
    shots.profit_pers = 13;
    shots.profit_session = 14;
    shots.send_negative = !shots.send_negative;
    shots.send_public = !shots.send_public;
    shots.time_scale = 15;
    shots.price_scale = 16;
    let t = &mut cfg.trading;
    // The observer settings the watchdog API owns (#1173), off their defaults so the assertion
    // that this page leaves them alone can actually fail.
    t.h_pos_black_list_text = "BNB, USDC".to_string();
    let oc = &mut t.orders_control;
    oc.liq_control = !oc.liq_control;
    oc.ignore_replacing_bug = !oc.ignore_replacing_bug;
    oc.ignore_protection = 1;
    oc.sign_orders = !oc.sign_orders;
    oc.h_pos_report = !oc.h_pos_report;
    oc.h_pos_auto_sell = !oc.h_pos_auto_sell;
    // The four legacy watcher-row mirrors this page must never write either.
    oc.active = !oc.active;
    oc.h_pos_control = !oc.h_pos_control;
    oc.min_price = 0.25;
    oc.max_time = 900;
    cfg
}

/// Every Special field must survive read -> write unchanged: the write rebuilds the whole snapshot,
/// so a field the projection forgets is a field the next OK reverts.
#[test]
fn the_special_page_round_trips_through_the_projection() {
    let base = special_base();
    let projected = core_config_from_proto(&base);
    assert_ne!(
        projected.special,
        core_config_from_proto(&SharedConfig::default()).special,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &projected, FieldMask::EMPTY.with_special());

    assert_eq!(core_config_from_proto(&written).special, projected.special);
}

/// A core holding a non-finite amount must still compare equal to itself, or `edit_satisfied` is
/// false for it forever and every OK on that core burns its attempts. The hand-written `PartialEq`
/// on `SpecialSettings` exists for exactly this.
#[test]
fn a_non_finite_special_amount_still_equals_itself() {
    let mut base = special_base();
    base.trading.auto_buy_bnb_level = f64::NAN;
    let projected = core_config_from_proto(&base);

    assert_eq!(projected.special, projected.special.clone());
    assert!(edit_satisfied(
        &base,
        &QueuedOp::Config {
            config: Box::new(projected.clone()),
            touched: FieldMask::EMPTY.with_special(),
        }
    ));
}

/// The Special page shares `trading` with General, AutoStart and the Interface page but not a mask
/// bit: its write must leave their fields exactly as the core sent them.
#[test]
fn a_special_edit_leaves_the_other_trading_pages_alone() {
    let mut base = special_base();
    base.trading.g_take_profit = 4.25;
    base.trading.buy_iceberg = true;
    base.trading.auto_start.auto_stop_loss = 99.0;
    base.trading.buy_on_enter = true;
    base.trading.unknown_tail = vec![3, 3];

    let mut wanted = core_config_from_proto(&base);
    wanted.special.max_orders = 42;
    // What another surface would have staged, and what this write must NOT carry.
    wanted.general.take_profit_pct = 0.0;
    wanted.general.buy_iceberg = false;
    wanted.interface.buy_on_enter = false;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_special());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.trading.max_orders, 42);
    assert_eq!(sent.trading.g_take_profit, 4.25);
    assert!(sent.trading.buy_iceberg);
    assert_eq!(sent.trading.auto_start.auto_stop_loss, 99.0);
    assert!(sent.trading.buy_on_enter);
    assert_eq!(sent.trading.unknown_tail, vec![3, 3]);
    // The four fields of that sub-record this page must never write: legacy mirrors of a watcher
    // row, which the watchdog API owns now.
    let sent_oc = &sent.trading.orders_control;
    let base_oc = &base.trading.orders_control;
    assert_eq!(sent_oc.active, base_oc.active);
    assert_eq!(sent_oc.h_pos_control, base_oc.h_pos_control);
    assert_eq!(sent_oc.min_price, base_oc.min_price);
    assert_eq!(sent_oc.max_time, base_oc.max_time);
}

/// The observer settings travel back exactly as the core holds them, whatever the staged page
/// says: the watchdog API is their one writer (#1173).
///
/// Mutation: write any of the four from the projection again. An OK on an unrelated Special row
/// would then carry the page's frozen copy over a value the observer block just applied.
#[test]
fn a_special_edit_never_writes_the_observer_settings() {
    let mut base = special_base();
    base.trading.h_pos_black_list_text = "SOL".to_string();
    let mut wanted = core_config_from_proto(&base);
    wanted.special.max_orders = 42;
    // The core changed its observer settings after the page was staged.
    base.trading.h_pos_black_list_text = "SOL, XRP".to_string();
    base.trading.orders_control.sign_orders = !base.trading.orders_control.sign_orders;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_special());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.trading.max_orders, 42);
    assert_eq!(sent.trading.h_pos_black_list_text, "SOL, XRP");
    let sent_oc = &sent.trading.orders_control;
    let base_oc = &base.trading.orders_control;
    assert_eq!(sent_oc.sign_orders, base_oc.sign_orders);
    assert_eq!(sent_oc.h_pos_report, base_oc.h_pos_report);
    assert_eq!(sent_oc.h_pos_auto_sell, base_oc.h_pos_auto_sell);
}

/// The mask decides, not the projection: the compact popup's mask must not carry this page.
#[test]
fn an_unnamed_special_is_not_written() {
    let base = special_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.special.max_orders = 1;
    wanted.special.log_level = 0;

    let mut written = special_base();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);

    assert_eq!(written.trading.max_orders, 11);
    assert_eq!(written.trading.log_level, 4);
}

/// A snapshot whose gesture fields all differ from the wire's own defaults, the discipline the other
/// page bases follow.
///
/// The twelve gesture ordinals are distinct from each other and the four move kinds from each
/// other, so a projection that crossed two fields of the same kind — the long and short columns of
/// one row, or a row and its "additional command" twin — fails rather than passing on a
/// coincidence. The round trip below additionally pins each field to its NAMED wire slot, which is
/// what catches a cross that is symmetric between the read and the write.
fn gesture_base() -> SharedConfig {
    let mut cfg = SharedConfig::default();
    cfg.trading.pending_order_set_click = 3;
    let mo = &mut cfg.trading.multi_orders;
    mo.buy_set_click = 4;
    mo.short_set_click = 5;
    mo.pending_short_set_click = 6;
    mo.same_hotkeys_for_move = !mo.same_hotkeys_for_move;
    mo.buy_move_click = 7;
    mo.short_buy_move_click = 8;
    mo.replace_buy_kind = 2;
    mo.sell_move_click = 9;
    mo.short_sell_move_click = 10;
    mo.replace_sell_kind = 3;
    mo.buy_move_click_2 = 11;
    mo.short_buy_move_click_2 = 12;
    mo.replace_buy_kind_2 = 4;
    mo.sell_move_click_2 = 13;
    mo.short_sell_move_click_2 = 14;
    mo.replace_sell_kind_2 = 5;
    // The one field of the sub-record this page must never write, off its default so the assertion
    // that it survives can actually fail.
    mo.join_sell_kind = 2;
    // And the six the record holds for Moonbot's chart rather than for its gestures.
    mo.use_multi_orders = !mo.use_multi_orders;
    mo.split_sells = 4;
    mo.show_orders_num = !mo.show_orders_num;
    mo.kir_style = !mo.kir_style;
    mo.fix_pos = 1;
    mo.done_opacity = 0.25;
    cfg
}

/// Every gesture field must survive read -> write unchanged: the write rebuilds the whole snapshot,
/// so a field the projection forgets is a field the next OK reverts.
#[test]
fn the_gesture_block_round_trips_through_the_projection() {
    let base = gesture_base();
    let projected = core_config_from_proto(&base);
    assert_ne!(
        projected.gestures,
        core_config_from_proto(&SharedConfig::default()).gestures,
        "the base must differ from the wire default, or this test proves nothing"
    );

    let mut written = SharedConfig::default();
    apply_core_config(&mut written, &projected, FieldMask::EMPTY.with_gestures());

    assert_eq!(
        core_config_from_proto(&written).gestures,
        projected.gestures
    );

    // Against the NAMED wire slots too. The assertion above compares a projection with a
    // projection, so a read and a write that cross the same two fields cancel out and pass; these
    // do not.
    assert_eq!(written.trading.pending_order_set_click, 3);
    let mo = &written.trading.multi_orders;
    assert_eq!(mo.buy_set_click, 4);
    assert_eq!(mo.short_set_click, 5);
    assert_eq!(mo.pending_short_set_click, 6);
    assert_eq!(mo.buy_move_click, 7);
    assert_eq!(mo.short_buy_move_click, 8);
    assert_eq!(mo.replace_buy_kind, 2);
    assert_eq!(mo.sell_move_click, 9);
    assert_eq!(mo.short_sell_move_click, 10);
    assert_eq!(mo.replace_sell_kind, 3);
    assert_eq!(mo.buy_move_click_2, 11);
    assert_eq!(mo.short_buy_move_click_2, 12);
    assert_eq!(mo.replace_buy_kind_2, 4);
    assert_eq!(mo.sell_move_click_2, 13);
    assert_eq!(mo.short_sell_move_click_2, 14);
    assert_eq!(mo.replace_sell_kind_2, 5);
    assert_eq!(
        mo.same_hotkeys_for_move,
        gesture_base().trading.multi_orders.same_hotkeys_for_move
    );
}

/// The gesture block shares `trading` and its `multi_orders` record with rows no page of this
/// window draws, and with one field the compact channel also carries. A gesture write must leave
/// every one of them exactly as the core sent it.
#[test]
fn a_gesture_edit_leaves_the_rest_of_multi_orders_alone() {
    let base = gesture_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.gestures.buy_set_click = 15;
    // What another surface would have staged, and what this write must NOT carry.
    wanted.general.take_profit_pct = 0.0;
    wanted.special.max_orders = 1;

    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_gestures());
    let sent = next_config(&mut sequence, &base);

    assert_eq!(sent.trading.multi_orders.buy_set_click, 15);
    assert_eq!(sent.trading.g_take_profit, base.trading.g_take_profit);
    assert_eq!(sent.trading.max_orders, base.trading.max_orders);
    // `join_sell_kind` mirrors `ClientSettingsCommand::join_sell_kind`, so two routes writing it
    // would fight; the six below are in the record but on Moonbot's chart, not on this page.
    let sent_mo = &sent.trading.multi_orders;
    let base_mo = &base.trading.multi_orders;
    assert_eq!(sent_mo.join_sell_kind, base_mo.join_sell_kind);
    assert_eq!(sent_mo.use_multi_orders, base_mo.use_multi_orders);
    assert_eq!(sent_mo.split_sells, base_mo.split_sells);
    assert_eq!(sent_mo.show_orders_num, base_mo.show_orders_num);
    assert_eq!(sent_mo.kir_style, base_mo.kir_style);
    assert_eq!(sent_mo.fix_pos, base_mo.fix_pos);
    assert_eq!(sent_mo.done_opacity, base_mo.done_opacity);
}

/// The mask decides, not the projection: the compact popup's mask must not carry this block, and
/// neither must a mask naming only the General page it shares `trading` with.
#[test]
fn an_unnamed_gesture_block_is_not_written() {
    let base = gesture_base();
    let mut wanted = core_config_from_proto(&base);
    wanted.gestures.buy_set_click = 0;
    wanted.gestures.replace_sell_kind_2 = 0;

    let mut written = gesture_base();
    apply_core_config(&mut written, &wanted, FieldMask::RENDERED_SECTIONS);
    assert_eq!(written.trading.multi_orders.buy_set_click, 4);
    assert_eq!(written.trading.multi_orders.replace_sell_kind_2, 5);

    let mut written = gesture_base();
    apply_core_config(&mut written, &wanted, FieldMask::EMPTY.with_general());
    assert_eq!(written.trading.multi_orders.buy_set_click, 4);
    assert_eq!(written.trading.multi_orders.replace_sell_kind_2, 5);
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

/// A core holding a non-finite number in either half of the General page must still compare equal
/// to itself, or `edit_satisfied` is false for it forever and every OK on that core burns its whole
/// retry budget. The hand-written `PartialEq` on both structs exists for exactly this.
#[test]
fn a_non_finite_general_number_still_equals_itself() {
    let mut base = SharedConfig::default();
    base.trading.g_take_profit = f64::NAN;
    base.trading.trailing_float = f64::NAN;
    let projected = core_config_from_proto(&base);

    assert_eq!(projected.general, projected.general.clone());
    assert_eq!(projected.order_rules, projected.order_rules.clone());
    assert!(edit_satisfied(
        &base,
        &QueuedOp::Config {
            config: Box::new(projected.clone()),
            touched: FieldMask::EMPTY.with_general().with_order_rules(),
        }
    ));
}

/// The marked-markets write is a DELTA resolved at SEND time, and its echo is checked by
/// membership.
///
/// Breakage this pins, in one test because they are one mistake — writing the list as a frozen
/// string:
///   * a market MoonBot marked between our read and our send is deleted by our string;
///   * two stars pressed before the first echo both rebuild from the same base, so the first press
///     is silently lost;
///   * a core that re-spaces or reorders the list on save never matches a byte comparison, so a
///     write that LANDED burns the attempt budget and reports itself refused.
#[test]
fn a_marked_market_is_a_delta_resolved_against_the_snapshot_that_is_sent() {
    let mut base = SharedConfig::default();
    base.trading.fav_markets = "BTCUSDT".to_string();
    let mut sequence = SharedConfigSequence::new();

    sequence.enqueue_fav_market("SOLUSDT".to_string(), true);
    // The core marked something of its own before our packet went out.
    let mut moved = base.clone();
    moved.trading.fav_markets = "BTCUSDT,ETHUSDT".to_string();
    let sent = next_config(&mut sequence, &moved);
    assert_eq!(
        sent.trading.fav_markets, "BTCUSDT,ETHUSDT,SOLUSDT",
        "the delta joins the core's own list instead of replacing it"
    );

    // A second press before the echo builds on the packet, not on the stale base.
    sequence.enqueue_fav_market("BTCUSDT".to_string(), false);
    sequence.observe_update();
    let sent = next_config(&mut sequence, &moved);
    assert_eq!(sent.trading.fav_markets, "ETHUSDT,SOLUSDT");

    // The core echoes the same set, re-spaced and reordered. That is a confirmation.
    sequence.observe_send_success(
        &sent,
        SentAsk {
            touched: FieldMask::EMPTY,
            fav: vec!["SOLUSDT".to_string(), "BTCUSDT".to_string()],
            edit_count: 2,
        },
    );
    sequence.observe_update();
    let mut echoed = moved.clone();
    echoed.trading.fav_markets = " solusdt , ETHUSDT ".to_string();
    let mut events = Vec::new();
    let action = sequence.next_action(&echoed, TEST_CORE, &mut events);
    assert!(
        matches!(action, SequenceAction::Idle),
        "the queue is empty once the core agrees"
    );
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
                CoreConfigEditEvent::Drained
            ]
        ),
        "a reordered, re-spaced echo of the same set is the write landing, got {events:?}"
    );
}

/// A star pressed onto the state the core already holds sends nothing at all.
#[test]
fn a_mark_the_core_already_holds_needs_no_packet() {
    let mut base = SharedConfig::default();
    base.trading.fav_markets = "BTCUSDT".to_string();
    let mut sequence = SharedConfigSequence::new();

    sequence.enqueue_fav_market("btcusdt".to_string(), true);

    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Idle
    ));
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
                CoreConfigEditEvent::Drained
            ]
        ),
        "got {events:?}"
    );
}

/// Regression target (2026-09-11): the expert settings window held a field out of its "these
/// cores differ" list until the core echoed the write — and an edit the core already holds is
/// dropped from the queue with no packet, so no echo ever came and the field stayed hidden for a
/// timeout. The queue running empty is the one signal that covers that drop too.
#[test]
fn a_satisfied_drop_that_empties_the_queue_reports_it_drained() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    sequence.enqueue(edit_from(&base, |_| {}), FieldMask::RENDERED_SECTIONS);

    let mut events = Vec::new();
    let _ = sequence.next_action(&base, TEST_CORE, &mut events);
    assert!(
        matches!(events.last(), Some(CoreConfigEditEvent::Drained)),
        "nothing was sent, yet the queue is empty and the page reflects the edit, got {events:?}"
    );
}

/// The drain is reported only once the LAST entry has left: a satisfied head with a real send
/// behind it leaves the queue busy, and a surface that dropped its account of the second edit on
/// the first one's drop would lay a stale page over the next send.
#[test]
fn a_queue_with_work_still_queued_is_not_drained() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;
    sequence.enqueue(edit_from(&base, |_| {}), mask);
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);

    let mut events = Vec::new();
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE, &mut events),
        SequenceAction::Send { .. }
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, CoreConfigEditEvent::Drained)),
        "the second edit is still in flight, got {events:?}"
    );
}

/// A give-up empties the queue as much as a confirmation does, and reports it the same way: the
/// surface waiting on the drain must then show the difference the write failed to remove.
#[test]
fn a_give_up_that_empties_the_queue_reports_it_drained_after_the_verdict() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mask = FieldMask::RENDERED_SECTIONS;
    sequence.enqueue(edit_from(&base, |s| s.errors_level = 9), mask);
    for _ in 0..MAX_ATTEMPTS {
        let sent = next_config(&mut sequence, &base);
        sequence.observe_send_success(&sent, ask(1, mask));
        sequence.observe_update();
    }
    sequence.observe_echo_timeout();

    let mut events = Vec::new();
    let _ = sequence.next_action(&base, TEST_CORE, &mut events);
    assert!(
        matches!(
            events.as_slice(),
            [
                CoreConfigEditEvent::Resolved(CoreConfigEditResult::GaveUp),
                CoreConfigEditEvent::Drained
            ]
        ),
        "the verdict first, then the drain, got {events:?}"
    );
}

/// An idle queue drained by nothing reports nothing: the drain is a transition, not a state, and
/// a surface counting it must not see one per feed-loop wake.
#[test]
fn an_empty_queue_does_not_report_a_drain() {
    let base = SharedConfig::default();
    let mut sequence = SharedConfigSequence::new();
    let mut events = Vec::new();
    let _ = sequence.next_action(&base, TEST_CORE, &mut events);
    assert!(events.is_empty(), "got {events:?}");
}
