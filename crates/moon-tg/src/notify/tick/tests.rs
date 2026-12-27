//! Owner-thread notification tick, with synthetic trades and links.
//!
//! The host below never starts a bot and never opens the report database. A
//! missing override panics before it can touch a live session.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use moon_core::telegram::notify::{ChatNotify, NotifyFile, Pending};
use moon_core::telegram::runtime::NotifyStore;

use super::InjectedReads;
use crate::notify::down::Link;
use crate::notify::test_host::{CHAT, DuringJob, TempRoot, TickHost};
use crate::notify::trades::ClosedTrade;

/// Filtering decided rows must preserve complete documents, including waits, expiry and revocation.
#[test]
fn candidate_updates_match_full_document_decisions() {
    use moon_core::telegram::notify::{CardWait, CoreScope};
    for mode in 0..6 {
        let root = TempRoot::new(&format!("candidate-parity-{mode}"));
        let mut file = NotifyFile::default();
        let mut entry = ChatNotify {
            revision: 7,
            ..Default::default()
        };
        entry.settings.trades.on = mode != 1;
        entry.settings.charts.on = mode != 2;
        entry.settings.trades.cores = CoreScope::Only(vec![7]);
        entry.settings.trades.profit_at_least_usd = Some(1.0);
        entry.ledger.trades_enabled_utc = (mode != 3).then_some(1_000);
        entry.ledger.charts.enabled_utc = (mode != 4).then_some(1_000);
        for id in 0..30 {
            entry.ledger.seen.entry(7).or_default().insert(id, 1_500);
            entry
                .ledger
                .charts
                .seen
                .entry(7)
                .or_default()
                .insert(id, 1_500);
        }
        entry.ledger.seen.entry(8).or_default().insert(-1, -300_000);
        entry
            .ledger
            .charts
            .seen
            .entry(8)
            .or_default()
            .insert(-1, -300_000);
        for id in [30, 31, 90] {
            entry.ledger.held.entry(7).or_default().insert(id, 1_300);
            entry
                .ledger
                .charts
                .held
                .entry(7)
                .or_default()
                .insert(id, 1_300);
        }
        for id in [0, 32, 91] {
            entry.ledger.cards.entry(7).or_default().insert(
                id,
                CardWait {
                    queued_utc: 1_500,
                    message: Some(id + 100),
                    unchecked: false,
                },
            );
        }
        file.chats.insert(CHAT, entry);
        file.next_id = 4;
        file.outbox.push(Pending {
            id: 3,
            chat: CHAT,
            html: "existing card".into(),
            ..Default::default()
        });
        let loaded = super::Loaded {
            trades: (0..35)
                .map(|id| {
                    let mut row = closed_trade(
                        id,
                        if id == 34 { 900 } else { 1_500 },
                        "XALPHA",
                        (id != 31).then_some(2.0),
                    );
                    row.profit_native = Some(2.0);
                    row
                })
                .collect(),
        };
        let applies = [super::ChatApply {
            chat: CHAT,
            revision: if mode == 5 { 6 } else { 7 },
            visible: if mode == 4 { vec![8] } else { vec![7] },
            layout: Default::default(),
        }];
        let mut expected = file.clone();
        let (messages, due) =
            super::messages_for(&mut expected, &applies[0], &loaded, 2_000).unwrap_or_default();
        super::enqueue_all(&mut expected, CHAT, messages, 2_000);
        let mut store = NotifyStore::open(root.notifications()).unwrap();
        store.update(|stored| *stored = file).unwrap();
        let (patch, (skipped, charts)) =
            super::notification_update(&store.file, &applies, &loaded, 2_000);
        store.update_notifications(patch).unwrap();
        expected.ack_sequence = store.file.ack_sequence;
        assert_eq!(store.file, expected, "mode {mode}");
        assert_eq!(skipped, if mode == 5 { vec![CHAT] } else { vec![] });
        assert_eq!(
            charts.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
            due
        );
    }
}

