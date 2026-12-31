//! Home row layout and cross-row reachability have different scopes.

use super::*;
use crate::chrome::lite::LiteView;
use moon_core::config::presets::{edit::bars::Source, sections::bars::PlaceId};

/// Exercise the editor's placement and counting rules, including the issued identity.
fn insert(rows: &mut BarsSection, source: Source) -> PlaceId {
    let op = BarOp::Place {
        source,
        row: BarId::Header,
        index: 3,
    };
    edit::apply(rows, &op, 51).unwrap().place.unwrap()
}

/// Keep the same projection in the native view and the live picker.
fn stored(rows: BarsSection) -> Rc<BarLayout> {
    Rc::new(BarLayout::new(EffectiveRows { rows, stored: true }, 1))
}

/// A control hidden by Lite can be placed elsewhere without appearing on its old strip.
#[test]
fn graphics_added_to_the_header_does_not_change_the_chart() {
    let mut rows = bars::derive(&|_| false, 2, 0);
    insert(&mut rows, Source::Add("chart.graphics"));
    let layout = stored(rows);
    let view = LiteView::from_rows(layout.clone());
    assert!(!view.is_native(&BarId::Header));
    assert!(view.is_native(&BarId::Chart));
    assert!(layout.shows(LiteControl::ChartGraphics));
    assert!(!view.shows(LiteControl::ChartGraphics));
}

/// A chart-tab Add request needs a temporary anchor even when the search lives in the header.
#[test]
fn a_popup_pin_can_borrow_a_moved_search_for_one_frame() {
    let search = LiteControl::ChartCoinSearch;
    let mut rows = bars::derive(&|key| key == search.key(), 2, 0);
    insert(&mut rows, Source::Move(PlaceId("chart.coin_search".into())));
    let layout = stored(rows);
    let mut view = LiteView::from_rows(layout.clone());
    assert!(!view.shows(search));
    view.pin(search);
    assert!(view.shows(search));
    assert!(!LiteView::from_rows(layout).shows(search));
}

/// A second strip expands the available shortcuts, never the number of cells in the first.
#[test]
fn longer_header_copies_leave_both_native_strip_counts_untouched() {
    let mut rows = bars::derive(&|_| false, 2, 1);
    for (id, count) in [("trading.size_buttons", 6), ("trading.sell_buttons", 4)] {
        let place = insert(&mut rows, Source::Duplicate(PlaceId(id.into())));
        edit::apply(&mut rows, &BarOp::SetCount { place, count }, 0).unwrap();
    }
    let layout = stored(rows);
    let view = LiteView::from_rows(layout.clone());
    assert!(!view.is_native(&BarId::Header));
    assert!(view.is_native(&BarId::Trading));
    assert_eq!((view.size_buttons(), view.sell_buttons()), (2, 1));
    assert_eq!(layout.slots, (6, 4));
}

/// An index is local to the row and includes hidden predecessors. Equal commands are distinct.
#[test]
fn placement_index_survives_hidden_slots_duplicates_and_reorders() {
    let mut rows = bars::derive(&|_| false, 2, 2);
    let first = insert(
        &mut rows,
        Source::Move(PlaceId("trading.sell_buttons".into())),
    );
    let mut ids = vec![first.clone()];
    for _ in 0..96 {
        ids.push(insert(&mut rows, Source::Duplicate(first.clone())));
    }
    for id in ids.iter().step_by(2) {
        edit::apply(
            &mut rows,
            &BarOp::SetCount {
                place: id.clone(),
                count: 0,
            },
            0,
        )
        .unwrap();
    }
    let source = stored(rows.clone());
    let last = ids.last().unwrap();
    assert_eq!(source.position(&BarId::Header, last.as_str()), Some(3));
    let end = rows.row(&BarId::Trading).unwrap().len();
    edit::apply(
        &mut rows,
        &BarOp::Place {
            source: Source::Move(last.clone()),
            row: BarId::Trading,
            index: end,
        },
        99,
    )
    .unwrap();
    let moved = stored(rows.clone());
    assert_eq!(moved.position(&BarId::Header, last.as_str()), None);
    assert_eq!(moved.position(&BarId::Trading, last.as_str()), Some(end));
    for row in [BarId::Header, BarId::Trading] {
        for (index, item) in rows.row(&row).unwrap().iter().enumerate() {
            assert_eq!(moved.position(&row, item.place().as_str()), Some(index));
        }
    }
}
