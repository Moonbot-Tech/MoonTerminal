use std::collections::HashSet;

use moon_core::config::{
    GestureSlot, HotkeysConfig, KeySlot, MouseGestureBinding, MoveKind, MoveKindSlot,
};

use super::super::registry;
use super::{Clashes, Severity};
use crate::hotkeys::slots_in_dispatch_order;

/// A configuration with nothing bound, so each test states its own collision and no other.
fn quiet() -> HotkeysConfig {
    let mut hotkeys = HotkeysConfig::default();
    for slot in KeySlot::all() {
        hotkeys.set_key(slot, String::new());
    }
    for slot in GestureSlot::all() {
        hotkeys.set_gesture(slot, MouseGestureBinding::None);
    }
    hotkeys.same_hotkeys_for_move = false;
    hotkeys
}

/// Every slot the config holds is somewhere in the dispatch order — a slot missing from it would
/// get no key at all, and no caption to say so.
#[test]
fn every_slot_is_in_the_dispatch_order_once() {
    let ordered: Vec<KeySlot> = slots_in_dispatch_order().collect();
    let distinct: HashSet<KeySlot> = ordered.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        ordered.len(),
        "a slot is listed twice: {ordered:?}"
    );
    let all: HashSet<KeySlot> = KeySlot::all().into_iter().collect();
    assert_eq!(distinct, all);
}

/// Two keyboard slots on one key: the one the dispatcher reaches first fires, the other does not,
/// and the two captions must say different things.
///
/// Handing both rows the same sentence is what the first version did, and it reported a working
/// binding as dead.
#[test]
fn the_winner_and_the_loser_are_told_different_things() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    // `DrawHline` is tested before `PanicSell`: the figure slots lead the chain.
    hotkeys.set_key(KeySlot::DrawHline, "alt-6".into());
    hotkeys.set_key(KeySlot::PanicSell, "alt-6".into());
    let clashes = Clashes::build(&hotkeys);

    let winner = clashes.key(&hotkeys, KeySlot::DrawHline).expect("winner");
    assert_eq!(winner.severity, Severity::Shares);
    assert!(
        winner.text.contains("takes this binding"),
        "{}",
        winner.text
    );

    let loser = clashes.key(&hotkeys, KeySlot::PanicSell).expect("loser");
    assert_eq!(loser.severity, Severity::Shadowed);
    assert!(loser.text.contains("Will not fire"), "{}", loser.text);
}

/// A bare letter or digit gets its warning with no rival at all, and only then: Moonbot's keypad
/// `+` and a shifted letter are not the class the warning is about.
#[test]
fn a_bare_letter_is_warned_about_without_a_rival() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_key(KeySlot::PanicSell, "g".into());
    hotkeys.set_key(KeySlot::ShiftBuyUp, "+".into());
    hotkeys.set_key(KeySlot::CancelBuy, "shift-a".into());
    let clashes = Clashes::build(&hotkeys);

    assert!(clashes.key(&hotkeys, KeySlot::PanicSell).is_none());
    let bare = super::bare_key(&hotkeys, KeySlot::PanicSell).expect("bare");
    assert_eq!(bare.severity, Severity::Bare);
    assert!(bare.text.contains("bare key"), "{}", bare.text);
    assert!(super::bare_key(&hotkeys, KeySlot::ShiftBuyUp).is_none());
    assert!(super::bare_key(&hotkeys, KeySlot::CancelBuy).is_none());
    assert!(super::bare_key(&hotkeys, KeySlot::NewLong).is_none());
}

/// The built-ins sit BELOW the eight figure slots and ABOVE everything else, so which side of that
/// line a slot is on decides who dies.
///
/// This is the fact the first version had backwards — backwards in a way no compiler and no green
/// build can see.
#[test]
fn a_builtin_beats_the_slots_below_it_and_loses_to_the_eight_above() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_key(KeySlot::PanicSell, "escape".into());
    hotkeys.set_key(KeySlot::FigAlert, "ctrl-shift-f10".into());
    let clashes = Clashes::build(&hotkeys);

    assert_eq!(
        clashes
            .key(&hotkeys, KeySlot::PanicSell)
            .expect("clash")
            .severity,
        Severity::Shadowed,
        "a trading slot cannot take Escape from the built-in"
    );
    assert_eq!(
        clashes
            .key(&hotkeys, KeySlot::FigAlert)
            .expect("clash")
            .severity,
        Severity::Shares,
        "a figure slot IS tested first and does take the built-in"
    );
}