/// Measure a full offered window after almost every close has already been decided.
#[test]
#[ignore = "scale probe"]
fn probe_full_window_notification_planning() {
    use std::hint::black_box;
    use std::time::Instant;
    let mut file = NotifyFile::default();
    let mut entry = ChatNotify::default();
    entry.settings.trades.on = true;
    entry.ledger.trades_enabled_utc = Some(1_000);
    for id in 0..50_000 {
        entry.ledger.seen.entry(7).or_default().insert(id, 1_500);
    }
    file.chats.insert(CHAT, entry);
    for id in 0..2_000 {
        file.outbox.push(Pending {
            id,
            chat: CHAT,
            html: "XALPHA ".repeat(64),
            ..Default::default()
        });
    }
    file.next_id = 2_000;
    let loaded = super::Loaded {
        trades: (0..50_003)
            .map(|id| closed_trade(id, 1_500, "XALPHA", Some(2.0)))
            .collect(),
    };
    let applies = [super::ChatApply {
        chat: CHAT,
        revision: 0,
        visible: vec![7],
        layout: Default::default(),
    }];
    let mut before = Vec::new();
    let mut after = Vec::new();
    let start = Instant::now();
    let candidates: Vec<_> = moon_core::telegram::notify::NotificationBatch::trade_candidates(
        &file.chats[&CHAT],
        &applies[0].visible,
        &loaded.trades,
        2_000,
    )
    .iter()
    .map(ClosedTrade::key)
    .collect();
    eprintln!(
        "probe full-window filtering {:.3} ms, {} candidate leaves",
        start.elapsed().as_secs_f64() * 1000.0,
        candidates.len()
    );
    let start = Instant::now();
    black_box(
        moon_core::telegram::notify::NotificationBatch::new(
            &file,
            &[CHAT],
            &candidates,
            Some(2_000 - moon_core::telegram::notify::trades::SEEN_WINDOW_SECS),
        )
        .finish(),
    );
    eprintln!(
        "probe full-window batch preparation {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    for round in 0..20 {
        for arm in [round % 2, 1 - round % 2] {
            if arm == 0 {
                let start = Instant::now();
                let mut copy = file.clone();
                let (messages, charts) =
                    super::messages_for(&mut copy, &applies[0], &loaded, 2_000).unwrap();
                super::enqueue_all(&mut copy, CHAT, messages, 2_000);
                black_box((&copy, charts));
                before.push(start.elapsed().as_secs_f64() * 1000.0);
            } else {
                let start = Instant::now();
                black_box(super::notification_update(&file, &applies, &loaded, 2_000));
                after.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    before.sort_by(f64::total_cmp);
    after.sort_by(f64::total_cmp);
    eprintln!(
        "probe full-window planning clone+decision {:.3} ms -> candidate+patch {:.3} ms (50003 rows, no journal I/O)",
        before[10], after[10]
    );
}

/// Projecting only scalars must keep the old cloned snapshot's chart/trade union and grants.
#[test]
fn read_floors_match_the_frozen_snapshot_projection() {
    let root = TempRoot::new("shot-parity");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.config.telegram.authorized_chat_ids.push(8);
    host.config.telegram.chat_profile_mut(8).core_uids = vec![3, 1];
    host.edit(|file| {
        for chat in [CHAT, 8, 9] {
            let mut entry = ChatNotify {
                revision: 7,
                ..Default::default()
            };
            entry.settings.trades.on = chat != 8;
            entry.settings.charts.on = true;
            entry.ledger.trades_enabled_utc = Some(1_000);
            entry.ledger.charts.enabled_utc = Some(500);
            file.chats.insert(chat, entry);
        }
    });
    let file = host.file();
    let expected: Vec<_> = file
        .chats
        .iter()
        .filter_map(|(&chat, entry)| {
            if !host.config.telegram.authorized_chat_ids.contains(&chat)
                || !(entry.settings.trades.on || entry.settings.charts.on)
            {
                return None;
            }
            let settings = entry.settings.clone();
            let ledger = entry.ledger.clone();
            let access = host.config.telegram.report_access(chat)?;
            let trades = settings
                .trades
                .on
                .then(|| super::read_from_utc(&ledger, 2_000))
                .flatten();
            let charts = settings
                .charts
                .on
                .then(|| super::floor_from(ledger.charts.enabled_utc, 2_000))
                .flatten();
            Some((
                chat,
                entry.revision,
                access,
                trades.into_iter().chain(charts).min(),
            ))
        })
        .collect();
    let store = host.state.notify_store_override.clone().unwrap();
    let actual: Vec<_> = super::notification_shots(&host, &store, 2_000)
        .into_iter()
        .map(|shot| (shot.chat, shot.revision, shot.access, shot.read_from))
        .collect();
    assert_eq!(actual, expected);
}

/// Time admission and revocation at ten cores, 5000 closes per chat and 10000 queued cards.
/// The complete population prevents a cheaper partial fixture from hiding ledger clones.
#[test]
#[ignore = "scale probe"]
fn probe_notify_hot_tick() {
    let root = TempRoot::new("scale-tick");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.state.visible_override = Some((1..=10).collect());
    host.edit(|file| {
        for chat in 1..=10 {
            let mut entry = ChatNotify::default();
            entry.settings.trades.on = true;
            entry.ledger.trades_enabled_utc = Some(1_000);
            for id in 0..5_000 {
                entry
                    .ledger
                    .seen
                    .entry(id as u64 % 10 + 1)
                    .or_default()
                    .insert(id, 2_000);
            }
            file.chats.insert(chat, entry);
        }
        for id in 0..10_000 {
            file.outbox.push(Pending {
                id,
                chat: CHAT,
                html: "XALPHA ".repeat(64),
                cores: Some(vec![1]),
                ..Default::default()
            });
        }
        file.next_id = 10_000;
    });
    host.config.telegram.authorized_chat_ids.extend(1..=10);
    host.state.last_notify_run = Some(std::time::Instant::now());
    let store = host.state.notify_store_override.clone().unwrap();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        super::maybe_spawn(&mut host, &store, 3_000);
    }
    eprintln!(
        "probe admission: {:.6} ms",
        start.elapsed().as_secs_f64() * 10.0
    );
    super::purge_revoked_rows(&host, &store);
    let start = std::time::Instant::now();
    for _ in 0..100 {
        super::purge_revoked_rows(&host, &store);
    }
    eprintln!(
        "probe unchanged purge: {:.6} ms",
        start.elapsed().as_secs_f64() * 10.0
    );
    assert_eq!(host.jobs, 0);
    assert_eq!(store.lock().unwrap().file.outbox.len(), 10_000);
}
/// No rows. Installed so a mistaken job does not open the report database.
fn empty_reads() -> InjectedReads {
    InjectedReads { trades: Vec::new() }
}

/// One closed trade on core 7.
///
/// Args:
///     rec_id: Report row id.
///     close_utc: Close time, UTC Unix seconds. The open time is ten seconds earlier.
///     coin: Market symbol the card must show.
///     profit_usd: Realised profit, or `None` when the row is unvalued.
///
/// Returns:
///     A trade whose name, strategy, and volume are fixed by this fixture.
fn closed_trade(rec_id: i64, close_utc: i64, coin: &str, profit_usd: Option<f64>) -> ClosedTrade {
    ClosedTrade {
        core: 7,
        rec_id,
        close_utc,
        coin: coin.to_string(),
        core_name: "CoreA".to_string(),
        strategy: String::new(),
        volume_usd: None,
        profit_usd,
        profit_pct: None,
        ..ClosedTrade::default()
    }
}

/// The two closes the trade tests inject: one after enable, one before it.
///
/// Returns:
///     Rec 11 closed at 1500, and rec 12 closed at 900.
fn closes_around_enable() -> InjectedReads {
    InjectedReads {
        trades: vec![
            closed_trade(11, 1_500, "NEWCOIN", None),
            closed_trade(12, 900, "OLDCOIN", None),
        ],
    }
}

/// Turn trade cards on at unix 1000 and record settings revision 1.
///
/// Args:
///     file: Document the host is about to save.
fn enable_trades(file: &mut NotifyFile) {
    let mut chat = ChatNotify {
        revision: 1,
        ..ChatNotify::default()
    };
    chat.settings.trades.on = true;
    chat.ledger.trades_enabled_utc = Some(1_000);
    file.chats.insert(CHAT, chat);
}

/// A chat with every switch off spawns nothing and writes nothing.
#[test]
fn all_off_chat_spawns_no_job_and_enqueues_nothing() {
    let root = TempRoot::new("all-off");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(|file| {
        file.chats.insert(CHAT, ChatNotify::default());
    });
    host.state.injected_reads = Some(empty_reads());
    host.tick(2_000);
    assert_eq!(host.jobs, 0, "an all-off file must not spawn a read");
    assert!(host.outbox().is_empty(), "an all-off file must not enqueue");
}

/// A close after the enable moment is sent once. An older close is not, and the next tick adds nothing.
#[test]
fn enabled_chat_enqueues_closes_after_enable_once() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("trades");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(enable_trades);
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.tick(2_000);
    let rows = host.outbox();
    assert_eq!(rows.len(), 1, "only the close after enable is announced");
    assert_eq!(rows[0].chat, CHAT);
    assert_eq!(rows[0].created_utc, 2_000);
    assert_eq!(rows[0].cores, Some(vec![7]));
    assert!(rows[0].html.contains("NEWCOIN"), "{}", rows[0].html);
    assert!(
        !rows[0].html.contains("OLDCOIN"),
        "a close before enable must stay out of the card: {}",
        rows[0].html
    );
    assert_eq!(host.seen_ids(), BTreeSet::from([11]));
    assert_eq!(host.jobs, 1);
    host.tick(2_000);
    assert_eq!(host.jobs, 1, "the interval has not elapsed");
    assert_eq!(
        host.outbox().len(),
        1,
        "a second tick must not send the card again"
    );
    assert_eq!(host.seen_ids(), BTreeSet::from([11]));
}

/// Falling back to the default layout in the push path would ignore the station's saved card.
#[test]
fn stored_layout_reaches_the_notification_outbox() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("card-layout");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(enable_trades);
    host.config.telegram.bot.message_layout.card = moon_core::config::telegram_layout::CardLayout {
        lines: vec![vec![moon_core::config::telegram_layout::CardField::Core]],
        core_hashtag: false,
        ..Default::default()
    };
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.tick(2_000);
    let rows = host.outbox();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].html, "Name: CoreA");
}

