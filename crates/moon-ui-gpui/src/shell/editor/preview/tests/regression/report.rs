//! A real report reader and writer, isolated in this test's private profile.

use super::*;
use crate::panels::ReportPanel;
use moon_core::db::{self, DbMsg};
use rusqlite::Connection;
use std::time::Duration;

/// Give the writer a local replica with two closed orders under the preview's core filter.
fn reports() -> db::ReportsHandle {
    let path = paths::reports_db_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
            coin TEXT, buydate INTEGER, closedate INTEGER, buyprice REAL, sellprice REAL,
            basecurrency INTEGER, profitbtc REAL, spentbtc REAL, emulator INTEGER, deleted INTEGER,
            PRIMARY KEY (core_uid, newrecid)
        )",
    )
    .unwrap();
    for (id, coin) in [(1, A), (2, B)] {
        conn.execute(
            "INSERT INTO orders_rep VALUES (
                2, 'CORE_B', ?1, ?2, unixepoch(), unixepoch(), 100, 101, 1, 1, 100, 0, 0
            )",
            rusqlite::params![id, coin],
        )
        .unwrap();
    }
    drop(conn);
    let permit = db::report_recovery::prepare().expect("private reports lease");
    let handle = db::spawn_writer(permit).expect("private reports writer");
    assert!(handle.tx.flush(Duration::from_secs(5)));
    handle
}

/// Read durable preferences independently of the UI, while allowing real row commits.
fn metadata() -> Vec<(String, String)> {
    let conn = db::open_reader().unwrap();
    let mut statement = conn
        .prepare("SELECT key, value FROM app_meta ORDER BY key")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Deliver a revision only after the writer publishes the delete's immediate edge.
fn commit(t: &mut Terminal, rec_id: i64) {
    t.backend.update(&mut t.cx, |b, cx| {
        let handle = b.reports.as_ref().unwrap();
        handle.tx.send(DbMsg::Delete {
            core_uid: 2,
            rec_id,
        });
        assert!(handle.tx.flush(Duration::from_secs(5)));
        // Flush can share the delete's batch and acknowledge before generation publication.
        // A second fence necessarily runs in a later batch, after that publication.
        assert!(handle.tx.flush(Duration::from_secs(5)));
        assert!(
            handle
                .immediate_commit_dirty
                .swap(false, std::sync::atomic::Ordering::AcqRel)
        );
        b.report_revision.update(cx, |_, c| c.notify());
    });
    t.settle();
}

/// A commit partway through the throttle waits only the remaining time. Close cancels the next wake.
#[test]
fn report_publishes_rows_and_cancels_the_next_wake_on_close() {
    run(
        concat!(
            module_path!(),
            "::report_publishes_rows_and_cancels_the_next_wake_on_close"
        ),
        |t, slot| {
            let handle = reports();
            t.backend.update(&mut t.cx, |b, _| b.reports = Some(handle));
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let saved = metadata();
            let initial = ReportPanel::timer_wakes();
            let mut d = draft(&["Report"]);
            set(&mut d, K::Report, 1);
            let p = mount(t, &d);
            let panel = p
                .view("Report")
                .unwrap()
                .downcast::<ReportPanel>()
                .ok()
                .unwrap();
            paint(t, &slot, p.view("Report"));
            let publication = |t: &Terminal| panel.read_with(&t.cx, |v, _| v.preview_publication());
            assert_eq!(publication(t), (2, false));
            t.cx.executor().advance_clock(Duration::from_secs(3));
            commit(t, 1);
            assert_eq!(publication(t), (2, true));
            t.cx.executor().advance_clock(Duration::from_secs(3));
            t.settle();
            assert_eq!(ReportPanel::timer_wakes(), initial + 1);
            assert_eq!(publication(t), (1, false));
            commit(t, 2);
            assert_eq!(publication(t), (1, true));
            let weak = panel.downgrade();
            paint(t, &slot, None);
            drop((panel, p));
            t.settle();
            assert!(weak.upgrade().is_none());
            t.cx.executor().advance_clock(Duration::from_secs(6));
            t.settle();
            assert_eq!(ReportPanel::timer_wakes(), initial + 1);
            assert_eq!(metadata(), saved);
            unchanged_stores(t, &before, "report publication and close");
        },
    );
}