/// `fig_delete` on Delete is the one pair the order calls a shadow and the runtime does not.
///
/// `Shell::on_hotkey` hands the press on to the hovered-order cancel whenever no figure is
/// selected, which is why that is the shipped default. The exemption is for THAT pair only.
#[test]
fn the_documented_delete_fallback_is_exempt_and_nothing_else_is() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_key(KeySlot::FigDelete, "delete".into());
    assert!(
        Clashes::build(&hotkeys)
            .key(&hotkeys, KeySlot::FigDelete)
            .is_none(),
        "the shipped default reported a clash it deliberately does not have"
    );

    hotkeys.set_key(KeySlot::FigDelete, "escape".into());
    assert!(
        Clashes::build(&hotkeys)
            .key(&hotkeys, KeySlot::FigDelete)
            .is_some(),
        "the same slot on Escape ends the built-in and nothing said so"
    );
}

/// Which gesture row loses depends on the BUTTON, because the handlers differ.
#[test]
fn the_button_decides_which_gesture_row_loses() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::MiddleAlt);
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::MiddleAlt);
    let clashes = Clashes::build(&hotkeys);
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuySet)
            .first()
            .expect("placement is asked first, so it takes the press")
            .severity,
        Severity::Shares
    );
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuyMove)
            .first()
            .expect("the move row is asked second and never reached")
            .severity,
        Severity::Shadowed
    );

    // The right button DOES place orders — last, under both context menus. Read the other way
    // round until 10.09.2026, which put a red "will not fire" on a gesture that opens a position.
    let mut right = quiet();
    right.set_gesture(GestureSlot::BuySet, MouseGestureBinding::RightAlt);
    let notes = Clashes::build(&right).mouse(&right, GestureSlot::BuySet);
    let clash = notes
        .first()
        .expect("the menus above it share the press, which is worth saying");
    assert_eq!(
        clash.severity,
        Severity::Shares,
        "a right-button placement gesture fires wherever no menu claims the press: {}",
        clash.text
    );
}

/// The row a same-layer duplicate actually reaches FIRST is told it is taking the binding; the one
/// behind it is told it will not fire. Both are live trading rows, and telling the winner it is
/// broken is the failure `Clashes::key` already names beside its own directional verdict.
#[test]
fn a_shared_placement_gesture_names_a_winner_and_a_loser() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::PendingLong, MouseGestureBinding::LeftAlt);
    let clashes = Clashes::build(&hotkeys);

    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuySet)
            .first()
            .expect("the row placement_intent tries first takes the gesture")
            .severity,
        Severity::Shares
    );
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::PendingLong)
            .first()
            .expect("the row behind it never answers")
            .severity,
        Severity::Shadowed
    );
}

/// The move rows are asked in PAIRS — a row's long and short halves together — not in this page's
/// row order, so the short half of a primary row answers before the secondary row listed above it.
///
/// Both rows here move the SAME orders (entry, both sides through the mirror), which is the one
/// case where the first row asked really does silence the second: when it has nothing to move,
/// neither has the other.
///
/// Plausible breakage: ranking move rows by their position in `GestureSlot::all()` would name
/// `BuyMove2` the winner over `ShortBuyMove`, which is the reverse of what the dispatcher does.
#[test]
fn move_rows_rank_by_the_dispatchers_pairs_not_by_row_order() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.same_hotkeys_for_move = true;
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::MiddleAlt);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::ParallelShift);
    hotkeys.set_gesture(GestureSlot::BuyMove2, MouseGestureBinding::MiddleAlt);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove2, MoveKind::AllToOnePrice);
    let clashes = Clashes::build(&hotkeys);

    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::ShortBuyMove)
            .first()
            .expect("the primary pair is asked first")
            .severity,
        Severity::Shares
    );
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuyMove2)
            .first()
            .expect("the secondary pair is asked last")
            .severity,
        Severity::Shadowed
    );
}

