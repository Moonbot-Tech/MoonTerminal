use super::*;

/// The layout of a summary, with one note.
fn summary() -> Vec<u8> {
    let mut out = vec![1];
    out.extend(42_u64.to_le_bytes());
    for moment in [1_000_i64, 2_000] {
        out.extend(moment.to_le_bytes());
    }
    for count in [900_u64, 1, 2] {
        out.extend(count.to_le_bytes());
    }
    for value in 1..=8 {
        out.extend(f64::from(value).to_le_bytes());
    }
    for count in [3_u32, 4, 5] {
        out.extend(count.to_le_bytes());
    }
    for text in ["rules", "\u{1}"] {
        if text == "rules" {
            out.extend(5_u16.to_le_bytes());
            out.extend(text.as_bytes());
        } else {
            // One note, a word long.
            out.extend(1_u16.to_le_bytes());
            out.extend(4_u16.to_le_bytes());
            out.extend(b"note");
        }
    }
    out
}

/// A deal: long, closed or not, by its number and its two orders.
fn deal(id: u64, closed: u8, exit_us: i64) -> Vec<u8> {
    let mut out = Vec::new();
    for number in [id, 77, 1, 10 * id, 10 * id + 1] {
        out.extend(number.to_le_bytes());
    }
    out.extend(2_u16.to_le_bytes());
    out.extend([0, closed]);
    for moment in [100_i64, exit_us] {
        out.extend(moment.to_le_bytes());
    }
    for value in 1..=8 {
        out.extend(f64::from(value).to_le_bytes());
    }
    out
}

/// An event about an order of a deal.
fn event(at_us: i64, kind: u8, reason: u16, order: u64, deal: u64) -> Vec<u8> {
    caused(at_us, 0, kind, reason, order, deal)
}

/// The same with the event it came from. An event's number is its moment.
fn caused(at_us: i64, cause: u64, kind: u8, reason: u16, order: u64, deal: u64) -> Vec<u8> {
    let mut out = at_us.to_le_bytes().to_vec();
    for number in [at_us as u64, cause, 77, 1, order, deal] {
        out.extend(u64::to_le_bytes(number));
    }
    out.extend(2_u16.to_le_bytes());
    out.extend([kind, 1]);
    out.extend(reason.to_le_bytes());
    out.extend(9_u16.to_le_bytes());
    for value in 1..=3 {
        out.extend(f64::from(value).to_le_bytes());
    }
    out
}

/// Three sections after their lengths.
fn sections(parts: [&[u8]; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend(u32::try_from(part.len()).unwrap().to_le_bytes());
        out.extend(part);
    }
    out
}

#[test]
fn a_finished_run_is_read_field_by_field() {
    let deals = [deal(1, 1, 300), deal(2, 0, 0)].concat();
    let event = event(250, 14, 5, 11, 1);
    let reply = [vec![1], sections([&summary(), &deals, &event])].concat();
    let Ok(State::Done(parts)) = state(&reply) else {
        panic!("a finished run");
    };
    let report = report(parts).unwrap();
    let s = &report.summary;
    assert_eq!(
        (s.seed, s.prints, s.from.us(), s.to.us()),
        (42, 900, 1_000, 2_000)
    );
    assert_eq!((s.start_balance, s.max_drawdown), (1.0, 8.0));
    assert_eq!(
        (s.open_orders, s.open_positions, s.pending_commands),
        (3, 4, 5)
    );
    assert_eq!(
        (s.rules.as_str(), &s.notes[..]),
        ("rules", &["note".to_owned()][..])
    );
    let first = &report.deals[0];
    assert_eq!((first.market, first.short, first.closed), (2, false, true));
    assert_eq!(first.exit.unwrap().at.us(), 300);
    assert_eq!((first.entry_price, first.exit.unwrap().price), (1.0, 2.0));
    assert_eq!(
        (first.entered_qty, first.exited_qty, first.fees),
        (3.0, 4.0, 5.0)
    );
    assert_eq!(
        (first.realized, first.mark_price, first.unrealized),
        (6.0, 7.0, 8.0)
    );
    // Nothing sold back: no exit, rather than one at the epoch for nothing.
    assert_eq!(report.deals[1].exit, None);
    let event = &report.events[0];
    assert_eq!(
        (event.kind, event.side),
        (Some(EventKind::Stop), Some(Side::Sell))
    );
    assert_eq!((event.trigger_key, event.remaining), (9, 3.0));
}

