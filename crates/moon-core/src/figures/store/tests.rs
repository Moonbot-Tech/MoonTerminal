use super::*;
use crate::figures::tools::{Channel, HLine};
use crate::figures::{DrawStyle, FigNode, FigureKind};

/// A `figures.json` written by the build that predates the tool modules: a bare array, figures as
/// externally-tagged struct variants, and no `shared` field.
const V1_FILE: &str = r#"[
  {
    "core": 1,
    "market": "BTCUSDT",
    "figures": [
      {"id":3,"kind":{"HLine":{"price":100.5}},"color":[64,196,255,255],"thickness":1.0,
       "line_kind":"Dash","created_ms":1700000000000,"alert":false,"strategy_id":0},
      {"id":4,"kind":{"Segment":{"a":{"time_ms":1.0,"price":2.0},"b":{"time_ms":3.0,"price":4.0}}},
       "color":[1,2,3,255],"thickness":2.0,"line_kind":"Solid","created_ms":1,"alert":true,
       "strategy_id":7},
      {"id":5,"kind":{"Triangle":{"a":{"time_ms":1.0,"price":2.0},"b":{"time_ms":3.0,"price":4.0},
       "c":{"time_ms":5.0,"price":6.0}}},"color":[1,2,3,255],"thickness":1.0,"line_kind":"Dot",
       "created_ms":1,"alert":false,"strategy_id":0},
      {"id":6,"kind":{"Channel":{"price1":10.0,"price2":20.0}},"color":[1,2,3,255],
       "thickness":1.0,"line_kind":"Dash","created_ms":1,"alert":false,"strategy_id":0}
    ]
  }
]"#;

/// A file holding a figure only a NEWER build understands, next to one this build reads.
const UNKNOWN_FILE: &str = r#"[{"core":1,"market":"BTCUSDT","figures":[
    {"id":1,"kind":{"Pitchfork":{"a":{"time_ms":1.0,"price":2.0}}},"color":[1,2,3,4],
     "thickness":1.0,"created_ms":1,"alert":false},
    {"id":2,"kind":{"HLine":{"price":7.0}},"color":[1,2,3,4],"thickness":1.0,
     "created_ms":1,"alert":false}
]}]"#;

fn fig(kind: FigureKind) -> Figure {
    Figure::new(kind, DrawStyle::default(), 0.0)
}

fn hline(price: f64) -> Figure {
    fig(FigureKind::HLine(HLine { price }))
}

#[test]
fn a_v1_file_still_loads_with_every_figure_type() {
    let store = FigureStore::from_json(V1_FILE);
    let figs = store.figures(1, "BTCUSDT");
    assert_eq!(figs.len(), 4, "one arm of the union stopped parsing");
    assert_eq!(figs[0].kind, FigureKind::HLine(HLine { price: 100.5 }));
    assert_eq!(figs[1].strategy_id, 7);
    assert!(
        figs[2..].iter().all(|f| !f.shared),
        "shared defaults to off"
    );
    assert!(figs.iter().all(|f| !f.from_server));
}

#[test]
fn a_ratio_scale_survives_a_save_and_load() {
    // The tool is local-only (the core has no blob payload for it), so the file is the ONLY place
    // it lives: a serialization that does not round-trip loses the drawing outright.
    use crate::figures::tools::FibRetracement;
    let mut store = FigureStore::default();
    let drawn = FibRetracement {
        a: FigNode::new(1_700_000_000_000.0, 63_713.5),
        b: FigNode::new(1_700_000_600_000.0, 61_240.25),
        // NOT the serde default: a field that only ever round-trips its default value is a field
        // whose serialization nobody tested. Levels 1 and 4 switched off.
        hidden_levels: 0b1_0010,
    };
    let id = store.add(1, "BTCUSDT", fig(FigureKind::FibRetracement(drawn)));
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    let back = FigureStore::from_json(&json);
    assert_eq!(
        back.get(1, "BTCUSDT", id).map(|f| f.kind.clone()),
        Some(FigureKind::FibRetracement(drawn)),
        "the scale came back a different figure: {json}"
    );
    // And an OLD file, written before levels could be switched off, must load with the whole
    // scale rather than with some levels silently missing.
    let older = json.replace(",\"hidden_levels\":18", "");
    assert!(
        !older.contains("hidden_levels"),
        "the field was not dropped: {older}"
    );
    let back = FigureStore::from_json(&older);
    assert_eq!(
        back.get(1, "BTCUSDT", id).map(|f| f.kind.clone()),
        Some(FigureKind::FibRetracement(FibRetracement {
            hidden_levels: 0,
            ..drawn
        })),
        "an older file did not load with every level shown: {older}"
    );
}

