//! A single mixed edit history crosses the journal, cancellation, installation and file transfer.

use super::*;
use crate::shell::presets::tests::windows::{secondary, separate};
use moon_core::config::{
    KeySlot, UiThemeMode,
    presets::{
        DockId, Preset, WindowsSection,
        actions::ButtonAction,
        edit::{
            EditView, Source, Target, WindowOp,
            bars::{BarOp, Source as Member},
        },
        library::{Button, Library, LibraryId, OwnBlock},
        sections::bars::{BarId, BarsSection},
        user,
    },
};

/// Retain placement identities and definitions separately to catch a changed link on replay.
#[derive(Clone, Debug, PartialEq)]
struct Scene {
    view: EditView,
    rows: BarsSection,
    look: LookSection,
    cards: BTreeMap<LibraryId, OwnBlock>,
}

impl Scene {
    /// Read the working copy only, including definitions that do not yet exist on disk.
    fn draft(t: &mut Terminal) -> Self {
        t.with_shell(|s, _, cx| {
            let d = &s.editing.as_ref().unwrap().read(cx).record.draft;
            Self {
                view: d.view().clone(),
                rows: serde_json::from_value(d.section("bars").unwrap().clone()).unwrap(),
                look: d.look(),
                cards: d
                    .own_entries(&s.backend.read(cx).presets.library)
                    .map(|(id, block)| (id, block.clone()))
                    .collect(),
            }
        })
    }

    /// Parse each stored section through its public reader, without the live workspace overlay.
    fn stored(p: &Preset, library: &Library) -> Self {
        Self {
            view: EditView::read(p.mode, &p.sections).unwrap(),
            rows: serde_json::from_value(p.sections["bars"].clone()).unwrap(),
            look: LookSection::from_sections(p.mode, &p.sections),
            cards: library.entries().map(|e| (e.id, e.block.clone())).collect(),
        }
    }

    /// Imported identities are local. Resolve each link at its actual position before comparing.
    fn resolved(&self) -> Value {
        let mut rows = json!(self.rows);
        for list in rows.as_object_mut().unwrap().values_mut() {
            for member in list.as_array_mut().unwrap() {
                if let Some(link) = member.get_mut("library") {
                    let id = serde_json::from_value::<LibraryId>(link.clone()).unwrap();
                    *link = json!(self.cards[&id]);
                }
            }
        }
        let mut blocks = json!(self.view.blocks);
        let link = blocks
            .pointer_mut("/entries/Tile/settings/library")
            .unwrap();
        let tile = serde_json::from_value::<LibraryId>(link.clone()).unwrap();
        *link = json!(self.cards[&tile]);
        json!([self.view.dock, self.view.windows, blocks, rows, self.look])
    }
}

/// Keep an immovable tab in each dock so transfer targets stay valid as other blocks move.
fn start(t: &mut Terminal) {
    act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
    edit(t, EditOp::Add(BlockKind::Orders));
    edit(t, EditOp::Add(BlockKind::Button));
    act(t, |s, _, c| {
        s.editing.as_ref().unwrap().update(c, |e, cx| {
            let id = e.record.draft.view().blocks.entries["Button"]
                .library_id()
                .unwrap();
            e.change_own(
                id,
                OwnBlock::Button(Button {
                    label: Some("Size".into()),
                    action: Some(ButtonAction::Key(KeySlot::OrderSize(4))),
                    ..Default::default()
                }),
                cx,
            );
        })
    });
    edit(
        t,
        EditOp::ButtonToRow {
            source: Source::Existing("Button".into()),
            row: BarId::Trading,
            index: 0,
        },
    );
    edit(t, EditOp::Add(BlockKind::Tile));
    edit(t, EditOp::Add(BlockKind::Buttons));
    let first = Scene::draft(t).rows.row(&BarId::Trading).unwrap()[0]
        .place()
        .clone();
    for source in [Member::Duplicate(first), Member::Add("header.clock")] {
        edit(
            t,
            EditOp::Bars(BarOp::Place {
                source,
                row: BarId::Panel("Buttons".into()),
                index: 0,
            }),
        );
    }
    edit(
        t,
        EditOp::Look(LookSection::new(Some(UiThemeMode::Graphite), Some(90))),
    );
    act(t, |s, _, c| {
        s.editing.as_ref().unwrap().update(c, |e, cx| {
            e.record
                .draft
                .apply_window(
                    WindowOp::Enable {
                        windows: WindowsSection {
                            main: None,
                            windows: vec![separate(71, &["Log"]), separate(72, &["News"])],
                        },
                        blocks: BlocksSection::default(),
                    },
                    e.area.gap,
                    0.9,
                )
                .unwrap();
            e.changed(cx);
        })
    });
}