/// A settings revision that moves while the job runs skips the chat.
#[test]
fn revision_changed_during_the_job_skips_the_chat() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("revision");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(enable_trades);
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.during = DuringJob::BumpRevision(CHAT);
    host.tick(2_000);
    assert_eq!(host.jobs, 1);
    assert!(
        host.outbox().is_empty(),
        "a moved revision must not enqueue"
    );
    assert!(
        host.seen_ids().is_empty(),
        "a skipped chat must not mark seen"
    );
    assert!(!host.state.notify_busy, "finish must clear the busy flag");
    assert_eq!(
        host.file().chats.get(&CHAT).map(|chat| chat.revision),
        Some(2),
        "the in-flight settings save is the revision finish compares against"
    );
}

/// A fresh process with the same file does not send a close that is already in the ledger.
#[test]
fn restart_does_not_resend_a_seen_close() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("restart");
    let path = root.notifications();
    let first_html = {
        let mut host = TickHost::open(path.clone());
        host.admit(CHAT);
        host.edit(enable_trades);
        host.state.visible_override = Some(vec![7]);
        host.state.injected_reads = Some(closes_around_enable());
        host.tick(2_000);
        let html = host.htmls();
        assert_eq!(html.len(), 1);
        assert!(html[0].contains("NEWCOIN"));
        html
    };
    let mut host = TickHost::open(path);
    host.admit(CHAT);
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.tick(2_000);
    assert_eq!(host.jobs, 1, "the restarted tick still reads");
    assert_eq!(
        host.htmls(),
        first_html,
        "a seen close must not be queued again"
    );
    assert_eq!(host.seen_ids(), BTreeSet::from([11]));
}

