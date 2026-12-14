// Named rather than globbed: `super` re-exports `gpui::*`, whose `test` macro would shadow the
// standard `#[test]`.
use std::collections::{BTreeSet, HashMap, HashSet};

use moon_core::feed::StrategyRow;
use moon_core::feed::trigger_keys::CoreKeys;
use moon_core::session::{CoreId, CoreStore};

use super::{Key, Narrow, PaneModel, Scope, TriggersState, in_folder, scope};

fn core(n: u64) -> CoreId {
    n
}

fn row(id: u64, folder: &str, fields: &[(&str, &str)]) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("s{id}"),
        kind: "Pump".to_string(),
        kind_ordinal: 0,
        folder_path: folder.to_string(),
        checked: true,
        last_edit_ms: 0,
        active: None,
        is_short: false,
        fields: fields
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
    }
}

/// Two masters blacklist each other on their exits, and each one's buy starts its own slave: one
/// bundle, but only the two start links may set its columns.
#[test]
fn a_blacklist_ring_between_masters_does_not_set_the_columns() {
    let rows = vec![
        row(
            1,
            "",
            &[
                ("TriggerKeyBuy", "99"),
                ("TriggerKeyProfit", "19"),
                ("TriggerKeysBL", "100"),
                ("TriggerSecondsBL", "10"),
            ],
        ),
        row(
            2,
            "",
            &[
                ("TriggerKeyBuy", "98"),
                ("TriggerKeyProfit", "100"),
                ("TriggerKeysBL", "19"),
                ("TriggerSecondsBL", "10"),
            ],
        ),
        row(3, "", &[("TriggerByKey", "99")]),
        row(4, "", &[("TriggerByKey", "98")]),
    ];
    let map = CoreKeys::build(&rows, None);
    let members: HashSet<u64> = [1, 2, 3, 4].into_iter().collect();
    assert_eq!(map.bundle_of(1).map(|b| b.ids.len()), Some(4));
    let mut links = super::scheme::column_links(&map, &members);
    links.sort_unstable();
    assert_eq!(links, vec![(1, 3), (2, 4)]);
}

fn narrow(keys: &[u16], ids: &[u64]) -> Narrow {
    Narrow {
        keys: keys.iter().copied().collect::<BTreeSet<_>>(),
        ids: ids.iter().copied().collect::<HashSet<_>>(),
    }
}

struct Fixture {
    rows: HashMap<CoreId, Vec<StrategyRow>>,
    maps: HashMap<CoreId, CoreKeys>,
}

impl Fixture {
    fn new(cores: Vec<(CoreId, Vec<StrategyRow>)>) -> Self {
        let maps = cores
            .iter()
            .map(|(c, rows)| (*c, CoreKeys::build(rows, None)))
            .collect();
        Self {
            rows: cores.into_iter().collect(),
            maps,
        }
    }

    fn scope(&self, order: &[CoreId], sel: &[Key], folders: &[(CoreId, &str)]) -> Scope {
        let sel: HashSet<Key> = sel.iter().copied().collect();
        let folders: HashSet<(CoreId, String)> =
            folders.iter().map(|(c, p)| (*c, p.to_string())).collect();
        scope(
            order,
            &sel,
            &folders,
            |c| self.rows.get(&c).map(Vec::as_slice),
            |c| self.maps.get(&c),
        )
    }
}

fn sample() -> Fixture {
    Fixture::new(vec![
        (
            core(1),
            vec![
                row(1, "Bundle/A", &[("TriggerKey", "10")]),
                row(2, "Bundle/A", &[("TriggerByKey", "10")]),
                row(3, "Other", &[("TriggerKey", "40")]),
                row(4, "", &[]),
            ],
        ),
        (core(2), vec![row(1, "", &[("TriggerKey", "7")])]),
        (core(3), vec![row(1, "", &[])]),
    ])
}

#[test]
fn without_a_selection_every_core_that_uses_a_key_is_covered() {
    let f = sample();
    let s = f.scope(&[core(1), core(2), core(3)], &[], &[]);
    assert!(!s.narrowed);
    assert_eq!(s.cores, vec![(core(1), None), (core(2), None)]);
}

#[test]
fn a_selected_strategy_covers_only_its_keys() {
    let f = sample();
    let s = f.scope(&[core(1), core(2)], &[(core(1), 2)], &[]);
    assert!(s.narrowed);
    assert_eq!(s.cores, vec![(core(1), Some(narrow(&[10], &[2])))]);
}

#[test]
fn a_selected_strategy_without_keys_covers_its_core_with_no_rows() {
    let f = sample();
    let s = f.scope(&[core(1)], &[(core(1), 4)], &[]);
    assert_eq!(s.cores, vec![(core(1), Some(narrow(&[], &[4])))]);
}