#[test]
fn a_fill_survives_a_save_and_load() {
    let mut store = FigureStore::default();
    let mut f = hline(10.0);
    f.fill = [9, 8, 7, 123];
    let id = store.add(1, "BTCUSDT", f);
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    let back = FigureStore::from_json(&json);
    assert_eq!(
        back.get(1, "BTCUSDT", id).map(|f| f.fill),
        Some([9, 8, 7, 123]),
        "the chosen fill did not come back: {json}"
    );
}

#[test]
fn a_figure_saved_before_fills_existed_keeps_its_look() {
    // Painting one on would be a one-way rewrite of a file the user cannot edit back.
    let store = FigureStore::from_json(V1_FILE);
    for f in store.figures(1, "BTCUSDT") {
        assert_eq!(
            f.fill[3], 0,
            "an old figure was given a fill nobody can remove"
        );
    }
}

#[test]
fn ids_continue_after_a_load_instead_of_colliding() {
    let mut store = FigureStore::from_json(V1_FILE);
    let id = store.add(1, "BTCUSDT", hline(1.0));
    assert!(id > 6, "a new figure reused a loaded id ({id})");
}

#[test]
fn a_broken_file_loads_as_empty_rather_than_failing() {
    assert!(
        FigureStore::from_json("{not json")
            .figures(1, "X")
            .is_empty()
    );
    assert!(FigureStore::from_json("").figures(1, "X").is_empty());
}

#[test]
fn the_saved_form_round_trips_and_stays_readable_by_the_shipped_build() {
    let mut store = FigureStore::default();
    store.add(1, "BTCUSDT", hline(10.0));
    store.add(
        2,
        "ETHUSDT",
        fig(FigureKind::Channel(Channel {
            price1: 1.0,
            price2: 2.0,
        })),
    );
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    // A flat array, exactly as every shipped build parses it. An object wrapper here would make
    // this file load as "empty" on a downgrade, and the next save would erase the drawings.
    assert!(json.starts_with('['), "not an array: {json}");

    let back = FigureStore::from_json(&json);
    assert_eq!(back.figures(1, "BTCUSDT").len(), 1);
    assert_eq!(back.figures(2, "ETHUSDT").len(), 1);
}

#[test]
fn a_figure_only_a_newer_build_understands_costs_only_itself_and_survives_a_save() {
    let store = FigureStore::from_json(UNKNOWN_FILE);
    let figs = store.figures(1, "BTCUSDT");
    assert_eq!(figs.len(), 1, "the readable figure must survive the load");
    assert_eq!(figs[0].id, 2);

    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    assert!(
        json.contains("Pitchfork"),
        "the unreadable figure was destroyed by the save: {json}"
    );
    // And it is still there after a second round trip, not just the first.
    let again = FigureStore::from_json(&json);
    let json2 =
        serde_json::to_string(&again.snapshot().to_persist()).expect("store must serialize");
    assert!(json2.contains("Pitchfork"));
    assert!(json2.contains("HLine"));
}

#[test]
fn a_new_figure_never_takes_the_id_of_a_retained_unreadable_one() {
    // The figure only a newer build can read has id 9 and the readable one id 2; a new figure
    // must clear BOTH, or the file would hold two figures with one id for the build that reads
    // both of them.
    let file = r#"[{"core":1,"market":"BTCUSDT","figures":[
        {"id":9,"kind":{"Pitchfork":{"a":{"time_ms":1.0,"price":2.0}}},"color":[1,2,3,4],
         "thickness":1.0,"created_ms":1,"alert":false},
        {"id":2,"kind":{"HLine":{"price":7.0}},"color":[1,2,3,4],"thickness":1.0,
         "created_ms":1,"alert":false}
    ]}]"#;
    let mut store = FigureStore::from_json(file);
    assert!(
        store.add(1, "BTCUSDT", hline(1.0)) > 9,
        "a new figure landed on the id of a figure only a newer build can read"
    );
}