/// One down notice after the delay, one back notice, and no repeats.
#[test]
fn down_after_the_delay_is_enqueued_once() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("down");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(|file| {
        let mut chat = ChatNotify::default();
        chat.settings.down.on = true;
        chat.settings.down.after_minutes = 1;
        file.chats.insert(CHAT, chat);
    });
    host.state.visible_override = Some(vec![1]);
    host.state.injected_reads = Some(empty_reads());
    host.state.down_links_override = Some(vec![(1, "AlphaCore".to_string(), Link::Lost)]);

    host.tick(-90);
    host.edit(|file| file.chats.get_mut(&CHAT).unwrap().settings.down.on = false);
    host.tick(-30);
    host.edit(|file| file.chats.get_mut(&CHAT).unwrap().settings.down.on = true);
    host.tick(0);
    assert!(
        host.outbox().is_empty(),
        "the loss is still inside the delay"
    );
    assert_eq!(host.jobs, 0);

    host.tick(60);
    let down = host.outbox();
    assert_eq!(down.len(), 1);
    assert_eq!(down[0].created_utc, 60);
    assert_eq!(down[0].chat, CHAT);
    assert_eq!(down[0].cores, Some(vec![1]));
    assert!(down[0].html.contains("AlphaCore"), "{}", down[0].html);
    assert!(
        down[0].html.contains("lost connection since"),
        "{}",
        down[0].html
    );

    host.tick(120);
    assert_eq!(
        host.outbox().len(),
        1,
        "a still-lost core is not announced twice"
    );

    host.state.down_links_override = Some(vec![(1, "AlphaCore".to_string(), Link::Up)]);
    host.tick(180);
    let both = host.outbox();
    assert_eq!(both.len(), 2);
    assert!(
        both[0].html.contains("lost connection since"),
        "{}",
        both[0].html
    );
    assert!(
        both[1].html.contains("connection restored"),
        "{}",
        both[1].html
    );
    assert_eq!(both[1].created_utc, 180);
    assert_eq!(both[1].chat, CHAT);
    assert_eq!(both[1].cores, Some(vec![1]));

    host.tick(240);
    assert_eq!(
        host.outbox().len(),
        2,
        "a second up observation adds nothing"
    );
    assert_eq!(host.jobs, 0, "a down-only chat does not read the replica");
}

