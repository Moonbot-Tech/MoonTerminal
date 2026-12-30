//! The storage boundary distinguishes first use, partial damage and a protected library.

use super::*;
use crate::config::toml_io;

/// An expired notice must never replace a newer caption or discard a peer's newly created tile.
#[test]
fn shared_undo_restores_only_the_rows_still_owned_by_the_notice() {
    let mut before = Library::default();
    let a = before.add(profit(TableCores::All)).unwrap();
    let b = before.add(button(KeySlot::CancelBuy)).unwrap();
    let mut after = before.clone();
    after.change(a, profit(TableCores::Active)).unwrap();
    after.delete(b).unwrap();
    let mut live = after.clone();
    let c = live.add(button(KeySlot::PanicSell)).unwrap();
    let restored = live.revert(&before, &after, &[a, b]).unwrap();
    assert_eq!(restored.get(a), Some(&profit(TableCores::All)));
    assert_eq!(restored.get(b), Some(&button(KeySlot::CancelBuy)));
    assert_eq!(restored.get(c), Some(&button(KeySlot::PanicSell)));
    assert_eq!(
        restored.entries().map(|e| e.id).collect::<Vec<_>>(),
        [a, b, c]
    );
    live.change(a, profit(TableCores::Uids(vec![7]))).unwrap();
    assert!(live.revert(&before, &after, &[b, a]).is_err());
    assert!(live.get(b).is_none());
}

/// A second read in the same session must not turn a protected path into a writable empty one.
#[test]
fn unreadable_or_newer_files_stay_sealed_while_missing_starts_empty() {
    let root = tempfile::tempdir().unwrap();
    for (index, bad) in [
        "{",
        r#"{"format":200,"new":[]}"#,
        r#"{"format":1,"entries":null}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.path().join(format!("case-{index}.json"));
        let mut first = Library::load(&path);
        first.add(profit(TableCores::All)).unwrap();
        std::fs::write(&path, bad).unwrap();
        let mut loaded = Library::load(&path);
        assert!(loaded.read_only() && toml_io::is_sealed(&path));
        assert!(loaded.add(profit(TableCores::All)).is_err());
        assert!(loaded.to_json().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        std::fs::write(&path, first.to_json().unwrap()).unwrap();
        assert!(Library::load(&path).read_only());
    }
}