/// Move TP and Move Open on one gesture is Moonbot's own "additional commands" set-up, and it
/// works: the press goes to the take profit while one stands and to the entry orders while none
/// does. Neither row is dead and neither takes the binding from the other.
///
/// Plausible breakage: ranking the two as ordinary same-layer rivals again, which puts a red "will
/// not fire" on one of them and counts a conflict in the Settings navigation — on a layout copied
/// straight from Moonbot.
#[test]
fn a_take_profit_row_and_an_entry_row_on_one_gesture_take_turns() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.same_hotkeys_for_move = true;
    hotkeys.set_gesture(GestureSlot::BuyMove2, MouseGestureBinding::MiddleCtrl);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove2, MoveKind::LastMoved);
    hotkeys.set_gesture(GestureSlot::SellMove2, MouseGestureBinding::MiddleCtrl);
    hotkeys.set_move_kind(MoveKindSlot::SellMove2, MoveKind::LastMoved);
    let clashes = Clashes::build(&hotkeys);
    let label = |slot| {
        super::super::pull_gestures::target_label(
            super::super::pull_gestures::GestureTarget::Gesture(slot),
        )
    };

    for (row, rival) in [
        (GestureSlot::SellMove2, GestureSlot::BuyMove2),
        (GestureSlot::BuyMove2, GestureSlot::SellMove2),
    ] {
        let notes = clashes.mouse(&hotkeys, row);
        assert_eq!(notes.len(), 1, "{row:?}: {notes:?}");
        assert_eq!(notes[0].severity, Severity::Shares, "{row:?}");
        assert!(
            notes[0].text.contains("has orders on the market"),
            "{row:?} must say the rows take turns: {}",
            notes[0].text
        );
        assert!(
            notes[0].text.contains(&label(rival)),
            "{row:?} must name its rival: {}",
            notes[0].text
        );
    }
    assert_eq!(super::conflict_count(&hotkeys), 0);
}

/// The same leg on different position sides is two different sets of orders once the mirror is
/// off, so those rows take turns as well.
///
/// Plausible breakage: deciding by the leg alone, which calls a short-only row dead behind a
/// long-only one that can never move its orders.
#[test]
fn the_same_leg_on_different_sides_takes_turns_without_the_mirror() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::MiddleCtrl);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::ParallelShift);
    hotkeys.set_gesture(GestureSlot::ShortBuyMove2, MouseGestureBinding::MiddleCtrl);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove2, MoveKind::AllToOnePrice);
    let clashes = Clashes::build(&hotkeys);

    for row in [GestureSlot::BuyMove, GestureSlot::ShortBuyMove2] {
        let notes = clashes.mouse(&hotkeys, row);
        assert!(
            notes.iter().all(|c| c.severity == Severity::Shares),
            "{row:?}: {notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|c| c.text.contains("has orders on the market")),
            "{row:?}: {notes:?}"
        );
    }
}

/// A move row whose kind is `None` sends nothing and does not silence the row below it.
///
/// `resolve_move_gesture` steps past such a row deliberately; counting it as a holder reported a
/// shadow that never happens.
#[test]
fn an_inert_move_row_shadows_nothing() {
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::Middle);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::None);
    hotkeys.set_gesture(GestureSlot::SellMove, MouseGestureBinding::Middle);
    let clashes = Clashes::build(&hotkeys);
    assert!(
        clashes.mouse(&hotkeys, GestureSlot::SellMove).is_empty(),
        "a row set to send nothing was reported as taking the press"
    );
}

/// A chart layer that answers only in a mode is shared; one that answers every press is not.
#[test]
fn a_conditional_chart_layer_shares() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    // Drawing answers Ctrl+Left only while a tool is armed, and it is asked FIRST.
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftCtrl);
    // The X-scale sync is asked LAST, so this row keeps firing and the sync is what dies.
    hotkeys.set_gesture(GestureSlot::ShortSet, MouseGestureBinding::MiddleShift);
    let clashes = Clashes::build(&hotkeys);
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuySet)
            .first()
            .expect("drawing shares this gesture")
            .severity,
        Severity::Shares
    );
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::ShortSet)
            .first()
            .expect("the sync sits below this row")
            .severity,
        Severity::Shares
    );
}