#[test]
fn an_entry_whose_figures_are_all_unreadable_still_pins_the_core_uid_floor() {
    let file = r#"[{"core":9,"market":"BTCUSDT","figures":[
        {"id":1,"kind":{"Pitchfork":{"a":{"time_ms":1.0,"price":2.0}}},"color":[1,2,3,4],
         "thickness":1.0,"created_ms":1,"alert":false}
    ]}]"#;
    let mut store = FigureStore::from_json(file);
    assert_eq!(store.max_core_uid(), Some(9));
    // A server sync drops entries left empty by the skipped figures; the floor must survive it,
    // or a deleted core's uid could be reissued while its drawing is still in the file.
    store.apply_alert(9, ChartAlertUpdate::Reset);
    assert_eq!(
        store.max_core_uid(),
        Some(9),
        "the uid floor dropped below a core that still owns a drawing"
    );
}

#[test]
fn a_file_claiming_both_alert_and_shared_loses_the_sharing() {
    let file = r#"[{"core":1,"market":"BTCUSDT","figures":[
        {"id":1,"kind":{"HLine":{"price":7.0}},"color":[1,2,3,4],"thickness":1.0,
         "created_ms":1,"alert":true,"shared":true}
    ]}]"#;
    let store = FigureStore::from_json(file);
    let f = &store.figures(1, "BTCUSDT")[0];
    assert!(f.alert);
    assert!(
        !f.shared,
        "an alert belongs to one core, so it cannot be shared"
    );
}

#[test]
fn server_figures_are_not_persisted() {
    let mut store = FigureStore::default();
    let mut remote = hline(5.0);
    remote.id = 42;
    remote.from_server = true;
    store
        .by_key
        .insert((1, "BTCUSDT".to_string()), vec![remote, hline(6.0)]);
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    assert!(
        !json.contains("42"),
        "a server alert reached the file: {json}"
    );
}

/// The worker owns the old local drawing while live edits and server alerts continue independently.
#[test]
fn persistence_snapshot_retains_unknown_figures_and_is_independent_of_later_edits() {
    let mut store = FigureStore::from_json(UNKNOWN_FILE);
    let snapshot = store.snapshot();
    store.remove(1, "BTCUSDT", 2);
    let mut remote = hline(999.0);
    remote.from_server = true;
    store
        .by_key
        .entry((1, "BTCUSDT".into()))
        .or_default()
        .push(remote);
    let saved = std::thread::spawn(move || serde_json::to_string(&snapshot.to_persist()).unwrap())
        .join()
        .unwrap();
    let restored = FigureStore::from_json(&saved);
    assert_eq!(restored.figures(1, "BTCUSDT").len(), 1);
    assert_eq!(restored.figures(1, "BTCUSDT")[0].id, 2);
    assert!(saved.contains("Pitchfork"));
    let current = serde_json::to_string(&store.snapshot().to_persist()).unwrap();
    assert!(!current.contains("HLine"));
    assert!(current.contains("Pitchfork"));
}

#[test]
fn a_shared_figure_is_visible_from_every_core_and_counted_once() {
    let mut store = FigureStore::default();
    let id = store.add(1, "BTCUSDT", hline(10.0));
    store.add(1, "BTCUSDT", hline(11.0));
    assert_eq!(store.visible(2, "BTCUSDT").count(), 0);

    assert!(store.set_shared(1, "BTCUSDT", id, true));
    assert_eq!(store.visible(2, "BTCUSDT").count(), 1, "shared to core 2");
    assert_eq!(
        store.visible(1, "BTCUSDT").count(),
        2,
        "the owner still sees its own two figures, not three"
    );
    assert_eq!(
        store.visible(2, "ETHUSDT").count(),
        0,
        "sharing spans cores, not markets"
    );
}

#[test]
fn a_shared_figure_is_edited_and_removed_in_its_owners_set() {
    let mut store = FigureStore::default();
    let id = store.add(1, "BTCUSDT", hline(10.0));
    store.set_shared(1, "BTCUSDT", id, true);

    assert!(store.get(2, "BTCUSDT", id).is_some(), "found from core 2");
    assert!(store.edit(2, "BTCUSDT", id, |f| {
        f.kind = FigureKind::HLine(HLine { price: 99.0 });
        true
    }));
    assert_eq!(
        store.get(1, "BTCUSDT", id).map(|f| f.kind.anchor_price()),
        Some(99.0),
        "the edit must land on the original"
    );

    assert!(store.remove(2, "BTCUSDT", id).is_some());
    assert!(store.get(1, "BTCUSDT", id).is_none());
}

