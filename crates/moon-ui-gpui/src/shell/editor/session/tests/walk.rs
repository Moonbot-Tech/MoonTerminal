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
    rows: Option<BarsSection>,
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
                rows: d
                    .section("bars")
                    .map(|v| serde_json::from_value(v.clone()).unwrap()),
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
            rows: Some(serde_json::from_value(p.sections["bars"].clone()).unwrap()),
            look: LookSection::from_sections(p.mode, &p.sections),
            cards: library.entries().map(|e| (e.id, e.block.clone())).collect(),
        }
    }

    /// The empty editor inherits rows until the first button is dragged onto a strip.
    fn rows(&self) -> &BarsSection {
        self.rows.as_ref().expect("explicit button rows")
    }

    /// Compare imported scenes by button and tile content because import can reuse library ids.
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
fn start(t: &mut Terminal) -> Vec<Scene> {
    act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
    let mut history = vec![Scene::draft(t)];
    edit(t, EditOp::Add(BlockKind::Orders));
    history.push(Scene::draft(t));
    edit(t, EditOp::Add(BlockKind::Button));
    history.push(Scene::draft(t));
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
    history.push(Scene::draft(t));
    edit(
        t,
        EditOp::ButtonToRow {
            source: Source::Existing("Button".into()),
            row: BarId::Trading,
            index: 0,
        },
    );
    history.push(Scene::draft(t));
    edit(t, EditOp::Add(BlockKind::Tile));
    history.push(Scene::draft(t));
    edit(t, EditOp::Add(BlockKind::Buttons));
    history.push(Scene::draft(t));
    let first = Scene::draft(t).rows().row(&BarId::Trading).unwrap()[0]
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
        history.push(Scene::draft(t));
    }
    edit(
        t,
        EditOp::Look(LookSection::new(Some(UiThemeMode::Graphite), Some(90))),
    );
    history.push(Scene::draft(t));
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
    history.push(Scene::draft(t));
    history
}

/// A link follows a rename. A duplicate keeps its own definition. Removing one
/// placement leaves the other live, while a card deletion removes its last placement.
fn own_step(t: &mut Terminal, before: &Scene, phase: usize, pick: &mut impl FnMut(usize) -> usize) {
    let places = before
        .view
        .panel_names()
        .into_iter()
        .filter_map(|name| {
            let id = before.view.blocks.entries.get(&name)?.library_id()?;
            matches!(before.cards[&id], OwnBlock::Button(_)).then_some((name, id))
        })
        .collect::<Vec<_>>();
    let linked = || {
        places
            .iter()
            .filter(|(_, key)| places.iter().filter(|(_, other)| key == other).count() == 2)
            .collect::<Vec<_>>()
    };
    match phase % 8 {
        0 => {
            assert!(places.is_empty());
            edit(t, EditOp::Add(BlockKind::Button));
        }
        1 | 4 => {
            let id = if phase % 8 == 1 {
                places[0].1
            } else {
                linked()[0].1
            };
            let block = OwnBlock::Button(Button {
                label: Some(format!("Choice {phase}")),
                action: Some(ButtonAction::Key(KeySlot::OrderSize(pick(6)))),
                ..Default::default()
            });
            act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .update(c, |e, cx| e.change_own(id, block.clone(), cx))
            });
            let after = Scene::draft(t);
            assert_eq!(after.cards[&id], block);
            for (_, other) in places.iter().filter(|(_, key)| *key != id) {
                assert_eq!(after.cards[other], before.cards[other]);
            }
        }
        2 => {
            edit(t, EditOp::Link(BlockKind::Button, places[0].1));
            assert_eq!(Scene::draft(t).cards, before.cards);
        }
        3 => {
            assert_eq!(linked().len(), 2);
            edit(t, EditOp::Duplicate(places[pick(2)].0.clone()));
            let after = Scene::draft(t);
            assert_eq!(after.cards.len(), before.cards.len() + 1);
            let (_, copy) = after
                .cards
                .iter()
                .find(|&(id, _)| !before.cards.contains_key(id))
                .unwrap();
            assert_eq!(*copy, before.cards[&places[0].1]);
        }
        5 => {
            let name = linked()[pick(2)].0.clone();
            edit(t, EditOp::Remove(name));
            assert_eq!(Scene::draft(t).cards, before.cards);
        }
        _ => {
            let id = places[pick(places.len())].1;
            act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .update(c, |e, cx| e.delete_own(id, cx))
            });
            assert!(!Scene::draft(t).cards.contains_key(&id));
        }
    }
}