/// The two halves of one move row holding one gesture is not a clash at any setting.
#[test]
fn the_two_halves_of_one_move_row_are_not_a_clash() {
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::MiddleCtrl);
    hotkeys.set_gesture(GestureSlot::ShortBuyMove, MouseGestureBinding::MiddleCtrl);
    let clashes = Clashes::build(&hotkeys);
    assert!(clashes.mouse(&hotkeys, GestureSlot::BuyMove).is_empty());
}

/// The shipped defaults must leave no row dead.
#[test]
fn the_shipped_defaults_leave_nothing_dead() {
    let _locale = crate::test_locale::force("en");
    let hotkeys = HotkeysConfig::default();
    let clashes = Clashes::build(&hotkeys);

    let dead: Vec<String> = KeySlot::all()
        .into_iter()
        .filter(|slot| {
            clashes
                .key(&hotkeys, *slot)
                .is_some_and(|c| c.severity == Severity::Shadowed)
        })
        .map(registry::key_id)
        .collect();
    assert!(dead.is_empty(), "a shipped key never fires: {dead:?}");

    let dead_mice: Vec<String> = GestureSlot::all()
        .into_iter()
        .filter(|slot| {
            clashes
                .mouse(&hotkeys, *slot)
                .iter()
                .any(|c| c.severity == Severity::Shadowed)
        })
        .map(registry::gesture_id)
        .collect();
    assert!(
        dead_mice.is_empty(),
        "a shipped gesture never fires: {dead_mice:?}"
    );
}

/// A move row whose kind is `None` sends nothing, so it neither takes a binding nor loses one.
///
/// Plausible breakage: reporting it as the winner captions the row that ACTUALLY fires as dead —
/// `resolve_move_gesture` steps past the inert row on purpose, so the rival is the only one working.
#[test]
fn an_inert_move_row_carries_no_caption_of_its_own() {
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::MiddleAlt);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::None);
    // A live rival on the same gesture.
    hotkeys.set_gesture(GestureSlot::SellMove, MouseGestureBinding::MiddleAlt);
    hotkeys.set_move_kind(MoveKindSlot::SellMove, MoveKind::ParallelShift);
    let clashes = Clashes::build(&hotkeys);

    assert!(
        clashes.mouse(&hotkeys, GestureSlot::BuyMove).is_empty(),
        "an inert row takes nothing from the row that fires"
    );
    assert!(
        clashes.mouse(&hotkeys, GestureSlot::SellMove).is_empty(),
        "and the row that fires is not shadowed by one that sends nothing"
    );
}

/// The two figure-delete gestures that cannot reach a figure, per `figures::erase`'s own header:
/// the drawing layer grabs it on Ctrl+Left with the same hit predicate, and a right double click
/// never arrives because press one opens the figure menu.
///
/// Plausible breakage: neither is a matter of layer ORDER — the figure-delete layer even sits above
/// the menu on the right button — so the layer walk reports "both work" about a dead gesture.
#[test]
fn the_dead_figure_delete_gestures_are_reported_dead() {
    let _locale = crate::test_locale::force("en");
    for gesture in [
        MouseGestureBinding::LeftCtrl,
        MouseGestureBinding::RightDouble,
    ] {
        let mut hotkeys = quiet();
        hotkeys.set_gesture(GestureSlot::FigDelete, gesture);
        let notes = Clashes::build(&hotkeys).mouse(&hotkeys, GestureSlot::FigDelete);
        let clash = notes
            .first()
            .unwrap_or_else(|| panic!("{gesture:?} reaches no figure and must say so"));
        assert_eq!(clash.severity, Severity::Shadowed, "{gesture:?}");
    }
    // The shipped default reaches a figure with nothing above it, so it carries nothing at all.
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::FigDelete, MouseGestureBinding::Middle);
    assert!(
        Clashes::build(&hotkeys)
            .mouse(&hotkeys, GestureSlot::FigDelete)
            .is_empty(),
        "the shipped middle-click default is not dead"
    );

    // `LeftCtrlDouble` is the sharp one, and it is neither of the two easy answers: it looks like
    // the dead `LeftCtrl` and is not, and it is not free either. A Ctrl double click is two presses
    // — press one goes to drawing exactly as a single Ctrl press does, press two skips the drawing
    // layer (`mouse_down_left` gates it on `click_count <= 1`) and reaches this row. So both act,
    // and the row says so. Calling it dead put a red "will not fire" on a gesture that fires;
    // calling it free hid a rival that really does take half the sequence.
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::FigDelete, MouseGestureBinding::LeftCtrlDouble);
    let notes = Clashes::build(&hotkeys).mouse(&hotkeys, GestureSlot::FigDelete);
    let clash = notes
        .first()
        .expect("drawing takes press one, which is worth saying");
    assert_eq!(clash.severity, Severity::Shares);
}