#[test]
fn an_armed_or_server_figure_refuses_to_be_shared() {
    let mut store = FigureStore::default();
    let armed = store.add(1, "BTCUSDT", hline(10.0));
    store.edit(1, "BTCUSDT", armed, |f| {
        f.alert = true;
        true
    });
    assert!(!store.set_shared(1, "BTCUSDT", armed, true));
    assert!(!store.get(1, "BTCUSDT", armed).expect("figure").shared);

    let mut remote = hline(5.0);
    remote.id = 77;
    remote.from_server = true;
    store
        .by_key
        .insert((3, "SOLUSDT".to_string()), vec![remote]);
    assert!(!store.set_shared(3, "SOLUSDT", 77, true));
}

#[test]
fn sharing_survives_a_save_and_load() {
    let mut store = FigureStore::default();
    let id = store.add(1, "BTCUSDT", hline(10.0));
    store.set_shared(1, "BTCUSDT", id, true);
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("store must serialize");
    let back = FigureStore::from_json(&json);
    assert!(back.get(1, "BTCUSDT", id).expect("figure").shared);
    assert_eq!(back.visible(2, "BTCUSDT").count(), 1);
}

#[test]
fn a_store_change_bumps_the_revision_that_gates_redraws() {
    let mut store = FigureStore::default();
    let rev0 = store.rev();
    let id = store.add(1, "BTCUSDT", hline(10.0));
    assert_ne!(store.rev(), rev0);
    let rev1 = store.rev();
    assert!(!store.edit(1, "BTCUSDT", id, |_| false));
    assert_eq!(store.rev(), rev1, "a no-op edit must not force a rebuild");
}

fn upsert(market: &str, uid: u64, f: &Figure) -> ChartAlertUpdate {
    let blob = crate::alert_blob::encode(
        &f.kind,
        f.color,
        f.thickness,
        f.line_kind,
        f.created_ms,
        f.strategy_id,
        uid,
    )
    .unwrap();
    ChartAlertUpdate::Upserted(crate::feed::ChartAlertRow {
        market: market.into(),
        obj_uid: uid,
        blob,
    })
}

fn deleted(market: &str, obj_uid: u64) -> ChartAlertUpdate {
    ChartAlertUpdate::Deleted {
        market: market.into(),
        obj_uid,
    }
}

#[test]
fn an_empty_snapshot_or_just_the_first_part_never_disarms_the_rest() {
    let mut store = FigureStore::from_json(V1_FILE);
    let market = "BTCUSDT";
    let mut lines = store.figures(1, market)[..3].to_vec();
    for line in &lines {
        store.edit(1, market, line.id, |f| {
            f.alert = true;
            true
        });
    }
    store.apply_alert(1, ChartAlertUpdate::Reset);
    assert!(store.figures(1, market)[..3].iter().all(|f| f.alert));
    assert!(!store.figures(1, market)[0].can_move_alert());
    lines[0].created_ms += 0.125;
    for (i, line) in lines.iter().enumerate() {
        store.apply_alert(1, upsert(market, line.id, line));
        for (j, f) in store.figures(1, market)[..3].iter().enumerate() {
            assert!(f.alert);
            assert_eq!(f.alert_state == AlertState::Confirmed, j <= i);
        }
    }
    store.apply_alert(1, deleted("ETHUSDT", 4));
    store.apply_alert(2, deleted(market, 4));
    assert!(store.get(1, market, 4).unwrap().alert);
    store.apply_alert(1, deleted(market, 4));
    assert!(!store.get(1, market, 4).unwrap().has_alert());
    assert!(store.dirty);
}

#[test]
fn a_same_id_from_another_terminal_never_takes_an_open_menus_handle() {
    let market = "BTCUSDT";
    let mut store = FigureStore::from_json(V1_FILE);
    let mut other = store.get(1, market, 4).unwrap().clone();
    other.created_ms += 500.0;
    other.strategy_id = 99;
    store.apply_alert(1, upsert(market, 4, &other));
    let local = store.get(1, market, 4).unwrap();
    assert!(!local.has_alert() && !local.from_server);
    assert_ne!(local.obj_uid(), 4);
    assert_eq!(local.strategy_id, 7);
    let saved =
        FigureStore::from_json(&serde_json::to_string(&store.snapshot().to_persist()).unwrap());
    assert_eq!(saved.get(1, market, 4).unwrap().obj_uid(), local.obj_uid());
    assert_eq!(store.last_local(1, market), Some(6));
    assert!(!store.remove(1, market, 4).unwrap().has_alert());
    let foreign = store.figures(1, market).last().unwrap();
    assert!(foreign.from_server && foreign.alert);
    assert_eq!((foreign.obj_uid(), foreign.strategy_id), (4, 99));
    let remote_id = foreign.id;
    store.apply_alert(1, upsert(market, 4, &other));
    assert!(store.get(1, market, remote_id).unwrap().from_server);
    store.apply_alert(1, deleted(market, 4));
    assert!(store.get(1, market, remote_id).is_none());

    let mut another = hline(200.0);
    another.created_ms = store.get(1, market, 5).unwrap().created_ms;
    store.apply_alert(1, upsert(market, 5, &another));
    assert_ne!(store.get(1, market, 5).unwrap().obj_uid(), 5);
}

