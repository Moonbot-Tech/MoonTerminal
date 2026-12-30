//! Shared fixtures and comparisons for the checked-in wire oracles.

use std::path::Path;

use moonproto::{FieldValue, StrategyFields, StrategyKind, StrategySnapshot};

use super::{RecordingCore, StrategyState};
use crate::{plan::NewStrategySpec, stamp::EditTime};

/// Record a core with a published list and no versioned folder tree by default.
pub fn core(rows: Vec<StrategySnapshot>) -> RecordingCore {
    RecordingCore::new(StrategyState {
        confirmed: rows,
        last_modified: 10,
        ..StrategyState::default()
    })
}

/// Use a fixed confirmed revision and a typed name so field payloads remain readable.
pub fn row(id: u64, name: &str, path: &str) -> StrategySnapshot {
    let mut fields = StrategyFields::new();
    fields.insert("StrategyName", FieldValue::String(name.into()));
    StrategySnapshot::new(
        id,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        path,
        fields,
    )
}

/// Build the textual field changes an edit, restore or paste would queue.
pub fn fields(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(key, value)| ((*key).into(), (*value).into()))
        .collect()
}

/// An edit moment whose minute differs from every fixture's text.
pub fn edit_time(ms: u64) -> EditTime {
    EditTime {
        ms,
        minute: "2026-12-30 11:00".into(),
    }
}

/// Build a paste row with its original core-qualified anchor, if any.
pub fn spec(name: &str, insert_after: Option<(u64, u64)>) -> NewStrategySpec {
    NewStrategySpec {
        kind_ordinal: 0,
        folder_path: "dir/a".into(),
        fields: fields(&[("StrategyName", name)]),
        insert_after,
    }
}

/// Compare each recorded argument with the same checked-in wire oracle.
pub fn golden(name: &str, core: RecordingCore) {
    let calls = core.into_calls();
    let actual = format!("{calls:#?}\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.txt"));
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(actual, expected, "strategy commands for {name}");
}