/// One collision, one story from both sides. A row whose layer answers every press takes the
/// binding from every row in a layer BELOW it, and both captions have to agree on who that is.
///
/// Plausible breakage: testing the OTHER layer's `unconditional` on the below branch, or leaving
/// that branch to fall into "both work" — which is what it did until 2026-09-10. Asserted on the
/// TEXT, not the severity: "takes this binding" and "both work" are both amber, so a severity check
/// alone stays green through exactly the regression this test is named after.
#[test]
fn a_lower_layer_is_told_it_loses_and_the_upper_one_that_it_takes() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftShift);
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::LeftShift);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::ParallelShift);
    let clashes = Clashes::build(&hotkeys);

    let winner = clashes.mouse(&hotkeys, GestureSlot::BuySet);
    let winner = winner
        .first()
        .expect("placement is offered the press first, and says so");
    assert_eq!(
        winner.severity,
        Severity::Shares,
        "the winner works, so it is amber and not red"
    );
    assert_eq!(
        winner.text,
        rust_i18n::t!(
            "hotkeys.clash.wins_gesture",
            rows = super::super::pull_gestures::target_label(
                super::super::pull_gestures::GestureTarget::Gesture(GestureSlot::BuyMove)
            )
        )
        .to_string(),
        "and it says it TAKES the binding, not that both work"
    );
    assert_eq!(
        clashes
            .mouse(&hotkeys, GestureSlot::BuyMove)
            .first()
            .expect("the move row never sees the press")
            .severity,
        Severity::Shadowed
    );
}

/// Two conditional layers that need the SAME object do not coexist, whatever their order says.
///
/// The figure-delete layer is offered a right press before the figure menu, and over a figure it
/// consumes it — so a delete gesture on a right button takes that press from the menu rather than
/// sharing it. Away from a figure neither answers, which is why "both work, each on its own ground"
/// reads plausible and is wrong: there is no ground of its own for the menu to keep.
///
/// Plausible breakage: testing only `unconditional()` on the below branch, which is true of neither
/// layer here, so both fell through to the sharing caption.
#[test]
fn a_lower_layer_needing_the_same_object_is_taken_from() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::FigDelete, MouseGestureBinding::RightAlt);

    let notes = Clashes::build(&hotkeys).mouse(&hotkeys, GestureSlot::FigDelete);
    let clash = notes
        .first()
        .expect("the figure menu sits below and never sees the press");
    assert_eq!(clash.severity, Severity::Shares);
    assert_eq!(
        clash.text,
        rust_i18n::t!(
            "hotkeys.clash.wins_gesture",
            rows = rust_i18n::t!("hotkeys.clash.layer.fig_menu")
        )
        .to_string(),
        "it TAKES the press from the menu; it does not share it"
    );
}