#[test]
fn a_late_strategy_echo_cannot_reverse_an_explicit_unlink() {
    let market = "BTCUSDT";
    let mut store = FigureStore::from_json(V1_FILE);
    let mut echo = store.get(1, market, 4).unwrap().clone();
    echo.strategy_id = 42;
    for uid in [4, 200] {
        store.apply_alert(1, upsert(market, uid, &echo));
        let id = store
            .figures(1, market)
            .iter()
            .find(|f| f.obj_uid() == uid)
            .unwrap()
            .id;
        store.edit(1, market, id, |f| {
            f.alert_state = AlertState::Sent;
            f.strategy_id = 0;
            true
        });
        store.apply_alert(1, upsert(market, uid, &echo));
        let f = store.get(1, market, id).unwrap();
        assert_eq!((f.strategy_id, f.alert_state), (0, AlertState::Sent));
        let unlinked = upsert(market, uid, f);
        store.apply_alert(1, unlinked);
        assert_eq!(
            store.get(1, market, id).unwrap().alert_state,
            AlertState::Confirmed
        );
        store.apply_alert(1, upsert(market, uid, &echo));
        assert_eq!(store.get(1, market, id).unwrap().strategy_id, 42);
    }
}

#[test]
fn a_local_off_request_beats_an_old_echo_but_a_lost_check_is_recovered() {
    let market = "BTCUSDT";
    let mut store = FigureStore::from_json(V1_FILE);
    let mut echo = store.get(1, market, 3).unwrap().clone();
    assert_ne!(echo.arm_uid(), 3);
    echo.strategy_id = 42;
    echo.kind = hline(102.0).kind;
    store.apply_alert(1, upsert(market, 3, &echo));
    let local = store.get(1, market, 3).unwrap();
    assert!(local.can_move_alert());
    assert_eq!(local.alert_state, AlertState::DifferentGeometry);
    assert_eq!(local.strategy_id, 42);
    assert_eq!(local.kind.anchor_price(), 100.5);
    store.edit(1, market, 3, |f| {
        f.alert = false;
        true
    });
    store.apply_alert(1, upsert(market, 3, &echo));
    let local = store.get(1, market, 3).unwrap();
    assert!(!local.alert && local.has_alert());
    store.apply_alert(1, deleted(market, 3));
    assert!(!store.get(1, market, 3).unwrap().has_alert());
}

/// The last figure DRAWN is the highest local id, which is not the same as the last slot of the
/// vector once a core's own alerts have landed in it.
///
/// Reading `.last()` would delete a server alert drawn after the local ones.
#[test]
fn the_last_local_figure_is_the_newest_one_this_chart_drew() {
    let mut store = FigureStore::default();
    assert_eq!(
        store.last_local(1, "BTCUSDT"),
        None,
        "a chart that drew nothing has no last figure"
    );

    let first = store.add(1, "BTCUSDT", hline(100.0));
    let second = store.add(1, "BTCUSDT", hline(200.0));
    assert!(second > first);
    assert_eq!(store.last_local(1, "BTCUSDT"), Some(second));

    // A core's own alert lands in the same vector, after the locals and with a higher id.
    store.apply_alert(1, upsert("BTCUSDT", 9_000, &hline(300.0)));
    assert_eq!(
        store.last_local(1, "BTCUSDT"),
        Some(second),
        "a server-owned alert is not something this terminal drew"
    );

    // Another core's market is a different chart, not a fallback for this one.
    assert_eq!(store.last_local(2, "BTCUSDT"), None);
    assert_eq!(store.last_local(1, "ETHUSDT"), None);

    // Deleting walks backwards through the local figures and then stops.
    store.remove(1, "BTCUSDT", second);
    assert_eq!(store.last_local(1, "BTCUSDT"), Some(first));
    store.remove(1, "BTCUSDT", first);
    assert_eq!(
        store.last_local(1, "BTCUSDT"),
        None,
        "the chart's own figures are gone; the core's alert is not ours to delete"
    );
}