#[test]
fn a_reason_after_each_deal_is_read_without_events() {
    let two = |second: u8| {
        let mut summary = summary();
        // The number of deals, after the version, the seed, two moments and the prints.
        summary[33..41].copy_from_slice(&2_u64.to_le_bytes());
        let deals = [deal(1, 1, 300), vec![15], deal(2, 1, 400), vec![second]].concat();
        report([&summary, &deals, &[]]).unwrap()
    };
    let read = two(19);
    let reasons = read.deals.iter().map(|deal| read.exit_reason(deal));
    // 19 is the take profit filled where it was first placed: nothing drove it there.
    assert_eq!(
        reasons.collect::<Vec<_>>(),
        [Some(ExitReason::PriceDown), None]
    );
    assert_eq!(read.deals[1].entered_qty, 3.0);
    let newer = two(200);
    assert_eq!(newer.exit_reason(&newer.deals[1]), None);
}

#[test]
fn the_market_at_the_entry_is_read_with_and_without_a_reason_after_it() {
    let snapshot = |first: f32, lag: i64| {
        let mut out = Vec::new();
        for place in 0..23_u8 {
            out.extend((first + f32::from(place)).to_le_bytes());
        }
        out.extend(lag.to_le_bytes());
        out
    };
    let mut summary = summary();
    summary[33..41].copy_from_slice(&2_u64.to_le_bytes());
    let read = |rows: [Vec<u8>; 2]| report([&summary, &rows.concat(), &[]]).unwrap().deals;
    let told = |deal: &RunDeal| {
        let snapshot = deal.snapshot.as_ref().unwrap();
        let named =
            |name| snapshot.values[SNAPSHOT_FIELDS.iter().position(|f| *f == name).unwrap()];
        (
            named("btc1hdelta"),
            named("dmark"),
            snapshot.lag_tp_ms,
            deal.exit_code,
        )
    };
    let row = |id, first, lag, reason: &[u8]| {
        [deal(id, 1, 300), snapshot(first, lag), reason.to_vec()].concat()
    };
    let bare = read([row(1, 100.0, 27, &[]), row(2, 200.0, 0, &[])]);
    assert_eq!(told(&bare[0]), (100.0, 122.0, 27, None));
    assert_eq!(told(&bare[1]), (200.0, 222.0, 0, None));
    let both = read([row(1, 100.0, 27, &[15]), row(2, 200.0, -1, &[19])]);
    assert_eq!(told(&both[0]), (100.0, 122.0, 27, Some(15)));
    assert_eq!(told(&both[1]), (200.0, 222.0, -1, Some(19)));
}

#[test]
fn a_run_under_way_and_a_stopped_one_are_told_apart() {
    assert_eq!(state(&[0, 0x10, 0x27]), Ok(State::Running(10_000)));
    assert_eq!(state(&[2]), Ok(State::Stopped));
    assert!(state(&[3]).is_err());
    assert!(state(&[]).is_err());
}

/// A reply cut at any byte is an error; none of the cuts is read past its end.
#[test]
fn a_cut_reply_is_an_error_at_every_length() {
    let parts = sections([&summary(), &deal(1, 1, 300), &event(1, 1, 0, 0, 0)]);
    let single = [vec![1], parts.clone()].concat();
    let read = |reply: &[u8]| match state(reply)? {
        State::Done(parts) => report(parts).map(|_| ()),
        _ => Ok(()),
    };
    assert_eq!(read(&single), Ok(()));
    let mut answers = 1_u32.to_le_bytes().to_vec();
    answers.extend(0_u32.to_le_bytes());
    answers.extend(&parts);
    assert!(batch(&answers).is_ok());
    for end in 0..single.len() {
        assert!(read(&single[..end]).is_err(), "cut at {end}");
    }
    for end in 0..answers.len() {
        assert!(batch(&answers[..end]).is_err(), "batch cut at {end}");
    }
    // A section whose rows do not come out whole, and bytes after the end.
    assert!(report([&summary(), &deal(1, 1, 300)[..123], &[]]).is_err());
    assert!(state(&[single, vec![0]].concat()).is_err());
}

