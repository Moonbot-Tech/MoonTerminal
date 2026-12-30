//! Panel names, contents and history must agree with the dock.

use super::*;
use crate::config::presets::{Draft, PresetMode, Sections, sections::bars::reconcile, user};
use serde_json::json;

/// A copied panel keeps the known controls in order and leaves the unknown original untouched.
#[test]
fn copying_a_panel_skips_future_controls_and_rejects_bad_destinations() {
    let mut raw = json!(derive(&|_| false, 3, 0));
    let members = json!([
        {"kind":"control","place":"header.clock","key":"header.clock"},
        {"kind":"control","place":"future.other","key":"future.other","count":20},
        {"kind":"control","place":"trading.sell_buttons","key":"toolbar.sell_buttons","count":3}
    ]);
    raw.as_object_mut()
        .unwrap()
        .insert("Buttons".into(), members.clone());
    let mut bars: BarsSection = serde_json::from_value(raw).unwrap();
    let duplicate = |name: &str| BarOp::DuplicatePanel {
        source: "Buttons".into(),
        name: name.into(),
    };
    let before = bars.clone();
    for bad in ["Orders", "Buttons~abc", "Buttons~ab !", ""] {
        assert_eq!(
            apply(&mut bars, &duplicate(bad), 2),
            Err(Refusal::InvalidPanel)
        );
        assert_eq!(bars, before);
    }
    let copy = "Buttons~0001";
    apply(&mut bars, &duplicate(copy), 2).unwrap();
    assert_eq!(json!(bars)["Buttons"], members);
    let known = bars.row(&BarId::Panel(copy.into())).unwrap();
    assert_eq!(
        known.iter().map(Item::key).collect::<Vec<_>>(),
        ["header.clock", SELLS]
    );
    assert_eq!(known[1].count(), Some(3));
    assert_ne!(known[1].place().as_str(), "trading.sell_buttons");
    apply(&mut bars, &BarOp::RemovePanel(copy.into()), 4).unwrap();
    assert_eq!(bars, before);
    assert_eq!(
        apply(&mut bars, &BarOp::RemovePanel(copy.into()), 5),
        Err(Refusal::MissingRow)
    );
}

/// Empty rows belong to their exact block. Off-screen slots survive a reconciliation.
#[test]
fn reconciliation_is_idempotent_and_preserves_surviving_members() {
    let mut bars = derive(&|_| false, 3, 0);
    let create = |name: &str, source| BarOp::CreatePanel {
        name: name.into(),
        source,
    };
    apply(&mut bars, &create("Buttons", None), 1).unwrap();
    let panel = BarId::Panel("Buttons".into());
    assert!(bars.row(&panel).unwrap().is_empty());
    let known = "Buttons~0002";
    apply(&mut bars, &create(known, Some(Source::Add(SELLS))), 2).unwrap();
    let kept = bars.row(&BarId::Panel(known.into())).unwrap().to_vec();
    let dock = [known.into(), "Orders".into(), "Buttons~0003".into()];
    assert!(reconcile(&mut bars, &dock).unwrap());
    assert!(bars.row(&panel).is_none());
    assert_eq!(bars.row(&BarId::Panel(known.into())).unwrap(), kept);
    assert!(
        bars.row(&BarId::Panel("Buttons~0003".into()))
            .unwrap()
            .is_empty()
    );
    assert!(!reconcile(&mut bars, &dock).unwrap());
    let before = bars.clone();
    let over = (0..65)
        .map(|i| format!("Buttons~{i:04x}"))
        .collect::<Vec<_>>();
    assert_eq!(reconcile(&mut bars, &over), Err(Refusal::PanelLimit));
    assert_eq!(bars, before);
    assert!(reconcile(&mut bars, &[]).unwrap());
    assert_eq!(bounds(&stored(&bars), &shown), (3, 0));
}

/// Both history branches reserve names, including a panel in a closed side dock.
#[test]
fn the_draft_issues_one_replayable_name_against_every_dock_version() {
    use crate::config::presets::{Area, EditOp};
    let dock = |name: &str| {
        Sections::from([(
            "manual_dock".into(),
            json!({
                "engine":"editor", "center":{"kind":"panel","name":"Orders"},
                "left":[{"kind":"panel","name":name},0.25], "left_closed":true
            }),
        )])
    };
    let preset = user::snapshot("Sample", PresetMode::Manual, dock("Buttons")).unwrap();
    let mut draft = Draft::open(preset, &[], 12, Default::default(), Default::default()).unwrap();
    let first = draft.issue_button_panel();
    assert_ne!(first, "Buttons");
    let area = Area {
        size: [1600., 900.],
        gap: 8.,
    };
    draft.apply(EditOp::Replace(dock(&first)), area).unwrap();
    let next = draft.issue_button_panel();
    assert_ne!(first, next);
    assert!(draft.undo());
    assert_eq!(draft.issue_button_panel(), next);
    let mut rows = derive(&|_| false, 1, 0);
    apply(
        &mut rows,
        &BarOp::CreatePanel {
            name: next.clone(),
            source: None,
        },
        99,
    )
    .unwrap();
    assert!(rows.row(&BarId::Panel(next)).unwrap().is_empty());
}

/// At the document limit a copy is refused before even one member can be added.
#[test]
fn panel_copy_and_single_placement_enforce_the_same_total_limit() {
    let mut raw = json!(derive(&|_| false, 2, 0));
    let count = raw
        .as_object()
        .unwrap()
        .values()
        .map(|r| r.as_array().unwrap().len())
        .sum::<usize>();
    let copies = (count..512)
        .map(|n| {
            json!({
                "kind":"control","key":"header.clock","place":format!("header.clock~{n:08x}")
            })
        })
        .collect::<Vec<_>>();
    raw.as_object_mut()
        .unwrap()
        .insert("Buttons".into(), json!(copies));
    let mut bars: BarsSection = serde_json::from_value(raw).unwrap();
    let before = bars.clone();
    let duplicate = BarOp::DuplicatePanel {
        source: "Buttons".into(),
        name: "Buttons~1234".into(),
    };
    for op in [duplicate, place(Source::Add(SELLS), BarId::Trading, 0)] {
        assert_eq!(apply(&mut bars, &op, 1), Err(Refusal::PlacementLimit));
        assert_eq!(bars, before);
    }
    let clock = id(&bars, "header.clock");
    apply(&mut bars, &place(Source::Move(clock), BarId::Trading, 0), 2).unwrap();
    assert_eq!(bars.items().count(), 512);
}