/// Unpairing while the job runs skips the chat.
#[test]
fn unpaired_chat_is_skipped_when_the_job_finishes() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("unpair");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(enable_trades);
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.during = DuringJob::Unpair;
    host.tick(2_000);
    assert_eq!(host.jobs, 1);
    assert!(
        host.outbox().is_empty(),
        "an unpaired chat must not enqueue"
    );
    assert!(
        host.seen_ids().is_empty(),
        "an unpaired chat must not mark seen"
    );
    assert!(!host.state.notify_busy);
}

/// A store pointer that changed while the job ran skips every chat.
#[test]
fn replaced_store_skips_every_chat() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("replace");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(enable_trades);
    host.state.visible_override = Some(vec![7]);
    host.state.injected_reads = Some(closes_around_enable());
    host.during = DuringJob::ReplaceStore;
    host.tick(2_000);
    assert_eq!(host.jobs, 1);
    assert!(
        host.outbox().is_empty(),
        "a replaced store must not be written"
    );
    assert!(host.seen_ids().is_empty());
    assert!(!host.state.notify_busy);
}

/// One queued row for a viewer fixture.
///
/// Args:
///     id: Outbox id. Tests pick ids so the remaining rows are obvious.
///     cores: Cores the row discloses. `None` is an unknown legacy row.
///         `Some([])` discloses no core and is not unknown.
///
/// Returns:
///     A row addressed to [`CHAT`].
fn queued(id: u64, cores: Option<Vec<u64>>) -> Pending {
    Pending {
        id,
        chat: CHAT,
        html: format!("row {id}"),
        created_utc: 1,
        cores,
        auto: None,
        ..Pending::default()
    }
}

/// Seed three outbox rows and an all-off chat so the tick purges and does not send.
///
/// Args:
///     host: Host whose store will hold the rows.
fn seed_mixed_outbox(host: &TickHost) {
    host.edit(|file| {
        file.outbox = vec![
            queued(1, Some(vec![7])),
            queued(2, Some(vec![8])),
            queued(3, None),
        ]
        .into();
        file.next_id = 4;
        file.chats.insert(CHAT, ChatNotify::default());
    });
}

/// A viewer drops a revoked core and an unknown row before anything is sent.
#[test]
fn viewer_outbox_drops_revoked_and_unknown_rows_before_send() {
    let root = TempRoot::new("viewer-purge");
    let mut host = TickHost::open(root.notifications());
    host.config.telegram.authorized_chat_ids = vec![CHAT];
    host.config.telegram.owner_chat_id = None;
    host.config.telegram.chat_profile_mut(CHAT).core_uids = vec![8];
    seed_mixed_outbox(&host);
    host.tick(2_000);
    let ids: Vec<u64> = host.outbox().into_iter().map(|row| row.id).collect();
    assert_eq!(ids, vec![2]);
    assert_eq!(host.jobs, 0, "an all-off chat must not send");
}

