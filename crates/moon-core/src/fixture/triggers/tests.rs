use super::*;

fn field<'a>(row: &'a crate::feed::StrategyRow, name: &str) -> Option<&'a str> {
    row.fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value.as_str())
}

fn row(uid: u64, name: &str) -> crate::feed::StrategyRow {
    core(uid)
        .expect("a bench core")
        .rows()
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("{name} on core {uid}"))
}

/// Three cores, each with its own share of the bundles; any other uid is not a bench core.
///
/// Mutation: drop a bundle from a core, or hand every core every bundle — the trigger map then has
/// no cross-core differences left to show.
#[test]
fn the_bench_has_three_cores_with_their_bundles() {
    let counts: Vec<usize> = CORES
        .iter()
        .map(|(uid, _)| core(*uid).expect("a bench core").rows().len())
        .collect();
    assert_eq!(counts, vec![19, 8, 11]);
    assert!(core(4).is_none());
    assert_eq!(plaintext_cores(), "1:BB1,2:BinF1,3:Gate1");
}

/// A row carries only what differs from the schema: the defaulted `TriggerSeconds` and the
/// default `SignalType` are absent unless changed, and values read as the live feed formats them.
#[test]
fn rows_omit_default_valued_fields() {
    let chaser = row(1, "Chaser");
    assert_eq!(field(&chaser, "TriggerByKey"), Some("20=120"));
    assert_eq!(
        field(&chaser, "SignalType"),
        None,
        "DropsDetection is the default"
    );
    assert_eq!(field(&chaser, "TriggerSeconds"), None);
    let buyer = row(1, "Buyer");
    assert_eq!(field(&buyer, "TriggerSeconds"), Some("45"));
    assert_eq!(field(&buyer, "ActiveTrigger"), Some("Yes"));
    assert_eq!(field(&buyer, "SignalType"), Some("MoonHook"));
    assert_eq!(
        field(&buyer, "TriggerKey"),
        None,
        "a zero key is not stored"
    );
    let pullback = row(2, "Pullback-Loss");
    assert!(pullback.is_short);
    assert_eq!(pullback.folder_path, "Связка 2 · профит / убыток");
}

/// Each core's differences: who is unchecked, and the three mistakes only `Gate1` makes.
#[test]
fn each_core_has_its_own_differences() {
    assert!(!row(1, "Stop-Crane").checked);
    assert!(row(3, "Stop-Crane").checked);
    assert!(!row(2, "Chaser").checked);
    assert!(row(1, "Chaser").checked);
    assert_eq!(field(&row(1, "Fast-Scalper"), "TriggerKey"), Some("20"));
    assert_eq!(field(&row(3, "Fast-Scalper"), "TriggerKey"), None);
    assert_eq!(field(&row(3, "Hedge"), "SellByTriggerBL"), Some("71 74"));
    assert_eq!(field(&row(3, "Reinvest"), "SellByTriggerBL"), Some("72=60"));
    assert_eq!(field(&row(1, "Reinvest"), "SellByTriggerBL"), Some("72"));
}

/// The schema mirrors a core's: the trigger section by its own title, no `TriggerKey` on a
/// MoonShot, and every value the bench gives a MoonShot still stored.
#[test]
fn the_schema_mirrors_a_core() {
    let core = core(1).expect("a bench core");
    let schema = core.schema();
    let names = |ordinal: u8| -> Vec<String> {
        schema
            .kinds
            .iter()
            .find(|kind| kind.ordinal == ordinal)
            .expect("kind")
            .sections
            .iter()
            .find(|section| section.title == TRIGGER_SECTION)
            .expect("trigger section")
            .fields
            .iter()
            .map(|field| field.name.clone())
            .collect()
    };
    assert!(!names(MOON_SHOT).contains(&"TriggerKey".to_string()));
    // Every SignalType the editor offers names a kind this core can move a strategy to.
    let picklist = &schema.kinds[0].sections[0]
        .fields
        .iter()
        .find(|field| field.name == "SignalType")
        .expect("SignalType")
        .picklist;
    for value in picklist {
        assert!(
            schema
                .kinds
                .iter()
                .any(|kind| kind.name.eq_ignore_ascii_case(value)),
            "{value} has no kind"
        );
    }
    assert_eq!(names(PUMP).len(), 16);
    assert_eq!(names(PUMP)[0], "TriggerKey");
    let shot = row(1, "Shot-CUTOFF-S");
    assert_eq!(field(&shot, "TriggerKeyBuy"), Some("12"));
    assert_eq!(field(&shot, "TriggerByKey"), Some("100"));
    assert!(shot.is_short);
}

/// A `SignalType` naming another kind moves the strategy to it, as the live sender rebuilds it.
///
/// Mutation: store `SignalType` as a plain field — the row keeps its old kind badge and sections
/// while the combo shows the new one.
#[test]
fn a_signal_type_edit_moves_the_strategy_to_that_kind() {
    let mut core = core(1).expect("a bench core");
    let id = core
        .rows()
        .iter()
        .find(|row| row.name == "Chaser")
        .expect("Chaser")
        .id;
    let resolved = core.apply(
        &[(id, vec![("SignalType".into(), "PumpsDetection".into())])],
        5,
    );
    assert_eq!(resolved.len(), 1);
    let chaser = core
        .rows()
        .into_iter()
        .find(|row| row.id == id)
        .expect("row");
    assert_eq!(chaser.kind_ordinal, PUMP);
    assert_eq!(field(&chaser, "SignalType"), Some("PumpsDetection"));
    assert_eq!(field(&chaser, "TriggerByKey"), Some("20=120"));
}

/// An edit sent to a bench core changes that core's row and resolves `Confirmed`.
#[test]
fn a_bench_core_confirms_an_edit() {
    let mut core = core(2).expect("a bench core");
    let id = core
        .rows()
        .iter()
        .find(|row| row.name == "Chaser")
        .expect("Chaser")
        .id;
    let resolved = core.apply(&[(id, vec![("TriggerByKey".into(), "20=90".into())])], 5);
    assert_eq!(resolved.len(), 1);
    assert_eq!(
        resolved[0].result,
        crate::feed::StrategyEditResult::Confirmed
    );
    let chaser = core
        .rows()
        .into_iter()
        .find(|row| row.id == id)
        .expect("row");
    assert_eq!(field(&chaser, "TriggerByKey"), Some("20=90"));
}
