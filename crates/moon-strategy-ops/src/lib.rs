//! Plan and submit MoonBot strategy-set changes through a [wire::StrategyWire].
//!
//! The caller owns the connection and keeps one [placement::PlacementGuard] per destination
//! for operations that submit strategy lists. Use [snapshot] to read or carry a set through
//! MoonProto, or [snapshot::write_on] to carry it over an open wire. The `test-support` feature
//! supplies an in-memory wire for exercising either carry or copy.

#![cfg_attr(
    feature = "test-support",
    doc = r#"
Copy a strategy between two recording cores and publish the destination's queued rows.

```rust
use moon_strategy_ops::{
    copy::{CopyResult, copy_between},
    ops::create::CreateItem,
    placement::PlacementGuard,
    recording::golden::{core, row},
    wire::StrategyWire,
};

let source = core(vec![row(10, "XALPHA", "CORE_A")]);
let destination = core(vec![row(20, "UNIT_01", "")]);
let mut guard = PlacementGuard::new();
let copied = copy_between((1, &source), (2, &destination), &[10], &[], 100, &mut guard);
let CopyResult::Create(CreateItem::Queued(id)) = copied.items[0].result else {
    panic!("expected a queued copy");
};
assert!(![0, 20].contains(&id));

destination.echo();
destination.with_view(|view| {
    let row = view.snapshot(id).unwrap();
    assert_eq!(row.strategy_name(), Some("XALPHA"));
    assert!(!row.checked);
}).unwrap();
```
"#
)]

pub mod copy;
pub mod fields;
pub mod folders;
pub mod names;
pub mod ops;
pub mod order;
pub mod overlay;
pub mod path;
pub mod placement;
pub mod plan;
#[cfg(any(test, feature = "test-support"))]
pub mod recording;
pub mod snapshot;
pub mod stamp;
pub mod text;
pub mod view;
pub mod wire;