/// A key's click half sits on the action layer, offered before placement on every button: bound
/// to the same press as a placement row it TAKES the press, and the placement row is told it
/// will not fire — the same two sentences every other pair of layers gets.
///
/// Plausible breakage: the action layer missing from `button_layers`, which leaves a key half
/// with no position at all and captions nothing about a press two rows answer.
#[test]
fn a_key_half_takes_the_press_from_the_placement_row_below_it() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    let half = GestureSlot::ForKey(KeySlot::CancelBuy);
    hotkeys.set_gesture(half, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftAlt);
    let clashes = Clashes::build(&hotkeys);

    let action = clashes.mouse(&hotkeys, half);
    assert_eq!(action.len(), 1, "{action:?}");
    assert_eq!(action[0].severity, Severity::Shares);
    assert!(
        action[0].text.contains("takes this binding"),
        "{}",
        action[0].text
    );
    assert!(action[0].text.contains("Place Long"), "{}", action[0].text);

    let placement = clashes.mouse(&hotkeys, GestureSlot::BuySet);
    assert_eq!(placement.len(), 1, "{placement:?}");
    assert_eq!(placement[0].severity, Severity::Shadowed);
    assert!(
        placement[0].text.contains("Cancel Buy"),
        "{}",
        placement[0].text
    );

    // Unset, the half is nobody's rival: the placement row is alone again.
    hotkeys.set_gesture(half, MouseGestureBinding::None);
    let clashes = Clashes::build(&hotkeys);
    assert!(clashes.mouse(&hotkeys, GestureSlot::BuySet).is_empty());
}

/// The ruler is the LAST layer of the left button: a key half on its press is asked first and
/// takes it, and the ruler's own row says it will not fire. Placement and moves act in the book
/// only and never meet the ruler, so Move Open on its default Shift says nothing about it.
///
/// Plausible breakage: the ruler layer missing from `button_layers`, captioned against the trading
/// rows it can never collide with, or its own row left without the caption.
#[test]
fn the_ruler_yields_to_a_key_half_and_leaves_the_book_gestures_alone() {
    let _locale = crate::test_locale::force("en");
    let ruler = rust_i18n::t!("hotkeys.clash.layer.ruler").to_string();
    let mut hotkeys = quiet();
    let half = GestureSlot::ForKey(KeySlot::CancelBuy);
    hotkeys.set_gesture(half, MouseGestureBinding::LeftShift);
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::LeftShift);
    let clashes = Clashes::build(&hotkeys);

    let action = clashes.mouse(&hotkeys, half);
    assert!(
        action
            .iter()
            .any(|c| c.severity == Severity::Shares && c.text.contains(&ruler)),
        "{action:?}"
    );
    let book = clashes.mouse(&hotkeys, GestureSlot::BuyMove);
    assert!(book.iter().all(|c| !c.text.contains(&ruler)), "{book:?}");
    let own = clashes.ruler(&hotkeys);
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].severity, Severity::Shadowed);
    assert!(own[0].text.contains("Cancel Buy"), "{}", own[0].text);
    assert!(
        !own[0].text.contains("Move"),
        "the book rows are not its rivals: {}",
        own[0].text
    );

    hotkeys.ruler_drag = moon_core::config::RulerDrag::None;
    let clashes = Clashes::build(&hotkeys);
    let action = clashes.mouse(&hotkeys, half);
    assert!(
        action.iter().all(|c| !c.text.contains(&ruler)),
        "{action:?}"
    );
    assert!(clashes.ruler(&hotkeys).is_empty());
}

/// The caption a row's rival is named by.
fn rival(slot: GestureSlot) -> String {
    super::super::pull_gestures::target_label(super::super::pull_gestures::GestureTarget::Gesture(
        slot,
    ))
}

/// Whether one of the captions is a share carrying both phrases.
fn shares(notes: &[super::Clash], phrase: &str, name: &str) -> bool {
    notes
        .iter()
        .any(|c| c.severity == Severity::Shares && c.text.contains(phrase) && c.text.contains(name))
}

