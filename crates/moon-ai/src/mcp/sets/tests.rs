use super::*;
use crate::mcp::auth;
use crate::mcp::local_fixture::read_binding;

/// What the schema of a tool says of some arguments.
fn admits(name: &str, args: &Value) -> bool {
    let core = json!({"type":"string","pattern":"^[1-9][0-9]{0,19}$"});
    let offset = json!({"type":"integer","minimum":0});
    let (_, _, properties, required, _) = (schemas(&core, &offset).into_iter())
        .find(|(tool, ..)| *tool == name)
        .unwrap();
    let schema = json!({"type":"object","properties":properties,"required":required,
        "additionalProperties":false});
    (jsonschema::validator_for(&schema).unwrap()).is_valid(args)
}

/// The schema and the reader are written apart: a field one of them lacks, or a window spelt
/// otherwise, refuses what the description promises.
#[test]
fn what_the_schemas_admit_the_readers_read() {
    let by = json!({"shot":{"down":{"from":1.5},"up":{"from":1.5,"to":9},"within_s":2},
        "range":{"moved":{"from":3},"over":"Min15"},
        "turnover":{"traded":{"from":2e5},"over":"Day1"},"burst":5.5,
        "before_min":10,"after_min":30,"shortest_min":0});
    let of = json!([{"exchange":"4:00000000","market":"ABCUSDT","from_ms":1,"to_ms":2}]);
    let cut = json!({"set":3,"conditions":by,"save_as":"kept","drop_rest":true});
    assert!(admits(CUT, &cut));
    serde_json::from_value::<CutAsk>(cut).unwrap();
    let rule = json!({"exchanges":["4:00000000"],"kinds":[7],"coin":"BTC","whole":true,
        "off":[{"exchange":"4:00000000","market":"ABCUSDT"}]});
    for edit in [
        json!({"op":"create","name":"mine","stretches":of}),
        json!({"op":"change_rule","set":3,"rule":rule}),
    ] {
        assert!(admits(EDIT, &edit));
        serde_json::from_value::<EditAsk>(edit).unwrap();
    }
    let import = json!({"files":["D:/tapes/a.bin"],"name":"mine","exchange":"4:00000000",
        "clock_minutes":-180,"answers":[{"item":2,"clock_minutes":60}]});
    assert!(admits(IMPORT, &import));
    serde_json::from_value::<ImportAsk>(import).unwrap();
    let load = json!({"op":"start","core":"5","markets":["ABCUSDT"],"from_ms":1,"to_ms":2,
        "conditions":by,"name":"mine"});
    assert!(admits(DOWNLOAD, &load));
    serde_json::from_value::<DownloadAsk>(load).unwrap();
    let half = json!({"op":"change_rule","set":3,"rule":{"off":[{"market":"ABCUSDT"}]}});
    assert!(!admits(EDIT, &half));
}

/// Opening a share would sign the user in on another computer with nothing but a path in a tool call.
#[cfg(windows)]
#[test]
fn files_are_read_from_own_disks_alone() {
    for path in [r"D:\tapes\a.bin", "D:/tapes/a.ZIP", r"\\?\D:\tapes\a.bin"] {
        assert!(import::local_file(path).is_ok(), "{path}");
    }
    for path in [
        r"\\host\share\a.bin",
        "//host/share/a.bin",
        r"\\?\UNC\host\share\a.bin",
        r"\\.\pipe\a.bin",
        "a.bin",
        r"\tapes\a.bin",
        r"D:\tapes\a.txt",
        r"D:\tapes\a",
    ] {
        assert!(import::local_file(path).is_err(), "{path}");
    }
}

/// A host without the page does not offer its tools, and says where the sets are to whoever calls one
/// or names a set for a run ([`shelf`]).
#[test]
fn a_host_without_the_page_says_where_the_sets_are() {
    let (shared, _calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let refused = shelf(&shared).err().unwrap().to_string();
    assert!(refused.contains("MoonTerminal"), "{refused}");
    let offered = |has_sets| {
        crate::mcp::tools::visible_tools(has_sets, false)
            .filter(|tool| answers(&tool.name))
            .count()
    };
    assert_eq!((offered(false), offered(true)), (0, 5));
}

/// Two changes before the terminal looks are both told, and only once.
#[test]
fn changes_add_up_until_they_are_taken() {
    let shelf = Shelf::default();
    assert_eq!(shelf.take_change(), None);
    let tapes = SetsChange {
        sets: vec![1],
        tapes: true,
        ..SetsChange::default()
    };
    let clean = SetsChange {
        gone: vec![2],
        clean: true,
        ..SetsChange::default()
    };
    shelf.note(tapes);
    shelf.note(clean);
    let both = SetsChange {
        sets: vec![1],
        gone: vec![2],
        tapes: true,
        clean: true,
        cleaned: None,
    };
    assert_eq!(shelf.take_change(), Some(both));
    assert_eq!(shelf.take_change(), None);
}

/// From the moment a cleaning is asked for a set must not be deleted, for the tapes it stops
/// protecting would go: the terminal takes the wish up only later.
#[test]
fn a_cleaning_is_under_way_from_the_wish_to_its_end() {
    let shelf = Shelf::default();
    assert!(!shelf.is_cleaning());
    shelf.note(SetsChange {
        clean: true,
        ..SetsChange::default()
    });
    assert!(shelf.is_cleaning() && shelf.take_change().is_some());
    assert!(shelf.is_cleaning(), "taken up is not over");
    shelf.cleaned(Err(anyhow::anyhow!("a download filed tapes")));
    assert!(!shelf.is_cleaning());
    let told = shelf.last_cleaning().to_string();
    assert!(told.contains("a download filed tapes"), "{told}");
    // A second one asked for meanwhile is not over with the first.
    let wish = || SetsChange {
        clean: true,
        ..SetsChange::default()
    };
    shelf.note(wish());
    shelf.take_change();
    shelf.note(wish());
    shelf.take_change();
    shelf.cleaned(Err(anyhow::anyhow!("stopped")));
    assert!(shelf.is_cleaning());
    shelf.cleaned(Err(anyhow::anyhow!("stopped")));
    assert!(!shelf.is_cleaning());
}

/// Bounds the wrong way round keep nothing, and dropping "the rest" by them would drop everything.
#[test]
fn bounds_the_wrong_way_round_are_refused() {
    let by = |from: f64, to: f64| -> moon_core::market::cut::Conditions {
        serde_json::from_value(json!({"turnover":{"traded":{"from":from,"to":to}}})).unwrap()
    };
    assert!(cut::in_order(&by(1.0, 2.0)).is_ok() && cut::in_order(&by(2.0, 1.0)).is_err());
    let below = json!({"set":3,"conditions":{"shot":{"down":{"from":-1.5}}}});
    assert!(!admits(CUT, &below));
}

/// One piece of long work at a time, and the next may begin once it is over.
#[test]
fn long_work_takes_turns() {
    let (shared, _calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let who = Caller::Local(read_binding(7, 997));
    let (send, wait) = std::sync::mpsc::channel::<()>();
    let work = move |_: &SearchHandle| {
        let _ = wait.recv();
        Ok(json!({"state":"found"}))
    };
    let first = leave(&shared).unwrap();
    searches::start(&shared, &who, CUT, Vec::new(), first, work).unwrap();
    assert!(leave(&shared).is_err());
    drop(send);
    let begun = std::time::Instant::now();
    while leave(&shared).is_err() {
        assert!(begun.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
