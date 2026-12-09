use super::*;

/// A change at .300 precedes an entry at .800; legacy entries carry a whole-second uncertainty.
#[test]
fn reports_preserve_entry_milliseconds_and_identify_legacy_precision() {
    let mut builder = Builder {
        scope: &Scope::default(),
        archive: &HashMap::new(),
        axis: &crate::db::ReportAxis::identity_core_local(),
        want: &Want::default(),
        entry_len: 0,
        interned: HashMap::new(),
        projected: Vec::new(),
    };
    let cells = |buy_ms: Value| {
        COLUMNS
            .iter()
            .map(|col| match *col {
                "buydate" | "closedate" => Value::Integer(100),
                "buydatems" => buy_ms.clone(),
                "closedatems" => Value::Integer(100_900),
                _ => Value::Null,
            })
            .collect::<Vec<_>>()
    };
    let exact = builder
        .build(1, 1, 7, &mut cells(Value::Integer(100_800)))
        .unwrap();
    assert_eq!(
        (exact.open_ms, exact.open_precision_ms, exact.close_ms),
        (Some(100_800), Some(1), 100_900)
    );
    for basis in [filter::DateField::Buy, filter::DateField::Close] {
        assert!(!exact.in_window(basis, 100_000..100_500));
        assert!(exact.in_window(basis, 100_500..101_000));
    }
    let old = builder.build(1, 1, 7, &mut cells(Value::Null)).unwrap();
    assert_eq!(
        (old.open_ms, old.open_precision_ms),
        (Some(100_000), Some(1000))
    );
}

/// A valid close in a truncated row cannot compensate for a missing projected entry cell.
#[test]
fn build_rejects_a_short_projection() {
    let mut builder = Builder {
        scope: &Scope::default(),
        archive: &HashMap::new(),
        axis: &crate::db::ReportAxis::identity_core_local(),
        want: &Want::default(),
        entry_len: 1,
        interned: HashMap::new(),
        projected: Vec::new(),
    };
    let mut cells = vec![Value::Null; COLUMNS.len()];
    cells[0] = Value::Integer(100);
    assert!(builder.build(1, 1, 7, &mut cells).is_none());
    cells.push(Value::Integer(12));
    let trade = builder.build(1, 1, 7, &mut cells).unwrap();
    assert_eq!(trade.entry, [Some(12.0)]);
}
