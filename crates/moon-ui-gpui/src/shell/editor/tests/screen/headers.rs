//! Check the panel policy that the dock asks for after an editor installation.

use super::*;
use crate::panels::{instance::BlockCx, registry};
use crate::shell::editor::tests::CHOICES;
use moon_core::config::{
    WorkspaceMode,
    presets::{DockEngine, sections::blocks::BlockEntry},
};

/// A chart's style must appear on the book inspector and the facts must share the tab row.
#[test]
fn books_inherit_the_scene_style_and_keep_one_header() {
    use moon_core::config::{BookKind, presets::sections::blocks::BlockSettings};
    run(
        concat!(
            module_path!(),
            "::books_inherit_the_scene_style_and_keep_one_header"
        ),
        |t| {
            let ed = attach(
                t,
                PresetMode::Manual,
                copies::row(&["ChartTabs", "ExchangeBooks"]),
            );
            let mut chart = copies::charts(PresetMode::Manual)
                .entries
                .remove("ChartTabs~copy")
                .unwrap();
            let Some(BlockSettings::Chart(settings)) = &mut chart.settings else {
                panic!()
            };
            settings.tabs[0]
                .view
                .as_mut()
                .unwrap()
                .chart_graphics
                .book_kind = BookKind::Bars;
            ed.update(&mut t.cx, |e, cx| {
                e.apply(
                    EditOp::SetBlock {
                        name: "ChartTabs".into(),
                        entry: Box::new(chart),
                    },
                    cx,
                )
                .unwrap();
                e.select(Some("ExchangeBooks".into()), cx);
            });
            t.settle();
            let mut v = view(t);
            let initial = rect(&mut v, "editor-preview-ExchangeBooks");
            for edited in [false, true] {
                if edited {
                    click(&mut v, "editor-item-0");
                    t.settle();
                }
                let tab = rect(&mut v, "editor-tab-ExchangeBooks");
                let quick = rect(&mut v, "editor-quick");
                let mut end = tab.right();
                for id in [
                    "books-pair",
                    "books-order-size",
                    "books-switch",
                    "book-gear",
                ] {
                    let part = rect(&mut v, id);
                    assert!(
                        part.left() >= end && part.right() <= quick.left(),
                        "{id} {part:?}"
                    );
                    assert!(
                        part.top() >= tab.top() && part.bottom() <= tab.bottom(),
                        "{id} {part:?}"
                    );
                    end = part.right();
                }
                assert_eq!(rect(&mut v, "editor-preview-ExchangeBooks"), initial);
                assert_eq!(CHOICES.with_borrow(|values| values["book-kind"]), Some(0));
            }
        },
    );
}

/// A live untitled book keeps its controls once, moving them to the shared strip in a group.
#[test]
fn untitled_book_moves_its_header_between_body_and_tab_strip() {
    use moon_core::config::presets::sections::blocks::BlocksSection;
    run(
        concat!(
            module_path!(),
            "::untitled_book_moves_its_header_between_body_and_tab_strip"
        ),
        |t| {
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(
                "ExchangeBooks".into(),
                BlockEntry {
                    header: Some(false),
                    ..Default::default()
                },
            );
            let mut v = view(t);
            for grouped in [false, true, false] {
                let mut dock = copies::row(&["ExchangeBooks"]);
                if grouped {
                    dock.center = PresetNode::Tabs {
                        panels: vec!["ExchangeBooks".into(), "Orders".into()],
                        active: Some("ExchangeBooks".into()),
                    };
                }
                copies::choose(t, PresetMode::Manual, &dock, blocks.clone());
                t.settle();
                let toggle = rect(&mut v, "books-switch");
                let gear = rect(&mut v, "book-gear");
                assert!(toggle.right() <= gear.left());
                if grouped {
                    assert!(v.debug_bounds("books-local-header").is_none());
                } else {
                    let line = rect(&mut v, "books-local-header");
                    inside(line, toggle);
                    inside(line, gear);
                }
            }
        },
    );
}