/// The report this page owed: «Поставить Short» on Ctrl+Left dbl beside Move TP on Ctrl+Left.
/// Ctrl+Left answers both presses of the double, so the first click moves the take profit and the
/// second places the short — neither row said so.
///
/// Plausible breakage: indexing gestures by exact value only, which is what the page did — both
/// rows read clean while a double click on one of them also reprices live exit orders.
#[test]
fn a_double_click_row_is_told_its_first_click_fires_the_single_row() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::ShortSet, MouseGestureBinding::LeftCtrlDouble);
    hotkeys.set_gesture(GestureSlot::SellMove, MouseGestureBinding::LeftCtrl);
    hotkeys.set_move_kind(MoveKindSlot::SellMove, MoveKind::ParallelShift);
    let clashes = Clashes::build(&hotkeys);

    let double = clashes.mouse(&hotkeys, GestureSlot::ShortSet);
    assert!(
        double.iter().all(|c| c.severity != Severity::Shadowed),
        "placement is asked before the move layer, so the second click is its own: {double:?}"
    );
    assert!(
        shares(&double, "first click", &rival(GestureSlot::SellMove)),
        "{double:?}"
    );
    let single = clashes.mouse(&hotkeys, GestureSlot::SellMove);
    assert!(
        shares(&single, "double click", &rival(GestureSlot::ShortSet)),
        "{single:?}"
    );
    assert_eq!(super::conflict_count(&hotkeys), 0);
}

/// A single row on a layer asked BEFORE the double row's takes the second click too, so the double
/// row never fires at all — red, and counted.
///
/// Plausible breakage: reporting only the first click, which tells the trader the short is placed
/// on the second when in fact Cancel Buy runs twice and nothing is placed.
#[test]
fn a_single_row_asked_first_takes_both_clicks_of_the_double() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    let half = GestureSlot::ForKey(KeySlot::CancelBuy);
    hotkeys.set_gesture(half, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::ShortSet, MouseGestureBinding::LeftAltDouble);
    let clashes = Clashes::build(&hotkeys);

    let double = clashes.mouse(&hotkeys, GestureSlot::ShortSet);
    assert_eq!(double.len(), 1, "{double:?}");
    assert_eq!(double[0].severity, Severity::Shadowed);
    assert!(double[0].text.contains("both clicks"), "{}", double[0].text);
    assert!(double[0].text.contains("Cancel Buy"), "{}", double[0].text);
    let single = clashes.mouse(&hotkeys, half);
    assert!(
        shares(&single, "second click", &rival(GestureSlot::ShortSet)),
        "{single:?}"
    );
    assert_eq!(super::conflict_count(&hotkeys), 1);
}

/// Within one layer the dispatcher's own order decides the second click, exactly as for one shared
/// gesture: `placement_intent` asks Place Long before Place Short, whichever holds the double.
///
/// Plausible breakage: always crediting the second click to the double row, which reads "fires"
/// on a Place Short that a Ctrl double click never places, or to the single row, which hides that
/// a double click on Place Long opens a short first.
#[test]
fn within_one_layer_the_dispatch_order_decides_the_second_click() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::ShortSet, MouseGestureBinding::LeftAltDouble);
    let clashes = Clashes::build(&hotkeys);
    let dead = clashes.mouse(&hotkeys, GestureSlot::ShortSet);
    assert_eq!(dead.len(), 1, "{dead:?}");
    assert_eq!(dead[0].severity, Severity::Shadowed);

    hotkeys.set_gesture(GestureSlot::ShortSet, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::BuySet, MouseGestureBinding::LeftAltDouble);
    let clashes = Clashes::build(&hotkeys);
    let double = clashes.mouse(&hotkeys, GestureSlot::BuySet);
    assert!(
        double.iter().all(|c| c.severity != Severity::Shadowed),
        "{double:?}"
    );
    assert!(
        shares(&double, "first click", &rival(GestureSlot::ShortSet)),
        "{double:?}"
    );
    assert_eq!(super::conflict_count(&hotkeys), 0);
}