#[test]
fn only_the_reconnecting_cores_imports_are_removed() {
    let mut store = FigureStore::default();
    for core in [1, 2] {
        store.apply_alert(core, upsert("BTCUSDT", 42, &hline(100.0)));
    }
    store.apply_alert(2, ChartAlertUpdate::Reset);
    assert!(store.figures(1, "BTCUSDT")[0].alert);
    assert!(store.figures(2, "BTCUSDT").is_empty());
}

/// `owns` answers "this chart's list", which a Moonbot object is also in. Deleting one destroys the
/// core's own chart object for everyone, so the delete-side gesture asks `is_local` instead.
#[test]
fn a_server_figure_is_owned_but_not_local() {
    let mut store = FigureStore::default();
    let drawn = store.add(1, "BTCUSDT", hline(10.0));
    store.apply_alert(1, upsert("BTCUSDT", 4242, &hline(5.0)));
    let id = store.figures(1, "BTCUSDT").last().unwrap().id;
    assert!(
        store.owns(1, "BTCUSDT", id),
        "a core's own server alert is in its list"
    );
    assert!(
        !store.is_local(1, "BTCUSDT", id),
        "a Moonbot chart object is not this chart's drawing"
    );
    assert!(store.is_local(1, "BTCUSDT", drawn));
    // A market that HAS figures, none of them this one: the id has to be looked at, not merely the
    // key. Asking an empty market would pass whatever the predicate did.
    let elsewhere = store.add(1, "ETHUSDT", hline(1.0));
    assert!(store.is_local(1, "ETHUSDT", elsewhere));
    assert!(
        !store.is_local(1, "ETHUSDT", drawn),
        "the BTC drawing is not a figure of the ETH chart"
    );
}

/// A figure shared onto this market lives on the core that drew it: visible here, deletable there.
#[test]
fn a_shared_figure_is_not_local_to_the_core_it_is_shared_with() {
    let mut store = FigureStore::default();
    let id = store.add(1, "BTCUSDT", hline(10.0));
    assert!(store.set_shared(1, "BTCUSDT", id, true));

    assert!(store.visible(2, "BTCUSDT").any(|f| f.id == id));
    assert!(!store.is_local(2, "BTCUSDT", id));
    assert!(store.is_local(1, "BTCUSDT", id));
}

/// Adding the new variant must preserve old figures and persist the ray's only anchor and style.
#[test]
fn horizontal_ray_and_legacy_figures_survive_store_roundtrip() {
    use crate::figures::tools::HorizontalRay;
    let mut store = FigureStore::from_json(V1_FILE);
    let mut drawn = fig(FigureKind::HorizontalRay(HorizontalRay {
        origin: FigNode::new(1_700_000_123_456.0, 42.125),
    }));
    drawn.color = [21, 43, 65, 87];
    drawn.thickness = 3.5;
    drawn.line_kind = crate::figures::LineKind::DashDot;
    let id = store.add(1, "BTCUSDT", drawn.clone());
    let json = serde_json::to_string(&store.snapshot().to_persist()).expect("serialize figures");
    let back = FigureStore::from_json(&json);
    assert_eq!(back.figures(1, "BTCUSDT").len(), 5);
    assert_eq!(
        back.get(1, "BTCUSDT", 3).unwrap().kind,
        FigureKind::HLine(HLine { price: 100.5 })
    );
    let restored = back.get(1, "BTCUSDT", id).expect("ray survives reload");
    assert_eq!(restored.kind, drawn.kind);
    assert_eq!(restored.color, [21, 43, 65, 87]);
    assert_eq!(restored.thickness, 3.5);
    assert_eq!(restored.line_kind, crate::figures::LineKind::DashDot);
    let legacy_ray: FigureKind = serde_json::from_str(
        r#"{"Ray":{"a":{"time_ms":1.0,"price":2.0},"b":{"time_ms":3.0,"price":4.0}}}"#,
    )
    .expect("arbitrary ray keeps its original representation");
    assert_eq!(legacy_ray.tool(), crate::figures::FigureTool::Ray);
    let persisted = serde_json::to_value(&restored.kind).unwrap();
    assert_eq!(
        persisted,
        serde_json::json!({"HorizontalRay": {"origin": {
            "time_ms": 1_700_000_123_456.0, "price": 42.125
        }}})
    );
}
