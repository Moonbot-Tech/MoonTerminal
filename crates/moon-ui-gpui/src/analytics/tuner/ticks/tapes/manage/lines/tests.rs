use super::super::super::sets::Chosen;
use super::{Col, Line, laid};

fn set(id: i64, name: &str, bytes: Option<i64>, from: Option<i64>) -> Line {
    Line {
        of: Chosen::Set(id),
        name: name.into(),
        is_rule: bytes.is_none(),
        from,
        coins: None,
        stretches: None,
        held_ms: None,
        bytes,
        freed: None,
        fives: None,
        level: 0,
    }
}

fn told(lines: &[Line]) -> Vec<(&str, usize)> {
    (lines.iter())
        .map(|line| (line.name.as_str(), line.level))
        .collect()
}

/// A set stands under the one it was cut out of whatever the order, a condition without a weight after
/// those with one both ways, and "All" over them.
///
/// Mutation: sort the whole list as one, and a cut stands away from its source; or turn the unknown with
/// the rest, and the conditions head the table by weight.
#[test]
fn a_cut_stands_under_its_source_and_the_unknown_last() {
    let all = Line {
        of: Chosen::All,
        ..set(0, "All", Some(100), None)
    };
    let lines = || {
        vec![
            set(1, "month", Some(40), None),
            set(2, "MSH", None, None),
            set(3, "shots", Some(60), None),
            set(4, "from 5 %", Some(1), Some(5)),
            set(5, "from 3 %", Some(9), Some(1)),
            set(6, "burst", Some(20), Some(1)),
            all.clone(),
        ]
    };
    let heavy = laid(lines(), (Col::Bytes, false), "");
    let expected = [
        ("All", 0),
        ("shots", 0),
        ("month", 0),
        ("burst", 1),
        ("from 3 %", 1),
        ("from 5 %", 2),
        ("MSH", 0),
    ];
    assert_eq!(told(&heavy), expected);
    let light = laid(lines(), (Col::Bytes, true), "");
    let expected = [
        ("All", 0),
        ("month", 0),
        ("from 3 %", 1),
        ("from 5 %", 2),
        ("burst", 1),
        ("shots", 0),
        ("MSH", 0),
    ];
    assert_eq!(told(&light), expected);
}

/// A search finds a cut whose source it does not, and nothing that was not asked for.
///
/// Mutation: hang it on a source that is not on the list, and it is found by nobody; keep "All" on the
/// list, and a search that finds nothing never says so.
#[test]
fn a_search_finds_a_cut_without_its_source() {
    let all = Line {
        of: Chosen::All,
        ..set(0, "All", Some(100), None)
    };
    let lines = vec![
        all,
        set(1, "Month", Some(40), None),
        set(5, "From 3 %", Some(9), Some(1)),
    ];
    let found = laid(lines.clone(), (Col::Name, true), " from ");
    assert_eq!(told(&found), [("From 3 %", 0)]);
    assert!(laid(lines, (Col::Name, true), "all").is_empty());
}
