use super::*;

/// A donor whose stream is alive at `at_ms` in epoch 0.
fn alive_at(at_ms: i64) -> Pulse {
    let mut pulse = Pulse::default();
    pulse.beat(at_ms);
    pulse
}

/// The defect this guards: a Compact donor that does not load a market still pulses with the
/// trades of the pairs it does load, and filing that market up to the pulse wrote stretches no
/// print could ever reach as a market that was silent. A pair without a ring has no frontier.
#[test]
fn a_pair_without_a_ring_gets_no_frontier_from_a_live_stream() {
    let pulse = alive_at(10_000);
    assert_eq!(pulse.frontier_ms(0, false), None);
}

/// A pair that reads its prints through a ring files up to the stream's pulse, as before.
#[test]
fn a_pair_with_a_ring_files_up_to_the_pulse() {
    let pulse = alive_at(10_000);
    assert_eq!(pulse.frontier_ms(0, true), Some(10_000));
}

/// After a break the previous epoch still files what it brought, but only for a pair that had a
/// ring; an epoch two steps back has nothing left to file.
#[test]
fn a_broken_stream_files_the_previous_epoch_only_for_a_pair_with_a_ring() {
    let mut pulse = alive_at(10_000);
    pulse.beat(10_000 + STALL_MS + 1);
    assert_eq!(
        pulse.epoch, 1,
        "a packet after the stall limit starts an epoch"
    );
    assert_eq!(pulse.frontier_ms(0, true), Some(10_000));
    assert_eq!(pulse.frontier_ms(0, false), None);
    pulse.next_epoch();
    assert_eq!(pulse.frontier_ms(0, true), None);
}