#[test]
fn a_refused_variant_fails_alone_and_keeps_its_place() {
    let mut answers = 2_u32.to_le_bytes().to_vec();
    answers.extend(422_u32.to_le_bytes());
    answers.extend([3, 0]);
    answers.extend(b"bad");
    answers.extend(0_u32.to_le_bytes());
    answers.extend(sections([&summary(), &deal(1, 1, 300), &[]]));
    let answers = batch(&answers).unwrap();
    assert_eq!(
        answers[0],
        Err(Refusal {
            code: 422,
            text: "bad".into()
        })
    );
    assert_eq!(answers[1].as_ref().unwrap().deals.len(), 1);
}

/// The same number means one thing for an entry order and another for an exit order.
#[test]
fn a_reason_is_read_by_whose_order_it_was() {
    let events = [
        event(100, 7, 5, 10, 1),
        event(200, 7, 15, 11, 1),
        event(210, 4, 107, 0, 0),
        event(220, 7, 5, 88, 3),
        event(230, 7, 5, 12, 1),
        event(400, 14, 5, 11, 1),
        event(500, 99, 5, 0, 0),
    ]
    .concat();
    let deals = [deal(1, 1, 300), deal(2, 0, 0)].concat();
    let report = report([&summary(), &deals, &events]).unwrap();
    let reasons: Vec<_> = report.events.iter().map(|e| report.reason(e)).collect();
    assert_eq!(
        reasons,
        [
            Reason::Entry(EntryReason::MarketNearer),
            Reason::Exit(ExitReason::PriceDown),
            Reason::Skip(SkipReason::MaxOrdersPerMarket),
            // Of a deal that never was, so of an entry; then an exit the deal had before its last.
            Reason::Entry(EntryReason::MarketNearer),
            Reason::Exit(ExitReason::StopLoss),
            Reason::Exit(ExitReason::StopLoss),
            Reason::Unnamed(5),
        ]
    );
    // An event of a kind unknown here is kept, with no order and so no side.
    assert_eq!((report.events[6].kind, report.events[6].side), (None, None));
}

/// A deal closes at 300. Only what had moved its exit order by then explains the price.
#[test]
fn an_exit_is_explained_by_the_last_move_that_took_effect() {
    let why = |events: &[Vec<u8>]| {
        let deals = [deal(1, 1, 300), deal(2, 0, 0)].concat();
        let report = report([&summary(), &deals, &events.concat()]).unwrap();
        assert_eq!(report.exit_reason(&report.deals[1]), None, "still open");
        report.exit_reason(&report.deals[0])
    };
    let down = [event(200, 7, 15, 11, 1), caused(210, 200, 8, 0, 11, 1)];
    let stop = [event(280, 14, 5, 11, 1), caused(281, 280, 7, 5, 11, 1)];
    let entry = [event(100, 7, 5, 10, 1), caused(110, 100, 8, 0, 10, 1)];
    assert_eq!(why(&entry), None, "the entry's moves are not the exit's");
    assert_eq!(why(&down), Some(ExitReason::PriceDown));
    // The stop's move was still on its way: the order was filled where the one before left it.
    let late = [down.concat(), stop.concat()];
    assert_eq!(why(&late), Some(ExitReason::PriceDown));
    let applied = [late.concat(), caused(290, 281, 8, 0, 11, 1)];
    assert_eq!(why(&applied), Some(ExitReason::StopLoss));
    let after = [down.concat(), caused(310, 281, 8, 0, 11, 1)];
    assert_eq!(why(&after), Some(ExitReason::PriceDown));
    // A stop that closed without moving the order.
    assert_eq!(
        why(&[event(280, 14, 11, 11, 1)]),
        Some(ExitReason::ExchangeStop)
    );
}