/// Use a fixed seed so that a failure can be replayed at the same gesture.
fn walk(t: &mut Terminal) -> Vec<Scene> {
    let mut seed = 12673_u32;
    let mut pick = |limit: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % limit
    };
    let mut history = vec![Scene::draft(t)];
    let monitor = t.cx.update(|app| {
        crate::window::preset_window::geometry::monitors(app)
            .into_iter()
            .find(|m| m.primary)
            .unwrap()
    });
    for step in 0..24 {
        let before = history.last().unwrap();
        let children = &before.view.windows.as_ref().unwrap().windows;
        match step % 3 {
            0 => {
                let movable = before
                    .rows
                    .items()
                    .filter(|(_, item)| item.library_id().is_some() || item.key() == "header.clock")
                    .collect::<Vec<_>>();
                let (from, item) = movable[pick(movable.len())];
                let rows = [
                    BarId::Header,
                    BarId::Trading,
                    BarId::Chart,
                    BarId::Panel("Buttons".into()),
                ];
                let choices = rows.into_iter().filter(|r| r != from).collect::<Vec<_>>();
                let row = choices[pick(choices.len())].clone();
                let len = before.rows.row(&row).unwrap().len();
                let index = if row == BarId::Header {
                    3 + pick(len - 3)
                } else {
                    pick(len + 1)
                };
                edit(
                    t,
                    EditOp::Bars(BarOp::Place {
                        source: Member::Move(item.place().clone()),
                        row: row.clone(),
                        index,
                    }),
                );
                assert_eq!(
                    Scene::draft(t).rows.row(&row).unwrap()[index].place(),
                    item.place()
                );
            }
            1 => {
                let name = ["Tile", "Buttons"][pick(2)];
                let docks = [
                    (DockId::Main, "Orders", &before.view.dock),
                    (DockId::Window(children[0].id), "Log", &children[0].dock),
                    (DockId::Window(children[1].id), "News", &children[1].dock),
                ];
                let choices = docks
                    .into_iter()
                    .filter(|(_, _, dock)| !dock.panel_names().iter().any(|n| n == name))
                    .collect::<Vec<_>>();
                let (id, strip, _) = choices[pick(choices.len())];
                act(t, |s, _, c| {
                    s.editing.as_ref().unwrap().update(c, |e, cx| {
                        e.record.draft.open_window(id).unwrap();
                        e.apply(
                            EditOp::Place {
                                source: Source::Existing(name.into()),
                                target: Target::Tab {
                                    strip: strip.into(),
                                    index: 0,
                                },
                            },
                            cx,
                        )
                        .unwrap();
                        assert!(
                            e.record
                                .draft
                                .active_dock()
                                .panel_names()
                                .iter()
                                .any(|n| n == name)
                        );
                        e.record.draft.open_window(DockId::Main).unwrap();
                    })
                });
            }
            _ => {
                let id = children[pick(2)].id;
                let position = [20 + pick(88) as i32, 10 + pick(64) as i32];
                act(t, |s, _, c| {
                    s.editing.as_ref().unwrap().update(c, |e, cx| {
                        e.record
                            .draft
                            .apply_window(
                                WindowOp::Move {
                                    target: DockId::Window(id),
                                    monitor,
                                    position,
                                },
                                e.area.gap,
                                0.9,
                            )
                            .unwrap();
                        e.changed(cx);
                    })
                });
            }
        }
        let next = Scene::draft(t);
        assert_ne!(&next, before, "gesture {step}");
        history.push(next);
    }
    history
}

/// Undo and redo must replay the same slot and dock identities after reopening from disk.
fn replay<'a>(t: &mut Terminal, expected: impl IntoIterator<Item = &'a Scene>, redo: bool) {
    for frame in expected {
        act(t, |s, _, c| {
            s.editing.as_ref().unwrap().update(c, |e, cx| {
                if redo {
                    assert!(e.record.draft.can_redo());
                    e.redo(cx);
                } else {
                    assert!(e.record.draft.can_undo());
                    e.undo(cx);
                }
            })
        });
        assert_eq!(&Scene::draft(t), frame);
    }
}

