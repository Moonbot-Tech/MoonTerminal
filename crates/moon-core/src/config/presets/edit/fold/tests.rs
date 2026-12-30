//! Frozen v1 observations measure panel contents inside the dock chrome.

use super::*;
use crate::config::presets::{
    Area, Draft, EditView, PresetMode, Sections, allocate::required, parse_local_preset,
};
use serde_json::{Value, json};

/// Reattaching every detached panel after the row would silently change its return slot.
#[test]
fn detached_middle_slot_keeps_its_neighbours() {
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"split","axis":"horizontal","children":[
                [{"kind":"panel","name":"ChartTabs"},null],
                [{"kind":"panel","name":"Log"},0.2],
                [{"kind":"panel","name":"Coins"},0.2]
            ]}
        }),
    )]);
    let mut draft = super::super::tests::open(PresetMode::Manual, input, &["Log".into()]).unwrap();
    let op = crate::config::presets::EditOp::Add(BlockKind::News);
    draft
        .apply(
            op,
            Area {
                size: [1600., 900.],
                gap: 6.,
            },
        )
        .unwrap();
    let full = EditView::read(PresetMode::Manual, &draft.snapshot()).unwrap();
    assert_eq!(
        full.dock.panel_names(),
        ["ChartTabs", "News", "Log", "Coins"]
    );
    assert_eq!(enclosing(&full.dock.center, &["Log".into()]), [1]);
}

/// Compare outer slots, restoring the one-pixel borders and the 29 px header of the stand.
fn observed(draft: &Draft, area: Area, expected: &Value) {
    let root = &draft.view().dock.center;
    let slots = draft.slots(area);
    let panels = expected["panels"].as_object().expect("recorded panels");
    let mut count = 0;
    for slot in slots {
        let n = at(root, &slot.path).unwrap();
        let name = match n {
            Node::Panel { name, .. } => name,
            Node::Tabs {
                active: Some(name), ..
            } => name,
            _ => continue,
        };
        let [x, y, w, h]: [f32; 4] = serde_json::from_value(panels[name].clone()).unwrap();
        let header = if matches!(name.as_str(), "ChartTabs" | "DetectsStrip") {
            0.
        } else {
            29.
        };
        let outer = [x - 1., y - 1. - header, w + 2., h + 2. + header];
        for (want, got) in outer.into_iter().zip(slot.rect) {
            assert!(
                (want - got).abs() <= 1.,
                "{name} {area:?}: {outer:?} vs {:?}",
                slot.rect
            );
        }
        count += 1;
    }
    assert_eq!(count, panels.len());
}

/// Frozen arbitration and side columns were below the new minimum at the smallest size.
/// Check the independent shrink arithmetic there and the unrecorded profile definitions.
fn arithmetic(draft: &Draft, area: Area, id: &str) {
    let [w, h] = area.size;
    let check = |name: &str, rect: [f32; 4]| {
        let path = enclosing(&draft.view().dock.center, &[name.into()]);
        let slot = draft
            .slots(area)
            .into_iter()
            .find(|s| s.path == path)
            .unwrap();
        for (a, b) in rect.into_iter().zip(slot.rect) {
            assert!((a - b).abs() <= 1., "{id} {name} {a} {b}")
        }
    };
    match id {
        "arbitrage" => {
            check("Coins", [0., 0., 220., h - 211.]);
            check("BtcMini", [0., h - 205., 220., 205.]);
            check("DetectsStrip", [226., 0., w - 226., 26.]);
            check("ChartTabs", [226., 32., w - 486., 0.8 * h - 38.]);
            check("ExchangeBooks", [w - 254., 32., 254., 0.8 * h - 38.]);
            check("Orders", [226., 0.8 * h, w - 226., 0.2 * h]);
        }
        "user_sides" => {
            check("Log", [0., 0., 220., h]);
            check("ChartTabs", [226., 0., w - 486., h]);
            check("ExchangeBooks", [w - 254., 0., 254., h]);
        }
        "user_full" => {
            let main = 0.75 * w - 6.;
            check("ExchangeBooks", [main + 6., 0., w * 0.25, h]);
            check("ChartTabs", [0., 0., main, 0.68 * h - 6.]);
            check("Orders", [0., 0.68 * h, main, 0.32 * h]);
        }
        "user_full_auto" => {
            check("Detects", [0., 0., 0.69 * w - 6., h]);
            check("Orders", [0.69 * w, 0., 0.31 * w, h]);
        }
        "profile" => {
            check("ChartTabs", [0., 0., w, 0.75 * h - 6.]);
            check("Log", [0., 0.75 * h, w, 0.25 * h]);
        }
        _ => panic!("missing geometry oracle for {id}"),
    }
}

