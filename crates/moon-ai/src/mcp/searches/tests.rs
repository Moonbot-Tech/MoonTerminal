use std::sync::mpsc;

use super::*;
use crate::mcp::local_fixture::read_binding;

fn shared() -> Arc<Shared> {
    Shared::channel(String::new(), auth::Auth::inactive(), Default::default()).0
}

fn caller(uid: u32) -> Caller {
    Caller::Local(read_binding(7, uid))
}

/// Read a search until it is no longer in `state`.
fn after(shared: &Shared, who: &Caller, id: &Value, state: &str) -> Value {
    for _ in 0..500 {
        let told = call(shared, who, READ, &json!({"search":id})).unwrap();
        if told["state"] != state {
            return told;
        }
        std::thread::yield_now();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("still {state}")
}

/// Its caller reads it under way, stops it and reads what it kept; nobody else sees it at all, and
/// another waits its turn until it is over.
#[test]
fn a_search_is_followed_and_stopped_by_the_caller_that_began_it() {
    let (shared, who) = (shared(), caller(997));
    let leave = shared.searches.over_trades().unwrap();
    let begun = start(&shared, &who, "some_search", vec![7], leave, |handle| {
        while !handle.is_cancelled() {
            std::thread::yield_now();
        }
        Ok(json!({"state":"found","kept":handle.keeps()}))
    })
    .unwrap();
    assert_eq!(begun["state"], "searching");
    let id = &begun["search"];
    assert!(shared.searches.over_trades().is_err());
    let foreign = call(&shared, &caller(998), READ, &json!({"search":id}));
    assert!(foreign.unwrap_err().to_string().contains("no such search"));
    call(&shared, &who, STOP, &json!({"search":id})).unwrap();
    let over = after(&shared, &who, id, "stopping");
    assert_eq!(
        (&over["state"], &over["kept"]),
        (&json!("found"), &json!(true))
    );
    assert_eq!(over["tool"], "some_search");
}

/// A search that broke off must not read as one still going, nor keep the next from starting.
#[test]
fn a_search_that_panics_reads_as_failed() {
    let (shared, who) = (shared(), caller(997));
    let (send, wait) = mpsc::channel::<()>();
    let leave = shared.searches.over_trades().unwrap();
    let begun = start(&shared, &who, "some_search", vec![7], leave, move |_| {
        let _held = send;
        panic!("a defect of the search")
    })
    .unwrap();
    let _ = wait.recv();
    let over = after(&shared, &who, &begun["search"], "searching");
    assert_eq!(over["state"], "failed");
}

/// Four quick searches after a long one must not push it out: it holds its leave until it ends.
#[test]
fn a_search_under_way_is_never_let_go_of() {
    let (shared, who) = (shared(), caller(997));
    let begin = |search: fn(&SearchHandle) -> Result<Value>| {
        let leave = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
        let begun = start(&shared, &who, "some_search", vec![7], leave, search).unwrap();
        begun["search"].clone()
    };
    let long = begin(|handle| {
        while !handle.aborts_trim() {
            std::thread::yield_now();
        }
        Ok(json!({"state":"dropped"}))
    });
    let quick: Vec<_> = (0..KEPT + 2)
        .map(|_| {
            let id = begin(|_| Ok(json!({"state":"found"})));
            after(&shared, &who, &id, "searching");
            id
        })
        .collect();
    assert!(call(&shared, &who, READ, &json!({"search":quick[0]})).is_err());
    // The first stop lets it finish its answer, the second one does not.
    let stop = || call(&shared, &who, STOP, &json!({"search":long})).unwrap();
    assert_eq!(stop()["state"], "stopping");
    stop();
    assert_eq!(after(&shared, &who, &long, "stopping")["state"], "dropped");
}