/// The owner keeps an unknown row and drops a hidden core before anything is sent.
#[test]
fn owner_outbox_keeps_unknown_rows_and_drops_a_hidden_core() {
    let root = TempRoot::new("owner-purge");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.state.visible_override = Some(vec![8]);
    seed_mixed_outbox(&host);
    host.tick(2_000);
    let ids: Vec<u64> = host.outbox().into_iter().map(|row| row.id).collect();
    assert_eq!(ids, vec![2, 3]);
    assert_eq!(host.jobs, 0, "an all-off chat must not send");
}

/// `seen` and `trades_enabled_utc` written after the down snapshot must survive the write.
#[test]
fn write_down_keeps_seen_and_the_trade_floor_set_after_the_snapshot() {
    let root = TempRoot::new("down-partial");
    let store = Mutex::new(NotifyStore::open(root.notifications()).expect("open"));
    {
        let mut guard = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .update(|file| {
                let mut chat = ChatNotify::default();
                chat.ledger.down_announced.insert(1);
                file.chats.insert(CHAT, chat);
            })
            .expect("seed");
    }
    let mut stepped = {
        let guard = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.file.chats[&CHAT].ledger.clone()
    };
    {
        let mut guard = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .update(|file| {
                let entry = file.chats.get_mut(&CHAT).expect("chat");
                entry.ledger.seen.insert(9, BTreeMap::from([(3, 50)]));
                entry.ledger.trades_enabled_utc = Some(40);
            })
            .expect("live edit");
    }
    stepped.down_announced.insert(4);
    let wrote = super::write_down(&store, CHAT, stepped.clone(), Vec::new(), 80);
    assert!(matches!(wrote, Ok(true)), "the down write must land");
    let ledger = store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .file
        .chats[&CHAT]
        .ledger
        .clone();
    assert_eq!(ledger.down_announced, stepped.down_announced);
    assert_eq!(ledger.trades_enabled_utc, Some(40));
    assert_eq!(
        ledger.seen.get(&9).and_then(|rows| rows.get(&3)).copied(),
        Some(50)
    );
}

/// A BTC card sent before its valuation waits for it when the chat asks for the dollars: the
/// sender records its message, and the read that finds the trade valued queues an edit of that
/// message and stops waiting. A USDT card never waits — its amount already is dollars.
#[test]
fn a_waiting_card_gets_its_dollars_written_in() {
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("followup");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    host.edit(|file| {
        enable_trades(file);
        file.chats
            .get_mut(&CHAT)
            .unwrap()
            .settings
            .trades
            .usd_followup = true;
    });
    host.state.visible_override = Some(vec![7]);
    let mut btc = closed_trade(11, 1_500, "ETHBTC", None);
    btc.quote = moon_core::db::QuoteCurrency::from_report_ordinal(0);
    btc.profit_native = Some(0.00012);
    let mut usdt = closed_trade(12, 1_501, "ACEUSDT", Some(1.0));
    usdt.quote = moon_core::db::QuoteCurrency::from_report_ordinal(1);
    usdt.profit_native = Some(1.0);
    host.state.injected_reads = Some(InjectedReads {
        trades: vec![btc.clone(), usdt],
    });
    host.tick(2_000);
    let rows = host.outbox();
    assert_eq!(rows.len(), 2);
    let key = moon_core::telegram::notify::CardKey {
        core: 7,
        rec_id: 11,
    };
    assert_eq!(rows[0].card, Some(key));
    assert!(rows[0].html.contains("+0.00012 BTC"), "{}", rows[0].html);
    assert!(!rows[0].html.contains('\u{2248}'));
    assert_eq!(rows[1].card, None, "a USDT card has nothing to wait for");
    // The sender's ack: the rows leave the outbox and the card's message is recorded.
    host.edit(|file| {
        file.outbox.clear();
        let wait = file
            .chats
            .get_mut(&CHAT)
            .unwrap()
            .ledger
            .cards
            .get_mut(&7)
            .unwrap();
        wait.get_mut(&11).unwrap().message = Some(555);
    });
    btc.profit_usd = Some(7.5);
    host.state.injected_reads = Some(InjectedReads { trades: vec![btc] });
    host.state.last_notify_run = None;
    host.tick(2_100);
    let rows = host.outbox();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].edit, Some(555));
    assert!(rows[0].html.contains("\u{2248} +7.50$"), "{}", rows[0].html);
    assert!(host.file().chats[&CHAT].ledger.cards.is_empty());
}
