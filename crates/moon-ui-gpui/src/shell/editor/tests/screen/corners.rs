//! The block's copy and remove buttons temporarily take priority at their real paint bounds.

use super::*;
use crate::shell::editor::tests::CORNERS;

/// Read only controls that actually painted in a fresh frame, never a measured candidate.
fn painted(v: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    CORNERS.set(Some(Vec::new()));
    v.update(|w, _| w.refresh());
    v.simulate_frame();
    CORNERS.take().unwrap()
}

/// Compare each corner with the occupied rectangle of this frame. Faces outside
/// that rectangle must remain exactly where they were even while Quick is visible.
pub(super) fn verify(t: &mut Terminal, name: &'static str, minimum: usize) {
    let mut v = view(t);
    let point = rect(&mut v, name).center();
    let away = rect(&mut v, "editor-pane").center();
    v.simulate_mouse_move(away, None, Modifiers::none());
    t.settle();
    let before = painted(&mut v);
    assert!(
        before.len() >= minimum,
        "missing controls on {name}: {before:?}"
    );
    assert!(v.debug_bounds("editor-quick").is_none());
    v.simulate_mouse_move(point, None, Modifiers::none());
    t.settle();
    for selected in [false, true] {
        if selected {
            v.simulate_click(point, Modifiers::none());
            v.simulate_mouse_move(away, None, Modifiers::none());
            t.settle();
        }
        let visible = painted(&mut v);
        let occupied = rect(&mut v, "editor-quick");
        let uncovered: Vec<_> = before
            .iter()
            .copied()
            .filter(|b| b.intersect(&occupied).is_empty())
            .collect();
        assert!(
            uncovered.len() < before.len(),
            "{name}: {before:?} vs {occupied:?}"
        );
        assert_eq!(visible, uncovered, "{name} selected={selected}");
    }
    v.simulate_keystrokes("escape");
    t.settle();
    assert_eq!(painted(&mut v), before, "corner did not return on {name}");
    assert!(v.debug_bounds("editor-quick").is_none());
}

/// The live empty Main has an independent settings gear below the chart's own strip.
#[test]
fn empty_chart_yields_its_gear_to_the_editor_then_recovers_it() {
    run(
        concat!(
            module_path!(),
            "::empty_chart_yields_its_gear_to_the_editor_then_recovers_it"
        ),
        |t| {
            let tree = copies::row(&["ChartTabs"]);
            copies::choose(t, PresetMode::Manual, &tree, Default::default());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP))
                    .is_none()
            );
            attach(t, PresetMode::Manual, tree);
            verify(t, "editor-block-ChartTabs", 1);
        },
    );
}

/// Closing an actual market is a different widget from the empty stack gear.
#[test]
fn populated_chart_yields_its_close_button_to_the_editor_then_recovers_it() {
    run(
        concat!(
            module_path!(),
            "::populated_chart_yields_its_close_button_to_the_editor_then_recovers_it"
        ),
        |t| {
            let tree = copies::row(&["ChartTabs"]);
            copies::choose(t, PresetMode::Manual, &tree, Default::default());
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.open_on_main_if_authorized(Some(GROUP), (1, "XALPHAUSDT".into()), false));
                cx.notify();
            });
            t.settle();
            attach(t, PresetMode::Manual, tree);
            verify(t, "editor-block-ChartTabs", 1);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP)),
                Some((1, "XALPHAUSDT".into()))
            );
        },
    );
}