/// A slot that cannot show any header must not lose 30 pixels of book content.
#[test]
fn compressed_book_uses_the_whole_slot_when_no_header_fits() {
    use moon_core::config::presets::Axis;
    run(
        concat!(
            module_path!(),
            "::compressed_book_uses_the_whole_slot_when_no_header_fits"
        ),
        |t| {
            let mut dock = copies::row(&[]);
            dock.center = PresetNode::Split {
                axis: Axis::Horizontal,
                fixed_px: None,
                children: (0..20)
                    .map(|i| {
                        (
                            PresetNode::Panel {
                                name: if i == 0 {
                                    "ExchangeBooks".into()
                                } else {
                                    format!("Orders~{i:04}")
                                },
                                bare: false,
                                fixed_px: None,
                            },
                            None,
                        )
                    })
                    .collect(),
            };
            attach(t, PresetMode::Manual, dock);
            let mut v = view(t);
            v.simulate_resize(size(px(1094.), px(606.)));
            t.settle();
            let block = rect(&mut v, "editor-block-ExchangeBooks");
            assert!(block.size.width < px(56.), "{block:?}");
            assert!(v.debug_bounds("editor-tab-ExchangeBooks").is_none());
            assert!(v.debug_bounds("books-switch").is_none());
            assert_eq!(rect(&mut v, "editor-preview-ExchangeBooks"), block);
        },
    );
}

/// A title-only edit must reach every live panel, including copies and the shared AUTO layer.
#[test]
fn installed_panels_follow_their_own_title_switch() {
    run(
        concat!(
            module_path!(),
            "::installed_panels_follow_their_own_title_switch"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
            });
            t.with_shell(|s, w, cx| {
                for &kind in BlockKind::ALL {
                    if matches!(kind, BlockKind::Chart | BlockKind::DetectsStrip) {
                        continue;
                    }
                    let block = BlockCx::first(kind, GROUP);
                    let name = block.name.clone();
                    let copy = BlockCx {
                        name: format!("{name}~copy"),
                        ..block.clone()
                    };
                    // The same factories build live panels when handed a live block context.
                    let panel = registry::build_preview(kind, &s.backend, &block, w, cx).panel;
                    let other = registry::build_preview(kind, &s.backend, &copy, w, cx).panel;
                    s.backend.update(cx, |b, _| {
                        let live = &mut b.presets.group_mut(GROUP).live_manual;
                        live.engine = None;
                        live.blocks.entries.insert(
                            name.clone(),
                            BlockEntry {
                                header: Some(false),
                                ..Default::default()
                            },
                        );
                        live.blocks.entries.insert(
                            copy.name.clone(),
                            BlockEntry {
                                header: Some(true),
                                ..Default::default()
                            },
                        );
                    });
                    assert!(panel.show_dock_header(cx), "legacy {name}");
                    s.backend.update(cx, |b, _| {
                        b.presets.group_mut(GROUP).live_manual.engine = Some(DockEngine::Editor);
                    });
                    assert!(!panel.show_dock_header(cx), "{name}");
                    assert!(other.show_dock_header(cx), "{name} copy");
                    s.backend.update(cx, |b, _| {
                        b.layout
                            .workspace_mode_by_group
                            .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                        b.presets.live_auto.engine = Some(DockEngine::Editor);
                        b.presets.live_auto.blocks.entries.insert(
                            copy.name.clone(),
                            BlockEntry {
                                header: Some(false),
                                ..Default::default()
                            },
                        );
                    });
                    assert!(!other.show_dock_header(cx), "AUTO {name} copy");
                    assert_eq!(
                        panel.show_dock_header(cx),
                        !matches!(kind, BlockKind::BtcMini | BlockKind::Buttons),
                        "AUTO {name}"
                    );
                    s.backend.update(cx, |b, _| {
                        b.layout
                            .workspace_mode_by_group
                            .insert(GROUP.into(), WorkspaceMode::Classic);
                    });
                }
            });
        },
    );
}