#[test]
fn a_folder_covers_the_keys_of_the_strategies_under_it() {
    let f = sample();
    let s = f.scope(&[core(1)], &[], &[(core(1), "Bundle")]);
    assert_eq!(s.cores, vec![(core(1), Some(narrow(&[10], &[1, 2])))]);
}

#[test]
fn a_core_root_covers_the_whole_core() {
    let f = sample();
    let s = f.scope(&[core(1), core(2)], &[(core(1), 2)], &[(core(2), "")]);
    assert_eq!(s.cores, vec![(core(2), None)]);
}

#[test]
fn folder_membership_follows_whole_segments() {
    assert!(in_folder("Bundle/A", "Bundle"));
    assert!(in_folder("Bundle/A", "Bundle/A"));
    assert!(!in_folder("BundleX/A", "Bundle"));
    assert!(!in_folder("", "Bundle"));
    // A quoted segment is one folder: `"B/C"` is a folder named `B/C`, not `B` holding `C`.
    assert!(in_folder(r#"A/"B/C""#, r#"A/"B/C""#));
    assert!(!in_folder(r#"A/"B/C""#, "A/B"));
    assert!(!in_folder("A/B/C", r#"A/"B/C""#));
}

#[test]
fn a_map_is_rebuilt_only_when_its_core_revisions_move() {
    let mut store = CoreStore::default();
    let c = core(5);
    store.ensure(c);
    let mut st = TriggersState::default();
    assert!(st.refresh(&store, [c].into_iter()));
    let rev = st.rev();
    assert!(
        !st.refresh(&store, [c].into_iter()),
        "same revisions: nothing rebuilt"
    );
    assert_eq!(st.rev(), rev);
    store.core_mut(c).expect("ensured").strategies_rev += 1;
    assert!(st.refresh(&store, [c].into_iter()));
    assert!(
        st.refresh(&store, std::iter::empty()),
        "a core that left drops its map"
    );
    assert!(st.map(c).is_none());
}

#[test]
fn a_narrowed_pane_counts_only_the_remarks_of_its_strategies() {
    let f = Fixture::new(vec![(
        core(1),
        vec![
            row(1, "", &[("TriggerKey", "10")]),
            row(2, "", &[("TriggerByKey", "10")]),
            // Not selected: its broken list must not reach the selection's totals.
            row(3, "", &[("TriggerKeysBL", "5 x")]),
        ],
    )]);
    let maps: HashMap<CoreId, std::rc::Rc<CoreKeys>> = f
        .maps
        .iter()
        .map(|(c, m)| (*c, std::rc::Rc::new(m.clone())))
        .collect();
    let whole = PaneModel::build(f.scope(&[core(1)], &[], &[]), |c| maps.get(&c).cloned());
    assert_eq!(whole.issues, 1);
    assert_eq!(
        whole.strategies, 3,
        "a broken strategy without keys still counts"
    );
    let picked = PaneModel::build(f.scope(&[core(1)], &[(core(1), 2)], &[]), |c| {
        maps.get(&c).cloned()
    });
    assert_eq!(picked.issues, 0);
    assert_eq!(picked.strategies, 1);
    assert_eq!(*picked.keys, vec![10]);
    assert!(picked.has_cell(core(1), 10));
    assert!(
        !picked.has_cell(core(1), 5),
        "a key outside the selection draws no row"
    );
}

#[test]
fn a_free_key_has_a_cell_and_stands_out_where_most_cores_use_it() {
    let f = Fixture::new(vec![
        (core(1), vec![row(1, "", &[("TriggerKey", "10")])]),
        (core(2), vec![row(2, "", &[("TriggerByKey", "10")])]),
        (core(3), vec![row(3, "", &[("TriggerKey", "20")])]),
    ]);
    let maps: HashMap<CoreId, std::rc::Rc<CoreKeys>> = f
        .maps
        .iter()
        .map(|(c, m)| (*c, std::rc::Rc::new(m.clone())))
        .collect();
    let all = PaneModel::build(f.scope(&[core(1), core(2), core(3)], &[], &[]), |c| {
        maps.get(&c).cloned()
    });
    assert!(
        all.has_cell(core(3), 10),
        "a free key still opens the popup, to arm it there"
    );
    assert!(all.is_gap(10), "two cores of three use 10");
    assert!(!all.is_gap(20), "one core of three is no majority");
    let two = PaneModel::build(f.scope(&[core(1), core(3)], &[], &[]), |c| {
        maps.get(&c).cloned()
    });
    assert!(!two.is_gap(10), "two cores are too few to call a majority");
}