/// The second chart row owns its overflow menu and close buttons. Its reserved
/// end stays fixed on hover so that selecting a block never reorders coin tabs.
#[test]
fn multiple_markets_keep_their_overflow_clear_of_the_block_actions() {
    run(
        concat!(
            module_path!(),
            "::multiple_markets_keep_their_overflow_clear_of_the_block_actions"
        ),
        |t| {
            let tree = copies::row(&["ChartTabs"]);
            copies::choose(t, PresetMode::Manual, &tree, Default::default());
            for market in ["XALPHAUSDT", "XBETAUSDT"] {
                t.backend.update(&mut t.cx, |b, cx| {
                    assert!(b.open_on_main_if_authorized(Some(GROUP), (1, market.into()), false));
                    cx.notify();
                });
                t.settle();
            }
            let editor = attach(t, PresetMode::Manual, tree);
            let mut v = view(t);
            let before = rect(&mut v, "main-coin-row");
            editor.update(&mut t.cx, |e, cx| e.select(Some("ChartTabs".into()), cx));
            t.settle();
            let occupied = rect(&mut v, "editor-quick");
            assert_eq!(rect(&mut v, "main-coin-row"), before);
            assert!(
                before.bottom() > occupied.top() && before.right() <= occupied.left(),
                "{before:?} vs {occupied:?}"
            );
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_open_markets(GROUP).len()),
                2
            );
        },
    );
}

/// Wide tables pin their menu buttons to the right edge. At the smallest width a
/// translated selector can reach the same corner while the menu wraps out of it.
#[test]
fn headerless_panels_omit_only_the_controls_below_the_block_actions() {
    use moon_core::config::presets::{
        allocate::need,
        sections::blocks::{BlockEntry, BlocksSection},
    };
    run(
        concat!(
            module_path!(),
            "::headerless_panels_omit_only_the_controls_below_the_block_actions"
        ),
        |t| {
            let editor = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            v.simulate_resize(size(px(4000.), px(900.)));
            t.settle();
            for (kind, narrow, id, minimum) in [
                (BlockKind::Orders, false, "editor-block-Orders", 2),
                (BlockKind::Assets, false, "editor-block-Assets", 1),
                (BlockKind::Figures, false, "editor-block-Alerts", 1),
                (BlockKind::Report, false, "editor-block-Report", 2),
                (BlockKind::News, true, "editor-block-News", 1),
                (BlockKind::Log, true, "editor-block-Log", 1),
                (BlockKind::CoreStatus, true, "editor-block-CoreStatus", 0),
            ] {
                let name = kind.panel_name();
                let tree = if narrow {
                    rust_i18n::set_locale("es");
                    let mut tree = copies::row(&[name, "BtcMini"]);
                    let PresetNode::Split { children, .. } = &mut tree.center else {
                        panic!()
                    };
                    let PresetNode::Panel { fixed_px, .. } = &mut children[0].0 else {
                        panic!()
                    };
                    *fixed_px = Some(need(kind).min[0]);
                    tree
                } else {
                    copies::row(&[name])
                };
                let mut blocks = BlocksSection::default();
                blocks.entries.insert(
                    name.to_owned(),
                    BlockEntry {
                        header: Some(false),
                        ..Default::default()
                    },
                );
                let fields = Sections::from([
                    ("manual_dock".into(), json!(tree)),
                    ("blocks".into(), json!(blocks)),
                ]);
                editor.update(&mut t.cx, |e, cx| {
                    e.apply(EditOp::Replace(fields), cx).unwrap();
                    e.select(None, cx);
                });
                t.settle();
                if narrow {
                    assert!(
                        (rect(&mut v, id).size.width - px(need(kind).min[0])).abs() < px(1.),
                        "{name}"
                    );
                }
                if kind == BlockKind::CoreStatus {
                    // The toolbar follows the health row. No complete chip fits its clipped
                    // viewport at this width, so the existing whole-item rule already hides it.
                    editor.update(&mut t.cx, |e, cx| e.select(Some(name.into()), cx));
                    t.settle();
                    let quick = rect(&mut v, "editor-quick");
                    assert!(rect(&mut v, "cs-toolbar").top() >= quick.bottom());
                    let band = v.debug_bounds("cs-health-chips").unwrap();
                    assert!(rect(&mut v, "core-status-health-offline").right() > band.right());
                } else {
                    verify(t, id, minimum);
                }
            }
        },
    );
}
