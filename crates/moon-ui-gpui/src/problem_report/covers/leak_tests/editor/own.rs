//! User captions are private in the actual body, inspector, input and library.

use super::*;
use moon_core::config::presets::{
    actions::{ButtonAction, WindowAction},
    edit::{Area, EditOp, Source, Target},
    ids::BlockKind,
    library::{Button, Figure, Library, OwnBlock, Tile},
    sections::blocks::{BlockSettings, TableCores},
};

/// Use matching fixtures in the live dock and the draft to check both sources of private labels.
fn block(kind: BlockKind, suffix: char) -> OwnBlock {
    match kind {
        BlockKind::Button => OwnBlock::Button(Button {
            action: Some(ButtonAction::Window(WindowAction::Analytics)),
            label: Some(format!("BTN_{suffix}")),
            ..Default::default()
        }),
        BlockKind::Tile => OwnBlock::Tile(Tile {
            title: Some(format!("TILE_{suffix}")),
            figure: Figure::FreeBalance,
            ..Default::default()
        }),
        _ => panic!("unexpected own block {kind:?}"),
    }
}

/// Instantiate the registered live panel with a user caption and a varying balance.
pub(in super::super) fn seed(b: &mut crate::Backend, name: &str, suffix: char) {
    let kind = if name == "Tile" {
        BlockKind::Tile
    } else {
        BlockKind::Button
    };
    b.layout
        .workspace_mode_by_group
        .insert(GROUP.into(), WorkspaceMode::Classic);
    let wallet = &mut b.session.store_mut().core_mut(1).unwrap().assets.global;
    wallet.usd_rate_known = true;
    wallet.free_usdt = if suffix == 'A' { 41.25 } else { 42.25 };
    let library = std::sync::Arc::make_mut(&mut b.presets.library)
        .add(block(kind, suffix))
        .unwrap();
    let live = &mut b.presets.group_mut(GROUP).live_manual;
    live.engine = Some(DockEngine::Editor);
    let entry = live.blocks.entries.entry(name.to_owned()).or_default();
    entry.settings = Some(if kind == BlockKind::Tile {
        BlockSettings::Tile { library }
    } else {
        BlockSettings::Button { library }
    });
}

/// Independent data cases for the editor and its selected preview.
#[derive(Clone, Copy, Debug)]
enum Balance {
    Complete,
    Excluded,
    Partial,
    Stale,
}

/// Resume provisional entries, so the fixtures also detect a renderer falling back to live data.
fn resumed(
    selected: Option<&'static str>,
    balance: Balance,
    window: &mut Window,
    cx: &mut App,
) -> Surface {
    let backend = fixtures::backend_with_cores(3, cx);
    backend.update(cx, |b, _| {
        b.opening_group_windows.insert(GROUP.into());
        *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
        for id in 1..=3 {
            let wallet = &mut b.session.store_mut().core_mut(id).unwrap().assets.global;
            wallet.usd_rate_known = true;
            wallet.free_usdt = 11111. * id as f64 + 0.25;
        }
        if matches!(balance, Balance::Partial) {
            // The tile names all three cores, but only two belong to this workspace.
            b.config.servers[2].workspace_membership =
                moon_core::config::WorkspaceMembership::AutoOnly;
        } else if !matches!(balance, Balance::Complete) {
            b.session
                .store_mut()
                .core_mut(3)
                .unwrap()
                .apply(moon_core::feed::FeedMsg::Status(
                    moon_core::feed::ConnStatus::Disconnected,
                ));
            if matches!(balance, Balance::Excluded) {
                b.config.servers[2].total_mode = moon_core::config::TotalMode::Exclude;
            }
        }
    });
    let tree = PresetTopology {
        engine: Some(DockEngine::Editor),
        ..Default::default()
    };
    let mut kept = crate::problem_report::work::tests::pending_preset(
        GROUP,
        Sections::from([("manual_dock".into(), json!(tree))]),
    );
    let draft = &mut std::sync::Arc::make_mut(&mut kept.record).draft;
    for kind in [BlockKind::Button, BlockKind::Tile] {
        let placed = draft
            .apply(
                EditOp::Add(kind),
                Area {
                    size: [2000., 640.],
                    gap: 8.,
                },
            )
            .unwrap();
        let id = draft.view().blocks.entries[&placed.name]
            .library_id()
            .unwrap();
        let mut own = block(kind, 'A');
        if let OwnBlock::Tile(tile) = &mut own
            && matches!(balance, Balance::Partial)
        {
            tile.cores = TableCores::Uids(vec![1, 2, 3]);
        }
        draft.change_own(&Library::default(), id, own).unwrap();
    }
    let area = Area {
        size: [2000., 640.],
        gap: 8.,
    };
    let mut tile = draft.view().blocks.entries["Tile"].clone();
    tile.header = Some(true);
    draft
        .apply(
            EditOp::SetBlock {
                name: "Tile".into(),
                entry: Box::new(tile),
            },
            area,
        )
        .unwrap();
    draft
        .apply(
            EditOp::Place {
                source: Source::New(BlockKind::Log),
                target: Target::Tab {
                    strip: "Button".into(),
                    index: 1,
                },
            },
            area,
        )
        .unwrap();
    assert!(draft.show("Button"));
    backend.update(cx, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
    });
    let shell = cx.new(|cx| {
        Shell::new(
            backend.clone(),
            GROUP.into(),
            None,
            0.,
            Default::default(),
            window,
            cx,
        )
    });
    backend.update(cx, |b, _| {
        b.opening_group_windows.remove(GROUP);
        b.group_windows
            .insert(GROUP.into(), window.window_handle().downcast().unwrap());
        b.presets.drafts.put(kept);
        b.persist_allowed = true;
        b.presets_writable = true;
    });
    cx.observe_new::<Editor>(move |editor, _, cx| editor.select(selected.map(str::to_owned), cx))
        .detach();
    shell.update(cx, |s, cx| {
        session::open(s, session::Entry::Resume, window, cx)
    });
    backend.update(cx, |b, _| b.persist_allowed = false);
    assert!(gate::is_edited(backend.read(cx), window.window_handle()));
    Surface::Shell(shell)
}