/// #1370 kept: Move TP on the single click and Move Open on its double read as the one-gesture
/// chain — the take profit is asked first on both presses, so the first click adds nothing the
/// chain would not do. The other way round the first click moves the ENTRY while a double click
/// meant the take profit, and that is a side effect the row must name.
///
/// Plausible breakage: treating every twin as a first-click warning, which flags the Moonbot-style
/// pair #1370 made a non-conflict; or every move twin as a chain, which hides the reverse case.
#[test]
fn move_twins_keep_the_chain_and_name_the_reverse_side_effect() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_move_kind(MoveKindSlot::SellMove, MoveKind::ParallelShift);
    hotkeys.set_move_kind(MoveKindSlot::BuyMove, MoveKind::ParallelShift);
    hotkeys.set_gesture(GestureSlot::SellMove, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::LeftAltDouble);
    let clashes = Clashes::build(&hotkeys);
    let entry = clashes.mouse(&hotkeys, GestureSlot::BuyMove);
    assert!(
        shares(
            &entry,
            "has orders on the market",
            &rival(GestureSlot::SellMove)
        ),
        "{entry:?}"
    );
    assert!(
        entry.iter().all(|c| !c.text.contains("first click")),
        "{entry:?}"
    );
    assert_eq!(super::conflict_count(&hotkeys), 0);

    hotkeys.set_gesture(GestureSlot::BuyMove, MouseGestureBinding::LeftAlt);
    hotkeys.set_gesture(GestureSlot::SellMove, MouseGestureBinding::LeftAltDouble);
    let clashes = Clashes::build(&hotkeys);
    let take = clashes.mouse(&hotkeys, GestureSlot::SellMove);
    assert!(
        shares(&take, "first click", &rival(GestureSlot::BuyMove)),
        "{take:?}"
    );
    assert_eq!(super::conflict_count(&hotkeys), 0);
}

/// A Moonbot import writes Moonbot's New Long key into the market-entry row with no clash check
/// (the core pull refuses a key another slot holds), and the shipped `new_long` default is the same
/// Alt+1 Moonbot users carry. The market entry must win that
/// key — it is what Moonbot means by it — and the cursor row must be told, in red, that it lost it.
///
/// Plausible breakage: the cursor rows dispatched first again, so an imported Moonbot key places
/// a cursor limit (refused outside the order book) while the page reads "takes this binding" on
/// the market-entry row that in fact never fires.
#[test]
fn an_imported_new_long_key_fires_the_market_entry_over_the_cursor_row() {
    let _locale = crate::test_locale::force("en");
    let mut hotkeys = quiet();
    hotkeys.set_key(KeySlot::NewLong, "alt-1".into());
    hotkeys.set_key(KeySlot::MarketEntryLong, "alt-1".into());
    let clashes = Clashes::build(&hotkeys);

    let entry = clashes
        .key(&hotkeys, KeySlot::MarketEntryLong)
        .expect("winner");
    assert_eq!(entry.severity, Severity::Shares, "{}", entry.text);
    let cursor = clashes.key(&hotkeys, KeySlot::NewLong).expect("loser");
    assert_eq!(cursor.severity, Severity::Shadowed, "{}", cursor.text);
    assert!(cursor.text.contains("Market entry Long"), "{}", cursor.text);
}

/// The import preview's warning names exactly the rows the incoming keys kill, with the page's own
/// sentence, and nothing that was already dead or is unaffected.
///
/// Plausible breakage: listing every shadowed row rather than the NEW ones, which blames the import
/// for a clash the user already had; or comparing the layout with itself, which never warns.
#[test]
fn the_import_preview_names_only_the_rows_the_import_kills() {
    let _locale = crate::test_locale::force("en");
    let mut before = quiet();
    before.set_key(KeySlot::NewLong, "alt-1".into());
    // Already dead before the import: Panic Sell loses Alt+6 to the figure layer.
    before.set_key(KeySlot::DrawHline, "alt-6".into());
    before.set_key(KeySlot::PanicSell, "alt-6".into());
    let mut after = before.clone();
    after.set_key(KeySlot::MarketEntryLong, "alt-1".into());

    let dead = super::newly_shadowed_keys(&before, &after);
    assert_eq!(dead.len(), 1, "{dead:?}");
    assert_eq!(dead[0].0, "New Long");
    assert!(dead[0].1.contains("Market entry Long"), "{}", dead[0].1);
    assert!(super::newly_shadowed_keys(&before, &before).is_empty());
}
