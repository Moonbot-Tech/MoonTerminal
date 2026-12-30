//! Replay X11's coalesced and split event batches on any build host.

use super::*;

/// A split repeat survives a focus change. A real release ends even a long first delay.
#[test]
fn x11_repeats_survive_a_returning_owner_until_a_pause() {
    let owner = WindowId::from(1);
    let peer = WindowId::from(2);
    let mut keys = Keys::default();
    let start = Instant::now();
    keys.spend(owner, "!", start);
    keys.spend(peer, "delete", start);
    assert!(keys.blocks(peer, "1", false, true, start));
    keys.release("1", start);
    let next = start + Duration::from_millis(29);
    assert!(keys.blocks(peer, "1", false, true, next));
    keys.release("1", next);
    assert!(!keys.blocks(peer, "1", false, true, next + Duration::from_millis(31)));
    assert!(!keys.blocks(peer, "1", true, true, next + Duration::from_millis(35)));
    keys.spend(owner, "tab", next);
    keys.activation(owner, false);
    assert!(keys.blocks(peer, "tab", false, true, next));
    keys.activation(owner, true);
    assert!(keys.blocks(owner, "tab", false, true, next));
    assert!(keys.blocks(owner, "delete", false, true, next));
    let repeat = next + Duration::from_millis(30);
    assert!(keys.blocks(owner, "tab", false, true, repeat));
    keys.release("tab", repeat);
    assert!(!keys.blocks(
        owner,
        "tab",
        false,
        true,
        repeat + Duration::from_millis(31)
    ));
    assert!(keys.blocks(
        owner,
        "delete",
        false,
        true,
        start + Duration::from_millis(500)
    ));
}

/// A closed editor cannot authorize the first delayed repeat or its 25 Hz stream.
#[test]
fn x11_close_blocks_continuing_repeats_but_recovers_without_key_up() {
    let owner = WindowId::from(1);
    let peer = WindowId::from(2);
    let mut keys = Keys::default();
    let start = Instant::now();
    keys.spend(owner, "!", start);
    keys.spend(owner, "delete", start);
    keys.closed(owner);
    for ms in [500, 540, 580, 620, 660] {
        assert!(
            keys.blocks(peer, "1", false, true, start + Duration::from_millis(ms)),
            "{ms} ms"
        );
    }
    assert!(!keys.blocks(
        peer,
        "delete",
        false,
        true,
        start + Duration::from_millis(700)
    ));
    assert!(keys.blocks(peer, "1", true, true, start + Duration::from_millis(700)));
    assert!(keys.blocks(peer, "1", false, true, start + Duration::from_millis(740)));
    assert!(!keys.blocks(peer, "1", false, true, start + Duration::from_millis(850)));
}

/// A lost release expires without waiting for the editor to regain focus. A delivered
/// one lets the user type again even before the initial repeat would have arrived.
#[test]
fn x11_focus_loss_bounds_a_missing_release_and_honours_a_real_one() {
    let owner = WindowId::from(1);
    let peer = WindowId::from(2);
    let mut keys = Keys::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for key in ["a", "b", "c", "d"] {
        keys.spend(owner, key, start);
    }
    keys.spend(owner, "d", at(500));
    keys.activation(owner, false);
    keys.release("a", at(510));
    assert!(keys.blocks(peer, "c", false, true, at(520)));
    assert!(keys.blocks(peer, "d", false, true, at(540)));
    assert!(!keys.blocks(peer, "a", false, true, at(550)));
    assert!(!keys.blocks(peer, "d", false, true, at(660)));
    assert!(!keys.blocks(peer, "b", false, true, at(700)));
    assert!(!keys.blocks(peer, "c", false, true, at(700)));
    keys.activation(owner, true);
    assert!(!keys.blocks(peer, "a", true, true, at(710)));
}
