use super::*;

/// A strategies database with the two tables the placement queries read, in memory.
fn db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE strategies (
            core_uid INTEGER NOT NULL, strategy_id INTEGER NOT NULL,
            name TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL DEFAULT '',
            kind_ordinal INTEGER NOT NULL DEFAULT 0, folder_path TEXT NOT NULL DEFAULT '',
            is_short INTEGER NOT NULL DEFAULT 0, checked INTEGER NOT NULL DEFAULT 0, deleted INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (core_uid, strategy_id));
         CREATE TABLE strategy_versions (
            id INTEGER PRIMARY KEY, core_uid INTEGER NOT NULL, strategy_id INTEGER NOT NULL,
            valid_from INTEGER NOT NULL, valid_to INTEGER, change_kind TEXT NOT NULL DEFAULT '',
            raw_json TEXT NOT NULL DEFAULT '{}');",
    )
    .unwrap();
    conn
}

fn version(conn: &Connection, from: i64, to: Option<i64>) {
    conn.execute(
        "INSERT INTO strategy_versions (core_uid, strategy_id, valid_from, valid_to)
         VALUES (7, 42, ?1, ?2)",
        rusqlite::params![from, to],
    )
    .unwrap();
}

#[test]
fn instant_inside_a_closed_window_names_that_version() {
    let conn = db();
    version(&conn, 1_000, Some(2_000));
    version(&conn, 2_000, Some(3_000));
    version(&conn, 3_000, None);
    assert_eq!(
        version_at_on(&conn, 7, 42, 2_500),
        VersionAt::Known {
            valid_from: 2_000,
            current: false
        }
    );
}

/// The boundary belongs to the version that STARTS there, as the stats range join reads it
/// (`buydate >= from AND buydate < to`).
#[test]
fn instant_on_a_boundary_belongs_to_the_newer_version() {
    let conn = db();
    version(&conn, 1_000, Some(2_000));
    version(&conn, 2_000, None);
    assert_eq!(
        version_at_on(&conn, 7, 42, 2_000),
        VersionAt::Known {
            valid_from: 2_000,
            current: true
        }
    );
}

#[test]
fn instant_after_the_last_open_version_is_current() {
    let conn = db();
    version(&conn, 1_000, Some(2_000));
    version(&conn, 2_000, None);
    assert_eq!(
        version_at_on(&conn, 7, 42, 9_999),
        VersionAt::Known {
            valid_from: 2_000,
            current: true
        }
    );
}

/// A deleted strategy closes its last version; a trade that entered before the deletion still
/// belongs to that version, not to "unknown".
#[test]
fn instant_after_a_closed_final_version_still_names_it() {
    let conn = db();
    version(&conn, 1_000, Some(2_000));
    assert_eq!(
        version_at_on(&conn, 7, 42, 5_000),
        VersionAt::Known {
            valid_from: 1_000,
            current: false
        }
    );
}

#[test]
fn instant_before_the_first_snapshot_is_before_history() {
    let conn = db();
    version(&conn, 1_000, None);
    assert_eq!(version_at_on(&conn, 7, 42, 999), VersionAt::BeforeHistory);
}

#[test]
fn a_strategy_without_versions_has_no_history() {
    let conn = db();
    version(&conn, 1_000, None); // Another strategy's version must not leak in.
    assert_eq!(version_at_on(&conn, 7, 43, 5_000), VersionAt::NoHistory);
    assert_eq!(version_at_on(&conn, 8, 42, 5_000), VersionAt::NoHistory);
}

#[test]
fn head_status_reports_the_deleted_flag() {
    let conn = db();
    conn.execute(
        "INSERT INTO strategies (core_uid, strategy_id, name, kind, deleted)
         VALUES (7, 42, 'Hook', 'Hook', 1), (7, 43, 'Live', 'Drop', 0)",
        [],
    )
    .unwrap();
    let gone = head_status_on(&conn, 7, 42).unwrap();
    assert!(gone.deleted);
    assert_eq!(gone.head.name, "Hook");
    let live = head_status_on(&conn, 7, 43).unwrap();
    assert!(!live.deleted);
    assert_eq!(head_status_on(&conn, 7, 44), None);
}

/// A strategy first saved by a build that had no name for its kind keeps `?` in the store, and a
/// deleted one is never written again; read as stored it would be `?` in the tree for good.
#[test]
fn a_head_saved_without_a_kind_name_is_named_from_its_ordinal() {
    let conn = db();
    for (id, kind, ordinal) in [(1, "?", 24), (2, "?", 250), (3, "Spread", 18)] {
        conn.execute(
            "INSERT INTO strategies (core_uid, strategy_id, kind, kind_ordinal, deleted)
             VALUES (7, ?1, ?2, ?3, 1)",
            rusqlite::params![id, kind, ordinal],
        )
        .unwrap();
    }
    let kind = |id| head_status_on(&conn, 7, id).unwrap().head.kind;
    assert_eq!(kind(1), "MiniSpread");
    assert_eq!(kind(2), "?", "a kind this build does not know either");
    assert_eq!(kind(3), "Spread");
}

/// What the core holds now is listed whether it traded or not, each under its current version; what
/// it deleted is not, nor is another core's.
#[test]
fn the_live_strategies_come_with_their_current_version() {
    let conn = db();
    conn.execute_batch(
        r#"INSERT INTO strategies (core_uid, strategy_id, name, kind, kind_ordinal, checked, deleted)
           VALUES (7, 1, 'Shot', 'Head', 6, 1, 0), (7, 2, 'Bare', '?', 18, 0, 0),
                  (7, 3, 'Gone', '', 6, 1, 1), (8, 4, 'Else', '', 6, 1, 0);
           INSERT INTO strategy_versions (core_uid, strategy_id, valid_from, valid_to, raw_json)
           VALUES (7, 1, 10, 20, '{"SignalType":"Old","CoinsWhiteList":"ETH"}'),
                  (7, 1, 20, NULL, '{"SignalType":"MoonShot","LastEditDate":"2026-12-29 10:00",
                                     "CoinsBlackList":"BTC, ETH"}');"#,
    )
    .unwrap();
    let mut all = live_strategies_on(&conn, &[7, 9]).unwrap();
    all.sort_by_key(|of| of.head.strategy_id);
    let said: Vec<_> = (all.iter())
        .map(|of| {
            (
                of.head.name.as_str(),
                of.head.kind.as_str(),
                of.checked,
                of.last_edit.as_str(),
                (of.blacklist, of.whitelist),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            ("Shot", "MoonShot", true, "2026-12-29 10:00", (2, 0)),
            ("Bare", "Spread", false, "", (0, 0)),
        ]
    );
}