/// Follow the committed selection into a fresh profile with no definitions or user files.
fn transfer(t: &mut Terminal, expected: &Scene) {
    let state = load(t);
    assert!(state.drafts.is_empty());
    assert_eq!(secondary(t).len(), 2);
    let id = state.active(GROUP, PresetMode::Manual);
    let saved = state.users.iter().find(|p| p.id == id).unwrap();
    let library = Library::load(&paths::blocks_path());
    assert_eq!(&Scene::stored(saved, &library), expected);
    // Duplicate forks a button. The file carries both identities and the separate tile.
    let originals = expected.rows.buttons().collect::<Vec<_>>();
    assert_eq!(originals.len(), 2);
    assert_ne!(originals[0], originals[1]);
    assert_eq!(expected.cards[&originals[0]], expected.cards[&originals[1]]);
    assert_eq!(expected.cards.len(), 3);
    let path = paths::cfg_dir().join("workspace.json");
    let counts = user::export_with_library(&path, saved, &library).unwrap();
    assert_eq!((counts.windows, counts.own), (2, 3));
    let (portable, widened) = user::read_import(&path).unwrap();
    assert!(widened.is_empty());
    let mut fresh = PresetState::default();
    let (copy, received) = fresh.prepare_import(portable, &[]).unwrap();
    assert_eq!(received, counts);
    assert_ne!(copy.id, id);
    let actual = Scene::stored(&copy, &fresh.library);
    assert!(
        actual
            .cards
            .keys()
            .all(|id| !expected.cards.contains_key(id))
    );
    // Import reuses matching content, preserving the two placements of the same button.
    assert_eq!(actual.cards.len(), 2);
    let ids = actual.rows.buttons().collect::<Vec<_>>();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    assert_eq!(actual.resolved(), expected.resolved());
}

/// The group map gets a new randomized iteration order on reload. Preserve every JSON
/// value, including the wire version, without treating key order as an edit.
fn journal() -> Value {
    serde_json::from_slice(&fs::read(paths::presets_state_path()).unwrap()).unwrap()
}

/// A parked redo branch and a subsequent Cancel must both preserve every live authority.
#[test]
fn mixed_rows_blocks_and_windows_survive_restart_cancel_done_and_transfer() {
    run(
        concat!(
            module_path!(),
            "::mixed_rows_blocks_and_windows_survive_restart_cancel_done_and_transfer"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                Default::default(),
            );
            drain(t);
            // The writer selects the journal version from the stored sections. Compare
            // two loads of that same profile, including the version and all stored values.
            t.backend.read_with(&t.cx, |b, _| assert!(b.presets.save()));
            let initial_state = load(t);
            t.backend
                .update(&mut t.cx, |b, _| b.presets = initial_state);
            let initial = live(t);
            let files = profile();
            let original = journal();
            start(t);
            let history = walk(t);
            let last = history.last().unwrap();
            let parked = history.len() - 7;
            replay(t, history[parked..history.len() - 1].iter().rev(), false);
            act(t, close);
            let state = load(t);
            assert_eq!(live(t), initial);
            // The input format describes the entire file just read, including the parked
            // draft's own blocks. No other live value may change during the restart.
            let mut resumed = initial.clone();
            resumed["state"]["format"] = json!(state.format);
            t.backend.update(&mut t.cx, |b, _| b.presets = state);
            assert_eq!(live(t), resumed);
            act(t, |s, w, c| open(s, Entry::Resume, w, c));
            assert_eq!(Scene::draft(t), history[parked]);
            replay(t, &history[parked + 1..], true);
            type_name(t, "Workspace");
            let kept = load(t).drafts.iter().next().unwrap().clone();
            assert_eq!(live(t), resumed);
            assert!(secondary(t).is_empty());
            act(t, cancel);
            let cancelled = load(t);
            assert!(cancelled.drafts.is_empty());
            assert_eq!(live(t), resumed);
            assert_eq!(profile(), files);
            assert_eq!(journal(), original);
            t.backend.update(&mut t.cx, |b, _| b.presets = cancelled);
            assert_eq!(live(t), initial);
            act(t, |s, w, c| assert!(restore(s, &kept, w, c)));
            assert_eq!(&Scene::draft(t), last);
            act(t, save);
            transfer(t, last);
        },
    );
}