/// Randomize the order of the five kinds of gesture, preserving the prerequisites of each card.
#[derive(Clone, Copy)]
enum Gesture {
    Row,
    Block,
    Window,
    Card,
    Look,
}

/// Recreate every gesture from the seed printed before editing.
fn walk(t: &mut Terminal, mut seed: u32) -> Vec<Scene> {
    let mut pick = |limit: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % limit
    };
    let mut history = start(t);
    let monitor = t.cx.update(|app| {
        crate::window::preset_window::geometry::monitors(app)
            .into_iter()
            .find(|m| m.primary)
            .unwrap()
    });
    // Two complete card lifecycles, two resets to inheritance and a final explicit look.
    // Keep the entire walk inside the editor's 64-step history, including setup.
    use Gesture::*;
    let mut gestures = [Row, Block, Window, Card, Card, Look].repeat(8);
    let mut card = 0;
    let mut look = 0;
    for step in 0..gestures.len() {
        let before = history.last().unwrap();
        let children = &before.view.windows.as_ref().unwrap().windows;
        match gestures.swap_remove(pick(gestures.len())) {
            Card => {
                own_step(t, before, card, &mut pick);
                card += 1;
            }
            Look => {
                let setting = match look % 3 {
                    0 => {
                        let theme =
                            [UiThemeMode::Dark, UiThemeMode::Obsidian, UiThemeMode::Light][pick(3)];
                        LookSection::new(Some(theme), before.look.scale())
                    }
                    1 => LookSection::new(before.look.theme(), Some([80, 100, 110, 125][pick(4)])),
                    _ => LookSection::default(),
                };
                edit(t, EditOp::Look(setting));
                assert_eq!(Scene::draft(t).look, setting);
                look += 1;
            }
            Row => {
                let movable = before
                    .rows()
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
                let len = before.rows().row(&row).unwrap().len();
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
                    Scene::draft(t).rows().row(&row).unwrap()[index].place(),
                    item.place()
                );
            }
            Block => {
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
            Window => {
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
                                f32::from(before.look.scale().unwrap_or(100)) / 100.,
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
    let originals = expected.rows().buttons().collect::<Vec<_>>();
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
    let ids = actual.rows().buttons().collect::<Vec<_>>();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    assert_eq!(actual.resolved(), expected.resolved());
}

/// Park in the middle, cross the beginning and the end, then cancel every change on disk.
fn round(t: &mut Terminal, seed: u32, commit: bool) {
    println!("workspace walk seed {seed}");
    let initial_state = load(t);
    t.backend
        .update(&mut t.cx, |b, _| b.presets = initial_state);
    let initial = live(t);
    let files = profile(t);
    let original = fs::read(paths::presets_state_path()).unwrap();
    let history = walk(t, seed);
    let last = history.last().unwrap();
    let parked = history.len() / 2;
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
    replay(t, history[..parked].iter().rev(), false);
    t.with_shell(|s, _, cx| {
        let start = &s.editing.as_ref().unwrap().read(cx).record.draft;
        assert!(!start.can_undo() && !start.is_changed());
    });
    replay(t, &history[1..], true);
    t.with_shell(|s, _, cx| assert!(!s.editing.as_ref().unwrap().read(cx).record.draft.can_redo()));
    assert_profile(t, &files);
    type_name(t, "Workspace");
    let kept = load(t).drafts.iter().next().unwrap().clone();
    assert_eq!(live(t), resumed);
    assert!(secondary(t).is_empty());
    act(t, cancel);
    let cancelled = load(t);
    assert!(cancelled.drafts.is_empty());
    assert_eq!(live(t), resumed);
    assert_profile(t, &files);
    assert!(
        fs::read(paths::presets_state_path()).unwrap() == original,
        "presets.json changed after Cancel"
    );
    t.backend.update(&mut t.cx, |b, _| b.presets = cancelled);
    assert_eq!(live(t), initial);
    if !commit {
        return;
    }
    act(t, |s, w, c| assert!(restore(s, &kept, w, c)));
    assert_eq!(&Scene::draft(t), last);
    act(t, save);
    transfer(t, last);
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
            // The synthetic roster here contains one group. Exclude the harness's empty
            // peer so random HashMap order cannot change the journal bytes on restart.
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.groups.remove(PEER);
                assert!(b.presets.save());
            });
            for seed in [12673, 90831, 421107] {
                round(t, seed, seed == 421107);
            }
        },
    );
}
