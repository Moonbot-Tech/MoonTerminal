use moon_market_record::cut::Bounds;

use super::super::backtest_sets::{open_at, set_deleted_on};
use super::*;

/// Two processes, one after the other.
const NOW: i64 = 1;
const LATER: i64 = 2;

fn order(from: Option<f64>) -> Order {
    let mut conditions = Conditions::default();
    conditions.shot.down = from.map(Bounds::at_least).unwrap_or_default();
    Order {
        exchange: "4:00000000".into(),
        from_ms: 100,
        to_ms: 199,
        conditions,
    }
}

fn database() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().expect("a directory");
    let conn = open_at(&dir.path().join("sets.sqlite")).expect("a database");
    (dir, conn)
}

fn start(conn: &mut Connection, name: &str) -> (i64, i64) {
    let markets = ["ACE".to_string(), "BTC".to_string()];
    create_on(conn, NOW, name, &order(Some(1.5)), &markets).expect("a job")
}

fn states(conn: &Connection, runner: i64) -> Vec<(i64, State)> {
    let jobs = jobs_on(conn, runner).expect("the jobs");
    jobs.iter().map(|job| (job.id, job.state)).collect()
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).expect("a count")
}

/// A job comes back as it was given, its collection remembers the conditions, and one without
/// conditions leaves none to remember.
#[test]
fn a_job_and_its_collection_are_made_together() {
    let (_dir, mut conn) = database();
    let (set, id) = start(&mut conn, "shots");
    let jobs = jobs_on(&conn, NOW).unwrap();
    assert_eq!(
        (jobs[0].id, jobs[0].set, jobs[0].state),
        (id, set, State::Running)
    );
    assert_eq!(jobs[0].order, order(Some(1.5)));
    let names: Vec<&str> = jobs[0].markets.iter().map(|of| &*of.market).collect();
    assert_eq!(names, ["ACE", "BTC"]);
    let cuts = "SELECT COUNT(*) FROM cuts";
    assert_eq!(count(&conn, cuts), 1);
    create_on(&mut conn, NOW, "all", &order(None), &[]).unwrap();
    assert_eq!(count(&conn, cuts), 1);
    let all = jobs_on(&conn, NOW).unwrap().remove(1);
    assert_eq!(all.order.conditions, Conditions::default());
}

/// What was running when its terminal ended waits to be told to go on, and then goes last.
///
/// Mutation: store the state alone, and a start downloads by itself, or shows a download nobody
/// runs.
#[test]
fn after_a_restart_a_running_job_is_paused() {
    use State::{Done, Paused, Running, Stopped};
    let (_dir, mut conn) = database();
    let (first, second) = (start(&mut conn, "a").1, start(&mut conn, "b").1);
    assert_eq!(states(&conn, NOW), [(first, Running), (second, Running)]);
    assert_eq!(states(&conn, LATER), [(first, Paused), (second, Paused)]);
    assert!(set_state_on(&mut conn, LATER, first, Running).unwrap());
    assert_eq!(states(&conn, LATER), [(second, Paused), (first, Running)]);
    // Told so again, it keeps its place.
    assert!(set_state_on(&mut conn, LATER, second, Running).unwrap());
    assert!(set_state_on(&mut conn, LATER, first, Running).unwrap());
    assert_eq!(states(&conn, LATER)[0], (first, Running));
    for state in [Stopped, Done] {
        assert!(set_state_on(&mut conn, LATER, first, state).unwrap());
        assert_eq!(states(&conn, NOW)[0], (first, state));
    }
}

/// What is read of a market adds up, its stretches go into the collection with it, and going on
/// asks again for what failed.
///
/// Mutation: take a market for read before its stretches are the collection's, or keep a failure
/// that is being tried again.
#[test]
fn what_is_filed_is_read_and_held() {
    let (_dir, mut conn) = database();
    let (_, id) = start(&mut conn, "shots");
    let why = "UPDATE download_markets SET failed = 'HTTP 404'";
    conn.execute(why, []).unwrap();
    let kept = [(110, 120), (115, 130)];
    let added = filed_on(&mut conn, id, "ACE", (100, 149), &kept).unwrap();
    let added = added.map(|added| (added.coins, added.stretches));
    assert_eq!(added, Some((1, 2)));
    let of = |conn: &Connection, at: usize| {
        let job = jobs_on(conn, NOW).unwrap().remove(0);
        let market = &job.markets[at];
        let spans = market.read.spans().to_vec();
        (spans, job.is_read(market), market.failed.is_some())
    };
    assert_eq!(of(&conn, 0), (vec![(100, 149)], false, false));
    filed_on(&mut conn, id, "ACE", (150, 199), &[]).unwrap();
    assert_eq!(of(&conn, 0), (vec![(100, 199)], true, false));
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM stretches"), 1);
    assert_eq!(of(&conn, 1), (vec![], false, true));
    set_state_on(&mut conn, NOW, id, State::Paused).unwrap();
    assert!(of(&conn, 1).2);
    set_state_on(&mut conn, NOW, id, State::Running).unwrap();
    assert!(!of(&conn, 1).2);
    let unknown = filed_on(&mut conn, id, "SOL", (100, 199), &[]).unwrap();
    assert_eq!(unknown, None);
}

/// A hidden collection takes nothing in, and its job is paused when it comes back; a deleted one
/// takes its job along.
///
/// Mutation: leave the job running, and prints go on being filed that nothing protects.
#[test]
fn a_job_shares_the_lot_of_its_collection() {
    let (_dir, mut conn) = database();
    let (set, id) = start(&mut conn, "shots");
    let (_, other) = start(&mut conn, "others");
    set_deleted_on(&mut conn, set, true).unwrap();
    assert_eq!(states(&conn, NOW), [(other, State::Running)]);
    let into_hidden = filed_on(&mut conn, id, "ACE", (100, 199), &[(1, 2)]).unwrap();
    assert_eq!(into_hidden, None);
    assert!(!set_state_on(&mut conn, NOW, id, State::Running).unwrap());
    set_deleted_on(&mut conn, set, false).unwrap();
    assert_eq!(states(&conn, NOW)[0], (id, State::Paused));
    conn.execute("DELETE FROM sets WHERE id = ?1", [set])
        .unwrap();
    assert_eq!(states(&conn, NOW), [(other, State::Running)]);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM download_markets"), 2);
}

/// A file no newer build has written to has no jobs.
#[test]
fn a_file_of_the_first_version_has_no_jobs() {
    let (_dir, conn) = database();
    conn.execute_batch("DROP TABLE download_markets; DROP TABLE downloads")
        .unwrap();
    assert!(jobs_on(&conn, NOW).unwrap().is_empty());
}
