//! Connection transitions, minute summaries and market freshness.

use super::*;
use crate::problem_report::feed_record::{Registry, register};

/// Failed first connects and repeated failures must not add losses.
#[test]
fn four_losses_include_an_open_one_until_ready() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.status(100, false);
    assert_eq!(feed.read_drops(100).unwrap().complete_from_ms, None);
    feed.status(200, true);
    assert_eq!(feed.read_drops(200).unwrap().count, 0);
    for start in [1000, 3000, 5000] {
        feed.status(start, false);
        feed.status(start + 300, false);
        feed.status(start + 900, true);
    }
    feed.status(7000, false);
    let open = feed.read_drops(8000).unwrap();
    assert_eq!(open.count, 4);
    assert_eq!(
        open.drops.last(),
        Some(&LinkDrop {
            lost_ms: 7000,
            back_ms: None,
            ended_ms: None
        })
    );
    feed.status(18_000, true);
    feed.status(20_000, true);
    let closed = feed.read_drops(20_000).unwrap();
    assert_eq!(closed.count, 4);
    assert_eq!(closed.longest_ms, Some(11_000));
    assert_eq!(closed.drops[3].back_ms, Some(18_000));
}

/// The longest outage is outside the 64 retained details, then ages out of the half hour.
#[test]
fn two_hundred_losses_keep_their_count_and_worst() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.status(0, true);
    for n in 0..200 {
        let start = 1_000 + n * 6_000;
        feed.status(start, false);
        feed.status(start + if n == 0 { 5_000 } else { 200 }, true);
    }
    let all = feed.read_drops(1_200_000).unwrap();
    assert_eq!(all.drops.len(), 64);
    assert_eq!(all.count, 200);
    assert_eq!(all.longest_ms, Some(5_000));
    let partial = feed.read_drops(1_830_000).unwrap();
    assert_eq!(partial.complete_from_ms, Some(55_201));
    assert_eq!(partial.count, 190);
    let later = feed.read_drops(1_860_000).unwrap();
    assert_eq!(later.count, 190);
    assert_eq!(later.longest_ms, Some(200));
    let expired = feed.read_drops(3_000_000).unwrap();
    assert_eq!(expired.count, 0);
    assert_eq!(expired.longest_ms, None);
}

/// An active respawn loses the link until Ready without accepting old price stamps.
#[test]
fn retirement_and_market_age_follow_the_endpoint() {
    let registry = Registry::default();
    let first = register(&registry, 1, ("A", "A"), 0).unwrap();
    first.status(1000, true);
    first.prices_updated(1200);
    let next = register(&registry, 1, ("A", "A"), 2000).unwrap();
    first.status(2100, false);
    first.prices_updated(2200);
    next.status(2300, false);
    next.status(2400, true);
    let read = next.read_drops(2500).unwrap();
    assert_eq!(read.count, 1);
    assert_eq!(read.longest_ms, Some(400));
    assert_eq!(read.drops[0].lost_ms, 2000);
    assert_eq!(next.last_prices_ms(), Some(1200));
    next.status(2600, false);
    let replacement = register(&registry, 1, ("B", "A"), 2700).unwrap();
    assert_eq!(replacement.last_prices_ms(), None);
    assert_eq!(replacement.read_drops(2800).unwrap().count, 0);
}

/// Both a short overlap and an outage longer than the entire window retain their full lengths.
#[test]
fn expiration_uses_recovery_even_after_overflow() {
    for (back, read) in [(28, 31), (35, 36)] {
        let mut drops = LinkDrops::default();
        drops.status(0, false, true);
        drops.status(0, true, false);
        drops.status(back * MINUTE_MS, false, true);
        let sample = drops.snapshot(read * MINUTE_MS);
        assert_eq!(sample.count, 1);
        assert_eq!(sample.longest_ms, Some(back * MINUTE_MS));
        for n in 1..=64 {
            let at = read * MINUTE_MS + 2 * n;
            drops.status(at, true, false);
            drops.status(at + 1, false, true);
        }
        let overflow = drops.snapshot(read * MINUTE_MS + 200);
        assert_eq!(overflow.count, 65);
        assert_eq!(overflow.longest_ms, Some(back * MINUTE_MS));
        let expired = drops.snapshot((back + 30) * MINUTE_MS + 1);
        assert_eq!(expired.count, 64);
        assert_eq!(expired.longest_ms, Some(1));
    }
}

/// A future recovery must not pin expired details or minutes behind it after a clock step.
#[test]
fn backward_jump_does_not_block_expiration() {
    let mut drops = LinkDrops::default();
    drops.status(3_600_000, false, true);
    assert_eq!(drops.snapshot(0).complete_from_ms, Some(0));
    for at in [3_600_000, 1, 3_600_010, 10] {
        drops.status(at, true, false);
        drops.status(at + 1, false, true);
    }
    // Both old rows have expired, and neither future loss belongs to this snapshot yet.
    assert_eq!(drops.snapshot(1_800_100).count, 0);
    assert_eq!(drops.snapshot(3_600_020).count, 2);
    for n in 1..=64 {
        let at = 1_800_100 + 2 * n;
        drops.status(at, true, false);
        drops.status(at + 1, false, true);
    }
    assert_eq!(drops.snapshot(1_800_300).count, 64);
    assert_eq!(drops.snapshot(3_600_020).count, 66);
}