/// A conversion leaking out of the editor would change a v1 file even after Cancel.
fn fixture(id: &str, text: &str, expected: Option<&str>) {
    let p = parse_local_preset(text).unwrap();
    let draft = super::super::tests::open(p.mode, p.sections.clone(), &[]).unwrap();
    let mut written = p.sections.clone();
    EditView::read(p.mode, &p.sections)
        .unwrap()
        .write(&mut written);
    assert_eq!(
        serde_json::to_vec(&written).unwrap(),
        serde_json::to_vec(&p.sections).unwrap()
    );
    assert_eq!(draft.snapshot(), p.sections);
    let golden = expected.map(|s| serde_json::from_str::<Value>(s).unwrap());
    for (w, h) in [(1094, 606), (1600, 900), (2560, 1440)] {
        let area = Area {
            size: [w as f32, h as f32],
            gap: 6.,
        };
        let need = required(&draft.view().dock.center, area.gap);
        match &golden {
            Some(g) if need[0] <= area.size[0] && need[1] <= area.size[1] => {
                observed(&draft, area, &g[format!("{w}x{h}")])
            }
            _ => arithmetic(&draft, area, id),
        }
    }
}

/// Cover all shipped and frozen definitions, including the saved personal profile.
#[test]
fn legacy_geometry_and_unedited_bytes() {
    macro_rules! frozen {
        ($name:literal) => {
            fixture(
                $name,
                include_str!(concat!("../../fixtures/v1/", $name, ".json")),
                Some(include_str!(concat!(
                    "../../fixtures/v1/",
                    $name,
                    ".expected.json"
                ))),
            )
        };
    }
    macro_rules! builtin {
        ($name:literal) => {{
            frozen!($name);
            fixture(
                $name,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/presets/",
                    $name,
                    ".json"
                )),
                Some(include_str!(concat!(
                    "../../fixtures/v1/",
                    $name,
                    ".expected.json"
                ))),
            );
        }};
    }
    builtin!("style_moonbot");
    builtin!("arbitrage");
    builtin!("scalping");
    builtin!("full_auto");
    frozen!("user_auto");
    frozen!("user_columns");
    frozen!("user_controls");
    frozen!("user_sides");
    frozen!("user_tabs");
    fixture(
        "user_full",
        include_str!("../../fixtures/v1/user_full.json"),
        None,
    );
    fixture(
        "user_full_auto",
        include_str!("../../fixtures/v1/user_full_auto.json"),
        None,
    );
    fixture(
        "profile",
        include_str!("../../fixtures/v1/profile/presets/00000000-0000-4000-8000-000000000011.json"),
        None,
    );
}

/// Folding in the wrong order shortens the bottom row and destroys the hidden side's tab.
#[test]
fn bottom_spans_sides_and_closed_roots_survive() {
    let side = json!([{"kind":"tabs","panels":["Log","News"],"active":"News"},0.3]);
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "left":[{"kind":"panel","name":"Coins"},0.2],"right":side,"right_closed":true,
            "bottom":[{"kind":"panel","name":"Orders"},0.25],
            "center":{"kind":"split","axis":"vertical","children":[[{"kind":"panel","name":"DetectsStrip","fixed_px":112},null],[{"kind":"panel","name":"ChartTabs"},null]]}
        }),
    )]);
    let draft = super::super::tests::open(PresetMode::Manual, input, &[]).unwrap();
    let slots = draft.slots(Area {
        size: [1600., 800.],
        gap: 6.,
    });
    assert_eq!(slots.last().unwrap().rect, [0., 600., 1600., 200.]);
    assert_eq!(slots[2].rect, [0., 0., 320., 594.]);
    assert_eq!(slots[4].rect, [326., 0., 1274., 26.]);
    assert!(draft.view().dock.right_closed);
    assert_eq!(
        draft.view().dock.right.as_ref().unwrap().0,
        serde_json::from_value(side[0].clone()).unwrap()
    );
}