/// Do not accept an empty capture as evidence. Verify each sensitive glyph's own rectangle.
#[test]
fn own_captions_are_covered_on_the_scene_and_selected_form() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::own_captions_are_covered_on_the_scene_and_selected_form"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                for scale in [1., 1.5, 2.] {
                    for selected in [None, Some("Button"), Some("Tile")] {
                        let frame =
                            draw(scale, |w, cx| resumed(selected, Balance::Complete, w, cx));
                        for (token, name) in [("BTN_A", "Button"), ("TILE_A", "Tile")] {
                            assert!(
                                frame.glyphs.iter().any(|g| g.text.as_ref() == name
                                    && (g.edges[0] as f32) < (2400. - 312.) * scale),
                                "{scale} no public {name} in the armed header or tab strip"
                            );
                            let glyphs = frame
                                .glyphs
                                .iter()
                                .filter(|g| g.text.contains(token))
                                .collect::<Vec<_>>();
                            assert!(
                                glyphs
                                    .iter()
                                    .any(|g| (g.edges[0] as f32) < (2400. - 312.) * scale),
                                "{scale} {selected:?} no {name} in the scene"
                            );
                            if selected == Some(name) {
                                assert!(
                                    glyphs
                                        .iter()
                                        .any(|g| g.edges[0] as f32 >= (2400. - 312.) * scale),
                                    "{scale} no {name} in the selected inspector"
                                );
                            }
                            for glyph in glyphs {
                                assert!(
                                    frame.covers(glyph),
                                    "{scale} {selected:?} exposed {glyph:?}"
                                );
                            }
                        }
                    }
                }
            });
        },
    );
}

/// Separate opted-out totals from incomplete data on the scene and in the inspector.
#[test]
fn measured_tile_amounts_and_coverage_are_rendered_and_redacted() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::measured_tile_amounts_and_coverage_are_rendered_and_redacted"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                for (state, amount, warning) in [
                    (Balance::Complete, Some("66666.75"), None),
                    (Balance::Excluded, Some("33333.50"), None),
                    (Balance::Partial, Some("33333.50"), Some("Data 2/3")),
                    (Balance::Stale, None, Some("Stale data")),
                ] {
                    let frame = draw(2., |w, cx| resumed(Some("Tile"), state, w, cx));
                    if matches!(state, Balance::Excluded) {
                        assert!(!frame.glyphs.iter().any(|g| g.text.contains("Data 2/3")));
                    }
                    for token in amount.into_iter().chain(warning) {
                        let glyphs: Vec<_> = frame
                            .glyphs
                            .iter()
                            .filter(|g| g.text.contains(token))
                            .collect();
                        assert!(
                            glyphs.iter().any(|g| g.edges[0] < 4176)
                                && glyphs.iter().any(|g| g.edges[0] >= 4176),
                            "{state:?} missing {token} on scene or inspector"
                        );
                        assert!(
                            glyphs.into_iter().all(|glyph| frame.covers(glyph)),
                            "{state:?} exposed {token}"
                        );
                    }
                    if amount.is_none() {
                        assert!(!frame.glyphs.iter().any(|g| g.text.contains("66666.75") || g.text.contains("33333.50")));
                    }
                }
            });
        },
    );
}
