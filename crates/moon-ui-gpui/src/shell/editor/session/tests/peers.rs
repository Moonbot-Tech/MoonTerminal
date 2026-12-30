//! Order guards, sibling projection and the distinction between mode and identity.
use super::*;
use moon_core::config::presets::sections::blocks::BlockEntry;

mod auto;

/// Visiting a strip keeps a local override out of the named file, including on an old dock.
#[test]
fn manual_tab_visit_only_changes_the_visiting_window() {
    run(
        concat!(
            module_path!(),
            "::manual_tab_visit_only_changes_the_visiting_window"
        ),
        |t| {
            use moon_core::config::presets::{PresetNode, PresetTopology, user};
            let mode = PresetMode::Manual;
            let tree = PresetTopology {
                center: PresetNode::Tabs {
                    panels: vec!["Orders".into(), "Log".into()],
                    active: Some("Orders".into()),
                },
                ..Default::default()
            };
            let id = copies::choose(t, mode, &tree, BlocksSection::default());
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            let file = user::file(&paths::user_presets_dir(), &id).unwrap();
            let original = fs::read(&file).unwrap();
            t.backend.update(&mut t.cx, |b, c| {
                b.edit_block(GROUP, "Orders", |entry| entry.header = Some(false), c);
            });
            t.settle();
            for (name, changed) in [("Orders", false), ("Log", true)] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                act(t, |s, _, c| {
                    s.editing.as_ref().unwrap().update(c, |e, c| {
                        assert_eq!(e.record.draft.show(name), changed);
                        assert!(!e.record.draft.is_changed());
                        e.changed(c);
                    });
                });
                act(t, save);
                let state = load(t);
                assert!(state.drafts.is_empty());
                assert_eq!(fs::read(&file).unwrap(), original);
                assert!(!state.groups[PEER].pending_manual_apply);
                let visible = |s: &mut Shell, _: &mut Window, c: &mut Context<Shell>| {
                    let PresetNode::Tabs { active, .. } = s.preset_pixels(c).0.center else {
                        panic!("expected strip")
                    };
                    active.unwrap()
                };
                assert_eq!(act(t, visible), name);
                assert_eq!(peer(t, visible), "Orders");
                if changed {
                    let restored = state.resolved(GROUP, &id, |_| Default::default());
                    assert_eq!(restored["manual_dock"]["center"]["active"], name);
                    assert!(restored["manual_dock"].get("engine").is_none());
                }
            }
        },
    );
}

/// A restored click must not resurrect a comparison closed on the live strip during a restart.
fn resume_after_tab_close(t: &mut Terminal, own: bool) {
    use moon_core::config::presets::sections::blocks::BlockSettings;
    let host = "ChartTabs";
    let id = if own {
        let mut blocks = BlocksSection::default();
        blocks.entries.insert(host.into(), chart_entry(100003));
        copies::choose(
            t,
            PresetMode::Manual,
            &copies::row(&[host, "Orders"]),
            blocks,
        )
    } else {
        let id = PresetId::builtin("scalping");
        t.choose(&id);
        t.backend.update(&mut t.cx, |b, c| {
            b.edit_block(GROUP, host, |entry| *entry = chart_entry(100003), c);
        });
        t.settle();
        id
    };
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    edit(
        t,
        EditOp::SetBlock {
            name: "Orders".into(),
            entry: Box::new(BlockEntry {
                header: Some(false),
                ..Default::default()
            }),
        },
    );
    act(t, |s, _, c| {
        s.editing.as_ref().unwrap().update(c, |e, c| {
            assert!(e.record.draft.show_chart(host, "set"));
            e.changed(c);
        });
    });
    let persisted = load(t);
    act(t, |s, w, c| {
        close(s, w, c);
        s.backend.update(c, |b, c| {
            b.presets = persisted;
            // The live strip writes its remaining membership through edit_block.
            b.edit_block(
                GROUP,
                host,
                |entry| {
                    let Some(BlockSettings::Chart(chart)) = &mut entry.settings else {
                        panic!()
                    };
                    assert_eq!(chart.tabs.len(), 2);
                    chart.tabs.retain(|tab| tab.id != "set");
                    chart.shown = Some("main".into());
                },
                c,
            );
        });
    });
    act(t, |s, w, c| {
        assert!(interrupted(s, s.backend.read(c)).is_some());
        open(s, Entry::Current, w, c);
        let draft = &s.editing.as_ref().unwrap().read(c).record.draft;
        let Some(BlockSettings::Chart(chart)) = &draft.view().blocks.entries[host].settings else {
            panic!()
        };
        assert_eq!(chart.shown.as_deref(), Some("set"));
    });
    act(t, save);
    let saved = load(t);
    assert!(saved.drafts.is_empty());
    let blocks = &saved.resolved(GROUP, &id, |_| Default::default())["blocks"];
    let chart = &blocks["entries"][host]["settings"];
    assert_eq!(chart["shown"], "main");
    assert_eq!(chart["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(blocks["entries"]["Orders"]["header"], false);
    t.with_shell(|s, _, c| {
        assert!(s.editing.is_none());
        assert_eq!(
            s.backend.read(c).block(GROUP, "Orders").unwrap().header,
            Some(false)
        );
    });
    t.cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    t.cx.run_until_parked();
}

/// A stale selection must not prevent validation of a rewritten user file.
#[test]
fn closed_comparison_does_not_block_own_save() {
    run(
        concat!(
            module_path!(),
            "::closed_comparison_does_not_block_own_save"
        ),
        |t| resume_after_tab_close(t, true),
    );
}

/// One stale tab must not invalidate all the remembered changes of a factory preset.
#[test]
fn closed_comparison_keeps_shipped_edits() {
    run(
        concat!(module_path!(), "::closed_comparison_keeps_shipped_edits"),
        |t| resume_after_tab_close(t, false),
    );
}

/// Give each group its own comparison address and view on the same host.
fn chart_entry(number: u32) -> BlockEntry {
    use moon_core::config::presets::sections::{
        blocks::{BlockSettings, CoinRef, CoreRef},
        chart_tabs::TabKind,
    };
    let mut entry = copies::charts(PresetMode::Auto)
        .entries
        .remove("ChartTabs")
        .unwrap();
    let Some(BlockSettings::Chart(chart)) = &mut entry.settings else {
        panic!()
    };
    let mut tab = chart.tabs[0].clone();
    tab.kind = TabKind::Custom;
    tab.id = "set".into();
    tab.core = CoreRef::All;
    tab.coin = CoinRef::Stack;
    tab.set = Some(number);
    tab.view.as_mut().unwrap().candle_view.tf_min = if number == 100003 { 15 } else { 5 };
    chart.tabs.push(tab);
    entry
}

/// A pre-existing portable comparison remains editable even if another local strip
/// owns its number. A new claim on a second occupied number must still fail.
#[test]
fn existing_foreign_comparison_allows_candles_but_not_another_taken_set() {
    use crate::persistence::chart_persist::ChartTabSpec;
    use moon_core::config::{ChartBucket, presets::sections::blocks::BlockSettings};
    run(
        concat!(
            module_path!(),
            "::existing_foreign_comparison_allows_candles_but_not_another_taken_set"
        ),
        |t| {
            let host = "ChartTabs~copy";
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(host.into(), chart_entry(100003));
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", host]),
                blocks,
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            t.backend.update(&mut t.cx, |b, _| {
                for number in [100003, 100004] {
                    let mut spec = ChartTabSpec::new(GROUP.into(), number, ChartBucket::Shared);
                    spec.custom_coins = Some(vec![(1, MARKET.into())]);
                    b.chart_specs.push(spec);
                }
            });
            act(t, |s, _, cx| {
                let editor = s.editing.as_ref().unwrap().clone();
                editor.update(cx, |e, cx| {
                    let mut entry = e.record.draft.view().blocks.entries[host].clone();
                    let Some(BlockSettings::Chart(chart)) = &mut entry.settings else {
                        panic!("missing chart")
                    };
                    let set = chart.tabs.iter_mut().find(|t| t.id == "set").unwrap();
                    set.view.as_mut().unwrap().candle_view.tf_min = 60;
                    let update = |entry| EditOp::SetBlock {
                        name: host.into(),
                        entry: Box::new(entry),
                    };
                    e.apply(update(entry.clone()), cx).expect("change candles");
                    assert_eq!(e.record.draft.view().blocks.entries[host], entry);
                    assert_eq!(
                        e.apply(update(chart_entry(100004)), cx),
                        Err(Refusal::Invalid)
                    );
                    assert_eq!(e.record.draft.view().blocks.entries[host], entry);
                });
            });
            act(t, cancel);
        },
    );
}

/// A MANUAL peer can take the proposed AUTO address before Done. Neither copy can replace it.
#[test]
fn copying_a_comparison_rechecks_every_destination_at_save() {
    run(
        concat!(
            module_path!(),
            "::copying_a_comparison_rechecks_every_destination_at_save"
        ),
        |t| {
            use crate::persistence::chart_persist::{self, ChartTabSpec};
            use moon_core::config::ChartBucket;
            let host = "ChartTabs";
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c))
            });
            t.settle();
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(host.into(), chart_entry(100000));
            let id = copies::choose(t, PresetMode::Auto, &copies::row(&[host]), blocks);
            let spec = |group: &str, number, core, market: &str| {
                let mut s = ChartTabSpec::new(group.into(), number, ChartBucket::Shared);
                s.custom_coins = Some(vec![(core, market.into())]);
                s
            };
            t.backend.update(&mut t.cx, |b, _| {
                b.chart_specs.retain(|s| s.num != 100000);
                b.chart_specs.extend([
                    spec(GROUP, 100000, 1, MARKET),
                    spec(PEER, 100000, 11, MARKET),
                    spec(PEER, 100001, 11, "XBETAUSDT"),
                ]);
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let (copy, proposed) = act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    let landing = e.apply(EditOp::Duplicate(host.into()), c).expect("copy");
                    let copies = e.record.draft.sections().copy_sets;
                    assert_eq!(copies.len(), 1);
                    assert_eq!(copies[0].0, 100000);
                    (landing.name, copies[0].1)
                })
            });
            assert!(proposed > 100001);
            t.backend.update(&mut t.cx, |b, _| {
                b.chart_specs.push(spec(PEER, proposed, 11, "XGAMMAUSDT"))
            });
            let issued = t.with_shell(|s, w, c| {
                save(s, w, c);
                let b = s.backend.read(c);
                assert!(b.persistence.borrow().committing());
                let live = b.preset_charts[GROUP].named(host).unwrap();
                live.update(c, |strip, c| strip.allocate_live_number(c))
                    .unwrap()
            });
            let saved = load(t);
            assert!(saved.drafts.is_empty());
            let sections = &saved.users.iter().find(|p| p.id == id).unwrap().sections;
            let tabs = sections["auto_blocks"]["entries"][&copy]["settings"]["tabs"]
                .as_array()
                .unwrap();
            let copied_tab = tabs
                .iter()
                .find(|tab| tab["kind"] == "custom")
                .expect("copied comparison");
            assert_ne!(
                copied_tab["id"], "set",
                "a copied tab needs its own identity"
            );
            let installed = copied_tab["set"].as_u64().unwrap() as u32;
            assert!(installed > proposed);
            assert_ne!(
                issued, installed,
                "the live strip claimed a staged comparison"
            );
            let specs = chart_persist::load_all();
            for (group, core) in [(GROUP, 1), (PEER, 11)] {
                let copy_spec = specs
                    .iter()
                    .find(|s| s.group == group && s.num == installed)
                    .unwrap();
                assert_eq!(copy_spec.host, copy);
                assert_eq!(
                    copy_spec.tab,
                    copied_tab["id"].as_str().expect("copied tab id")
                );
                assert_eq!(copy_spec.custom_coins, Some(vec![(core, MARKET.into())]));
            }
            for (number, market) in [(100001, "XBETAUSDT"), (proposed, "XGAMMAUSDT")] {
                let original = specs
                    .iter()
                    .find(|s| s.group == PEER && s.num == number)
                    .unwrap();
                assert_eq!(original.custom_coins, Some(vec![(11, market.into())]));
            }
            // Both the original and the copy outlive their strip until the order-book gate expires.
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(6));
            t.cx.run_until_parked();
        },
    );
}

/// A tab click is local even when the editor also changes another block.
fn navigate_chart(t: &mut Terminal, local: bool, edit_orders: bool) {
    use moon_core::config::presets::sections::blocks::BlockSettings;
    t.open_peer(PEER, SIZE);
    t.backend.update(&mut t.cx, |b, c| {
        for group in [GROUP, PEER] {
            assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c));
        }
    });
    t.settle();
    let host = "ChartTabs";
    let mut shared = BlocksSection::default();
    shared.entries.insert(host.into(), chart_entry(100001));
    let id = copies::choose(t, PresetMode::Auto, &copies::row(&[host, "Orders"]), shared);
    if local {
        t.backend.update(&mut t.cx, |b, c| {
            for (g, n) in [(GROUP, 100003), (PEER, 100005)] {
                b.presets
                    .group_mut(g)
                    .live_auto
                    .blocks
                    .entries
                    .insert(host.into(), chart_entry(n));
            }
            c.notify();
        });
        t.settle();
    }
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    act(t, |s, _, c| {
        s.editing.as_ref().unwrap().update(c, |e, c| {
            assert!(e.record.draft.show_chart(host, "set"));
            e.changed(c);
        })
    });
    if edit_orders {
        edit(
            t,
            EditOp::SetBlock {
                name: "Orders".into(),
                entry: Box::new(BlockEntry {
                    header: Some(false),
                    ..Default::default()
                }),
            },
        );
    }
    t.with_shell(save);
    let state = load(t);
    assert!(state.drafts.is_empty());
    let mut expected = chart_entry(if local { 100003 } else { 100001 });
    let Some(BlockSettings::Chart(chart)) = &mut expected.settings else {
        panic!()
    };
    chart.shown = Some("set".into());
    let peer = local.then(|| chart_entry(100005));
    for (group, want) in [(GROUP, Some(&expected)), (PEER, peer.as_ref())] {
        t.backend.read_with(&t.cx, |b, _| {
            assert_eq!(
                b.presets.groups[group].live_auto.blocks.entries.get(host),
                want,
                "live {group}"
            );
            assert_eq!(
                b.presets
                    .resolved(group, &id, |_| Default::default())
                    .get("blocks")
                    .and_then(|v| v["entries"].get(host))
                    .cloned(),
                want.map(|e| json!(e)),
                "remembered {group}"
            );
        });
        let saved = state.resolved(group, &id, |_| Default::default());
        assert_eq!(
            saved
                .get("blocks")
                .and_then(|v| v["entries"].get(host))
                .cloned(),
            want.map(|e| json!(e)),
            "restart {group}"
        );
        assert_eq!(
            saved["auto_blocks"]["entries"][host],
            json!(chart_entry(100001))
        );
    }
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    expected.header = Some(false);
    edit(
        t,
        EditOp::SetBlock {
            name: host.into(),
            entry: Box::new(expected.clone()),
        },
    );
    t.with_shell(save);
    let state = load(t);
    for group in [GROUP, PEER] {
        let saved = state.resolved(group, &id, |_| Default::default());
        assert!(
            saved
                .get("blocks")
                .and_then(|v| v["entries"].get(host))
                .is_none()
        );
        assert_eq!(saved["auto_blocks"]["entries"][host], json!(expected));
    }
    // Both inactive comparison stacks are retained until their order-book timers fire.
    t.cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    t.cx.run_until_parked();
}

/// Preserve both local overrides across a navigation-only save.
#[test]
fn local_chart_navigation() {
    run(concat!(module_path!(), "::local_chart_navigation"), |t| {
        navigate_chart(t, true, false)
    });
}

/// A shared edit of Orders cannot promote the navigated chart.
#[test]
fn chart_navigation_and_orders_edit() {
    run(
        concat!(module_path!(), "::chart_navigation_and_orders_edit"),
        |t| navigate_chart(t, true, true),
    );
}

/// Opening a shared tab creates an override for the initiator alone.
#[test]
fn shared_chart_navigation() {
    run(concat!(module_path!(), "::shared_chart_navigation"), |t| {
        navigate_chart(t, false, false)
    });
}

/// Both windows must have a server in their group for a workspace-mode switch to be admitted.
fn run(test: &str, check: fn(&mut Terminal)) {
    run_with_groups(test, true, check);
}

/// Drive the real sibling window and deliver all queued workspace updates.
pub(super) fn peer<R>(
    t: &mut Terminal,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
) -> R {
    let (shell, handle) = t.peer.as_ref().expect("peer");
    let result = AnyWindowHandle::from(*handle)
        .update(&mut t.cx, |_, w, c| shell.update(c, |s, c| f(s, w, c)))
        .unwrap();
    t.settle();
    result
}

/// A personal baseline and its history belong to one window even when both use the same id.
#[test]
fn personal_windows_resume_both_histories_after_startup() {
    run(
        concat!(
            module_path!(),
            "::personal_windows_resume_both_histories_after_startup"
        ),
        |t| {
            use moon_core::config::presets::{Sections, state::DockBasis};
            t.open_peer(PEER, SIZE);
            t.backend.update(&mut t.cx, |b, _| {
                for (group, panel) in [(GROUP, "Orders"), (PEER, "Assets")] {
                    b.presets.baselines.entry(group.into()).or_default().insert(
                        MINE_MANUAL.into(),
                        Sections::from([("manual_dock".into(), json!(copies::row(&[panel])))]),
                    );
                    let local = b.presets.group_mut(group);
                    local.active_manual = MINE_MANUAL.into();
                    local.manual_basis = DockBasis::Host;
                }
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            peer(t, |s, w, c| {
                open(s, Entry::Current, w, c);
                assert!(
                    !s.editing
                        .as_ref()
                        .expect("independent editor")
                        .read(c)
                        .record
                        .draft
                        .can_undo()
                );
            });
            act(t, close);
            peer(t, close);
            drain(t);
            t.backend.update(&mut t.cx, |b, _| {
                let loaded = crate::startup::boot::load_presets(
                    &[GROUP.into(), PEER.into()],
                    &mut b.layout,
                    &b.dock_states,
                    None,
                    &b.detects_view,
                    &b.chart_specs,
                    &b.detached,
                    false,
                );
                assert_eq!(loaded.state.drafts.iter().count(), 2);
                for draft in loaded.state.drafts.iter() {
                    assert!(
                        valid_draft(&loaded.state, draft),
                        "migrated baseline for {:?}",
                        draft.group
                    );
                }
                b.presets = loaded.state;
            });
            peer(t, |s, w, c| {
                open(s, Entry::Resume, w, c);
                assert!(!s.editing.as_ref().unwrap().read(c).record.draft.can_undo());
            });
            act(t, |s, w, c| {
                open(s, Entry::Resume, w, c);
                assert!(s.editing.as_ref().unwrap().read(c).record.draft.can_undo());
            });
            peer(t, cancel);
            let kept = load(t);
            assert_eq!(kept.drafts.iter().count(), 1);
            assert_eq!(
                kept.drafts.iter().next().unwrap().group.as_deref(),
                Some(GROUP)
            );
            act(t, save);
            assert!(load(t).drafts.is_empty());
        },
    );
}

/// Both personal editors have the same preset id. An owner-free draft lookup would
/// silently return neither appearance as soon as the second history is present.
#[test]
fn preset_look_personal_drafts_are_resolved_by_window() {
    run(
        concat!(
            module_path!(),
            "::preset_look_personal_drafts_are_resolved_by_window"
        ),
        |t| {
            use moon_core::config::{
                UiThemeMode,
                presets::{Sections, sections::look::LookSection, state::DockBasis},
            };
            t.open_peer(PEER, SIZE);
            let other = t.peer.as_ref().unwrap().1;
            t.backend.update(&mut t.cx, |b, _| {
                for (group, panel) in [(GROUP, "Orders"), (PEER, "Assets")] {
                    b.presets.baselines.entry(group.into()).or_default().insert(
                        MINE_MANUAL.into(),
                        Sections::from([("manual_dock".into(), json!(copies::row(&[panel])))]),
                    );
                    let local = b.presets.group_mut(group);
                    local.active_manual = MINE_MANUAL.into();
                    local.manual_basis = DockBasis::Host;
                }
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Graphite), Some(90))),
            );
            peer(t, |s, w, c| {
                open(s, Entry::Current, w, c);
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    e.apply(
                        EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(125))),
                        cx,
                    )
                    .unwrap();
                });
            });
            super::look::visible(t, t.window, UiThemeMode::Graphite, 0.9);
            super::look::visible(t, other, UiThemeMode::Obsidian, 1.25);
            peer(t, cancel);
            super::look::visible(t, t.window, UiThemeMode::Graphite, 0.9);
            super::look::visible(t, other, UiThemeMode::Light, 1.);
            act(t, cancel);
        },
    );
}

/// A named definition has one writer. Its kept edit can continue in another MANUAL group.
#[test]
fn named_history_moves_with_its_writer() {
    run(
        concat!(module_path!(), "::named_history_moves_with_its_writer"),
        |t| {
            let id = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| {
                assert!(s.switch_preset(PresetMode::Manual, &id, w, c))
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            act(t, close);
            let state = load(t);
            t.backend.update(&mut t.cx, |b, _| b.presets = state);
            peer(t, |s, w, c| {
                open(s, Entry::Current, w, c);
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    assert!(e.record.draft.can_undo());
                    e.undo(c);
                    assert!(!e.record.draft.is_changed());
                });
            });
            let kept = load(t);
            assert_eq!(kept.drafts.iter().count(), 1);
            let record = kept.drafts.get(&id, PresetMode::Manual).unwrap();
            assert_eq!(record.group.as_deref(), Some(PEER));
            assert!(record.record.draft.can_redo());
            peer(t, cancel);
        },
    );
}

/// A deposited order guard must delay the first install but never the writing of a MANUAL sibling.
#[test]
fn same_manual_session_focuses_the_owner_and_clean_sibling_waits_for_order() {
    run(
        concat!(
            module_path!(),
            "::same_manual_session_focuses_the_owner_and_clean_sibling_waits_for_order"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            peer(t, |s, w, c| {
                open(s, Entry::Current, w, c);
                assert!(s.editing.is_none());
                assert_eq!(s.backend.read(c).presets.drafts.open.len(), 1);
            });
            let token = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            edit(t, EditOp::Add(BlockKind::Log));
            type_name(t, "Pairs edited");
            t.with_shell(save);
            let state = load(t);
            assert!(state.drafts.is_empty());
            assert_eq!(state.users[0].name, PresetName::Text("Pairs edited".into()));
            assert!(!state.groups[GROUP].memory.contains_key(&id));
            assert!(state.groups[PEER].pending_manual_apply);
            peer(t, |s, _, c| {
                assert!(!s.preset_pixels(c).0.panel_names().contains(&"Log".into()))
            });
            drop(token);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            peer(t, |s, _, c| {
                assert!(s.preset_pixels(c).0.panel_names().contains(&"Log".into()));
                assert!(!s.backend.read(c).presets.groups[PEER].pending_manual_apply);
            });
        },
    );
}

/// A closed peer has no Shell to capture. Its block layer can be its only local choice.
#[test]
fn closed_manual_peer_keeps_its_live_blocks_on_definition_rewrite() {
    run(
        concat!(
            module_path!(),
            "::closed_manual_peer_keeps_its_live_blocks_on_definition_rewrite"
        ),
        |t| {
            use crate::shell::presets::stored_manual;
            let id = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            t.backend.update(&mut t.cx, |b, _| {
                let dock = b.dock_states[GROUP].clone();
                b.dock_states.insert(PEER.into(), dock);
                let local = b.presets.groups[GROUP].clone();
                b.presets.groups.insert(PEER.into(), local);
                assert!(!b.group_windows.contains_key(PEER));
                assert!(!stored_manual(b, &b.presets, PEER, &id).unwrap().1);
                b.presets.group_mut(PEER).live_manual.blocks.entries.insert(
                    "Orders".into(),
                    BlockEntry {
                        header: Some(false),
                        ..Default::default()
                    },
                );
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            act(t, save);
            let state = load(t);
            let stored = &state.groups[PEER];
            assert!(!stored.pending_manual_apply);
            assert_eq!(
                stored.memory[&id]["blocks"]["entries"]["Orders"]["header"],
                false
            );
            assert!(
                !stored.memory[&id]["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
            assert!(
                state.users[0].sections["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
        },
    );
}

/// A later rewrite must wait behind an unrelated open draft on the first owner.
#[test]
fn a_manual_followers_windows_wait_for_its_current_draft_to_close() {
    use crate::shell::presets::tests::windows::{save as save_desk, secondary, separate};
    use moon_core::config::presets::edit::windows::WindowOp;
    run(
        concat!(
            module_path!(),
            "::a_manual_followers_windows_wait_for_its_current_draft_to_close"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let child = separate(2, &["Report"]);
            let id = save_desk(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![child.clone()]),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            t.choose(&id);
            let before = secondary(t);
            assert_eq!(before.len(), 1);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.preset_windows.live[&before[0].window_id()]
                        .binding
                        .group
                        .clone()),
                PEER
            );
            peer(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            let draft = peer(t, |s, _, c| {
                let editor = s.editing.as_ref().unwrap();
                editor.update(c, |e, c| e.apply(EditOp::Add(BlockKind::Log), c).unwrap());
                serde_json::to_value(&editor.read(c).record).unwrap()
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    e.record
                        .draft
                        .apply_window(WindowOp::Delete(child.id), e.area.gap, 1.)
                        .unwrap();
                    e.changed(c);
                })
            });
            act(t, save);
            let saved = load(t);
            assert!(saved.groups[PEER].pending_manual_apply);
            assert_eq!(secondary(t), before);
            peer(t, |s, _, c| {
                assert_eq!(
                    serde_json::to_value(&s.editing.as_ref().unwrap().read(c).record).unwrap(),
                    draft
                );
                assert!(s.backend.read(c).is_detached(PEER, "Report"));
            });
            peer(t, cancel);
            t.settle();
            assert!(secondary(t).is_empty());
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.presets.groups[PEER].pending_manual_apply);
                assert!(!b.is_detached(PEER, "Report"));
            });
        },
    );
}

/// A local sibling edit is recaptured before the definition changes and survives a restart.
#[test]
fn manual_sibling_with_a_local_edit_keeps_its_own_layout_after_rewrite() {
    run(
        concat!(
            module_path!(),
            "::manual_sibling_with_a_local_edit_keeps_its_own_layout_after_rewrite"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            t.backend.update(&mut t.cx, |b, c| {
                b.presets.group_mut(PEER).live_manual.blocks.entries.insert(
                    "Orders".into(),
                    BlockEntry {
                        header: Some(false),
                        ..Default::default()
                    },
                );
                c.notify();
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            t.with_shell(save);
            let state = load(t);
            let peer_state = &state.groups[PEER];
            assert!(!peer_state.pending_manual_apply);
            let local = &peer_state.memory[&id];
            assert_eq!(local["blocks"]["entries"]["Orders"]["header"], false);
            assert!(!local["manual_dock"].to_string().contains("Log"));
            assert!(
                state.users[0].sections["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
            peer(t, |s, _, c| {
                assert!(!s.preset_pixels(c).0.panel_names().contains(&"Log".into()))
            });
        },
    );
}

/// Exercise both the staged peer snapshot and a follower that changes during the write.
fn independent_look(t: &mut Terminal, late: bool) {
    use moon_core::config::{UiThemeMode, presets::sections::look::LookSection};
    let mode = PresetMode::Manual;
    let id = copies::choose(
        t,
        mode,
        &copies::row(&["ChartTabs", "Orders"]),
        BlocksSection::default(),
    );
    t.open_peer(PEER, SIZE);
    peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
    let change = |b: &mut Backend| {
        b.presets.group_mut(PEER).live_manual.blocks.entries.insert(
            "Orders".into(),
            BlockEntry {
                header: Some(false),
                ..Default::default()
            },
        );
    };
    if !late {
        t.backend.update(&mut t.cx, |b, c| {
            change(b);
            c.notify();
        });
    }
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    let saved = LookSection::new(Some(UiThemeMode::Obsidian), Some(125));
    edit(t, EditOp::Look(saved));
    t.with_shell(|s, w, c| {
        save(s, w, c);
        if late {
            s.backend.update(c, |b, _| {
                assert!(b.persistence.borrow().committing());
                change(b);
            });
        }
    });
    let mut state = load(t);
    assert_eq!(
        LookSection::from_sections(mode, &state.resolved(GROUP, &id, |_| Default::default())),
        saved
    );
    let local = state.resolved(PEER, &id, |_| Default::default());
    assert_eq!(
        LookSection::from_sections(mode, &local),
        LookSection::default(),
        "late={late}"
    );
    assert!(state.is_edited(PEER, &id, |_| Default::default()));
    let other = PresetId::builtin("scalping");
    peer(t, |s, w, c| assert!(s.switch_preset(mode, &other, w, c)));
    peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
    look::visible(t, t.peer.as_ref().unwrap().1, UiThemeMode::Light, 1.);
    assert_eq!(
        LookSection::from_sections(mode, &state.reset(PEER, &id, |_| Default::default())),
        saved
    );
}

/// A sibling with block edits must keep the common look through restart and reselection.
#[test]
fn independent_manual_look_survives_definition_rewrite_and_restart() {
    run(
        concat!(
            module_path!(),
            "::independent_manual_look_survives_definition_rewrite_and_restart"
        ),
        |t| independent_look(t, false),
    );
}

/// A follower that stops following during the write must retain its old appearance too.
#[test]
fn late_manual_look_survives_definition_rewrite_and_restart() {
    run(
        concat!(
            module_path!(),
            "::late_manual_look_survives_definition_rewrite_and_restart"
        ),
        |t| independent_look(t, true),
    );
}

/// Another group's pending draft must still be written if it changed after this save was queued.
#[test]
fn separate_manual_sessions_and_a_late_edit_do_not_replace_each_other() {
    run(
        concat!(
            module_path!(),
            "::separate_manual_sessions_and_a_late_edit_do_not_replace_each_other"
        ),
        |t| {
            t.choose(&PresetId::builtin("scalping"));
            t.open_peer(PEER, SIZE);
            let peer_id = PresetId::builtin("arbitrage");
            peer(t, |s, w, c| {
                assert!(s.switch_preset(PresetMode::Manual, &peer_id, w, c))
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            peer(t, |s, w, c| open(s, Entry::Current, w, c));
            assert_eq!(load(t).drafts.iter().count(), 2);
            edit(t, EditOp::Add(BlockKind::Figures));
            t.with_shell(|s, w, c| {
                let other = s.backend.read(c).group_windows[PEER];
                save(s, w, c);
                assert!(s.backend.read(c).persistence.borrow().committing());
                other
                    .update(c, |root, _, app| {
                        let Ok(view) = root.view().clone().downcast::<Shell>() else {
                            panic!("expected the sibling shell");
                        };
                        let entity = view.read(app).editing.clone().expect("second editor");
                        entity.update(app, |e, c| e.apply(EditOp::Add(BlockKind::Log), c).unwrap());
                    })
                    .unwrap();
            });
            let state = load(t);
            assert_eq!(state.drafts.iter().count(), 1);
            let draft = &state
                .drafts
                .get(&peer_id, PresetMode::Manual)
                .expect("peer")
                .record
                .draft;
            assert!(
                draft.can_undo()
                    && draft
                        .view()
                        .dock
                        .panel_names()
                        .iter()
                        .any(|n| n.starts_with("Log"))
            );
            peer(t, cancel);
        },
    );
}

/// A second AUTO editor activates its owner. Any open AUTO order prevents staging at all.
#[test]
fn auto_guard_blocks_done_and_only_the_changed_override_is_cleared() {
    run(
        concat!(
            module_path!(),
            "::auto_guard_blocks_done_and_only_the_changed_override_is_cleared"
        ),
        |t| {
            t.open_peer(PEER, SIZE);
            t.backend.update(&mut t.cx, |b, c| {
                for group in [GROUP, PEER] {
                    assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c));
                }
            });
            t.settle();
            let id = copies::choose(
                t,
                PresetMode::Auto,
                &copies::row(&["ChartTabs", "Orders", "Log"]),
                BlocksSection::default(),
            );
            t.backend.update(&mut t.cx, |b, c| {
                for group in [GROUP, PEER] {
                    for name in ["Orders", "Log"] {
                        b.presets.group_mut(group).live_auto.blocks.entries.insert(
                            name.into(),
                            BlockEntry {
                                header: Some(false),
                                ..Default::default()
                            },
                        );
                    }
                }
                c.notify();
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            peer(t, |s, w, c| {
                assert_eq!(s.applied_workspace_mode, WorkspaceMode::AutoTrading);
                assert!(s.backend.read(c).presets.drafts.open.contains_key(GROUP));
                open(s, Entry::New { empty: true }, w, c);
                assert!(s.editing.is_none());
            });
            edit(
                t,
                EditOp::SetBlock {
                    name: "Orders".into(),
                    entry: Box::new(BlockEntry {
                        header: Some(true),
                        ..Default::default()
                    }),
                },
            );
            let token = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            let before = profile();
            act(t, save);
            t.with_shell(|s, _, c| {
                let e = s.editing.as_ref().unwrap().read(c);
                assert!(
                    matches!(e.issue.as_ref(),Some(Issue::Blocked(reason)) if !reason.is_empty())
                );
                assert!(!e.saving && !s.backend.read(c).persistence.borrow().committing());
            });
            assert!(load(t).drafts.get(&id, PresetMode::Auto).is_some());
            assert_eq!(profile(), before);
            drop(token);
            t.with_shell(save);
            let state = load(t);
            assert!(state.drafts.is_empty());
            assert_eq!(
                state.users[0].sections["auto_blocks"]["entries"]["Orders"]["header"],
                true
            );
            t.with_shell(|s, _, c| {
                let b = s.backend.read(c);
                for group in [GROUP, PEER] {
                    let entries = &b.presets.groups[group].live_auto.blocks.entries;
                    assert!(!entries.contains_key("Orders"));
                    assert_eq!(entries["Log"].header, Some(false));
                }
            });
        },
    );
}

/// A closed group and one currently in AUTO both retain the last hand-moved Classic dock on disk.
#[test]
fn recovery_offline_manual_dock_is_preserved_instead_of_following() {
    run(
        concat!(
            module_path!(),
            "::recovery_offline_manual_dock_is_preserved_instead_of_following"
        ),
        |t| {
            let mode = PresetMode::Manual;
            copies::choose(
                t,
                mode,
                &copies::row(&["Assets", "Orders"]),
                BlocksSection::default(),
            );
            let moved = t.with_shell(|s, _, c| s.dock.read(c).dump(c));
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            let closed = "UNIT_03";
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(PEER.into(), WorkspaceMode::AutoTrading);
                for group in [PEER, closed] {
                    b.presets.group_mut(group).active_manual = id.clone();
                    b.dock_states.insert(group.into(), moved.clone().into());
                }
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            t.with_shell(save);
            let state = load(t);
            for group in [PEER, closed] {
                let other = &state.groups[group];
                assert!(!other.pending_manual_apply, "overwrote {group}");
                let dock: moon_core::config::presets::PresetTopology =
                    serde_json::from_value(other.memory[&id]["manual_dock"].clone())
                        .expect("saved departure");
                assert_eq!(dock.panel_names(), ["Assets", "Orders"]);
            }
        },
    );
}

/// Both the failed write and the later peer change leave the catalogue revision untouched.
#[test]
fn recovery_retry_rechecks_the_current_manual_sibling() {
    run(
        concat!(
            module_path!(),
            "::recovery_retry_rechecks_the_current_manual_sibling"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            drain(t);
            std::fs::create_dir(paths::preset_commit_path()).expect("block stage");
            t.with_shell(save);
            drain(t);
            std::fs::remove_dir(paths::preset_commit_path()).expect("repair");
            t.with_shell(|s, w, c| {
                assert!(s.picker.retry.is_some());
                let revision = s.backend.read(c).presets.revision;
                s.backend.update(c, |b, _| {
                    b.presets.group_mut(PEER).live_manual.blocks.entries.insert(
                        "Orders".into(),
                        BlockEntry {
                            header: Some(false),
                            ..Default::default()
                        },
                    );
                });
                assert_eq!(s.backend.read(c).presets.revision, revision);
                save(s, w, c);
            });
            let journal = load(t);
            let group = &journal.groups[PEER];
            assert!(!group.pending_manual_apply);
            let saved = &group.memory[&id];
            assert_eq!(saved["blocks"]["entries"]["Orders"]["header"], false);
            assert!(!saved["manual_dock"].to_string().contains("Log"));
            assert!(
                journal.users[0].sections["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
        },
    );
}

/// A report header drag updates only WindowLayout. Exercise both acknowledgement paths.
fn late_manual_order(t: &mut Terminal, quit: bool) {
    use crate::persistence::{
        coordinator::PersistenceSnapshot,
        table_persist::{ctx_id, report_order_id},
    };
    let mode = PresetMode::Manual;
    let id = copies::choose(
        t,
        mode,
        &copies::row(&["Orders", "Report"]),
        BlocksSection::default(),
    );
    t.open_peer(PEER, SIZE);
    peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
    t.backend.update(&mut t.cx, |b, c| {
        b.edit_block(PEER, "Orders", |entry| entry.header = Some(false), c);
        b.layout
            .table_visible_columns
            .insert(ctx_id("report-table-v2", false), vec!["coin".into()]);
        b.layout
            .table_column_order
            .insert(report_order_id(PEER), vec!["coin".into(), "buydate".into()]);
    });
    t.settle();
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    edit(t, EditOp::Add(BlockKind::Log));
    t.with_shell(|s, w, c| {
        save(s, w, c);
        s.backend.update(c, |b, _| {
            assert!(b.persistence.borrow().committing());
            b.layout
                .table_column_order
                .insert(report_order_id(PEER), vec!["buydate".into(), "coin".into()]);
            b.layout_dirty = true;
            if quit {
                let snapshot = PersistenceSnapshot::empty()
                    .with_layout(b.layout.clone())
                    .with_classic(b.dock_states.clone(), b.detached.clone())
                    .with_presets(b.presets.clone());
                assert!(
                    b.persistence
                        .borrow_mut()
                        .shutdown(snapshot)
                        .succeeded
                        .presets
                );
            }
        });
    });
    let result = load(t);
    assert!(!result.groups[PEER].pending_manual_apply);
    let memory = result.resolved(PEER, &id, |_| Default::default());
    assert_eq!(
        memory["columns"]["report"]["order"],
        json!(["buydate", "coin"])
    );
    assert_eq!(memory["columns"]["report"]["visible"], json!(["coin"]));
    assert_eq!(memory["blocks"]["entries"]["Orders"]["header"], false);
    assert!(!memory["manual_dock"].to_string().contains("Log"));
}

/// Publication must preserve edits that reached the layout after the peer was captured.
#[test]
fn late_report_drag_survives_manual_publication() {
    run(
        concat!(
            module_path!(),
            "::late_report_drag_survives_manual_publication"
        ),
        |t| late_manual_order(t, false),
    );
}

/// Quit can consume the completed writer before GPUI gets a chance to publish it.
#[test]
fn late_report_drag_survives_manual_shutdown() {
    run(
        concat!(
            module_path!(),
            "::late_report_drag_survives_manual_shutdown"
        ),
        |t| late_manual_order(t, true),
    );
}

/// A clean follower can become independent by dragging just one Report header.
#[test]
fn clean_manual_follower_keeps_its_dock_after_a_late_report_drag() {
    use crate::persistence::table_persist::report_order_id;
    run(
        concat!(
            module_path!(),
            "::clean_manual_follower_keeps_its_dock_after_a_late_report_drag"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let tree = copies::row(&["Orders", "Report"]);
            let id = copies::choose(t, mode, &tree, BlocksSection::default());
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            peer(t, |s, w, c| {
                let controls = capture::live(s, mode, w, c).expect("live peer");
                assert!(
                    !s.picker_edited(&controls, &id, w, c),
                    "clean before submit"
                );
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            t.with_shell(|s, w, c| {
                save(s, w, c);
                s.backend.update(c, |b, _| {
                    assert!(b.persistence.borrow().committing());
                    b.layout
                        .table_column_order
                        .insert(report_order_id(PEER), vec!["buydate".into(), "coin".into()]);
                    b.layout_dirty = true;
                });
            });
            let result = load(t);
            assert!(!result.groups[PEER].pending_manual_apply);
            let memory = result.resolved(PEER, &id, |_| Default::default());
            assert_eq!(
                memory["columns"]["report"]["order"],
                json!(["buydate", "coin"])
            );
            let saved: moon_core::config::presets::PresetTopology =
                serde_json::from_value(memory["manual_dock"].clone()).unwrap();
            assert_eq!(saved.panel_names(), ["Orders", "Report"]);
            assert!(
                result.resolved(GROUP, &id, |_| Default::default())["manual_dock"]
                    .to_string()
                    .contains("Log")
            );
            peer(t, |s, _, c| {
                assert_eq!(s.preset_pixels(c).0.panel_names(), ["Orders", "Report"])
            });
        },
    );
}

/// A peer can move during the write without issuing a picker action or changing its revision.
#[test]
fn recovery_a_follower_that_moves_during_save_keeps_its_live_layout() {
    run(
        concat!(
            module_path!(),
            "::recovery_a_follower_that_moves_during_save_keeps_its_live_layout"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| assert!(s.switch_preset(mode, &id, w, c)));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            t.with_shell(|s, w, c| {
                save(s, w, c);
                assert!(s.backend.read(c).persistence.borrow().committing());
                s.backend.update(c, |b, _| {
                    let other = b.presets.group_mut(PEER);
                    other.live_manual.blocks.entries.insert(
                        "Orders".into(),
                        BlockEntry {
                            header: Some(false),
                            ..Default::default()
                        },
                    );
                    other.memory.entry(id.clone()).or_default().insert(
                        "manual_dock".into(),
                        json!(copies::row(&["Orders", "ChartTabs"])),
                    );
                });
            });
            let journal = load(t);
            let group = &journal.groups[PEER];
            assert!(!group.pending_manual_apply);
            assert_eq!(
                group.live_manual.blocks.entries["Orders"].header,
                Some(false)
            );
            assert_eq!(
                group.memory[&id]["manual_dock"],
                json!(copies::row(&["Orders", "ChartTabs"]))
            );
            peer(t, |s, _, c| {
                assert!(
                    !s.preset_pixels(c)
                        .0
                        .panel_names()
                        .contains(&"Log".to_string())
                )
            });
        },
    );
}

/// A guard arriving between submission and publication defers installation only. A peer can
/// still finish changing its controls and the shared catalogue must invalidate its old rows.
#[test]
fn guard_after_submit_preserves_late_group_controls_and_defers_installation() {
    run(
        concat!(
            module_path!(),
            "::guard_after_submit_preserves_late_group_controls_and_defers_installation"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(
                t,
                mode,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            let (guard, revision) = t.with_shell(|s, w, c| {
                save(s, w, c);
                s.backend.update(c, |b, _| {
                    assert!(b.persistence.borrow().committing());
                    let peer = b.presets.group_mut(PEER);
                    peer.live_manual.pending_add.insert("ChartTabs".into());
                    peer.live_auto.blocks.shown.push("Orders".into());
                    b.presets.pending_first_apply.insert("UNIT_03".into());
                    (b.preset_guards.hold(Some(GROUP.into())), b.presets.revision)
                })
            });
            let saved = load(t);
            assert!(saved.groups[GROUP].pending_manual_apply);
            assert_eq!(saved.active(GROUP, mode), id);
            assert!(
                saved.groups[PEER]
                    .live_manual
                    .pending_add
                    .contains("ChartTabs")
            );
            assert_eq!(saved.groups[PEER].live_auto.blocks.shown, ["Orders"]);
            assert!(saved.pending_first_apply.contains("UNIT_03"));
            t.with_shell(|s, _, c| {
                let b = s.backend.read(c);
                assert!(s.editing.is_none() && b.presets.revision != revision);
                assert_eq!(
                    b.presets.groups[PEER].live_auto,
                    saved.groups[PEER].live_auto
                );
            });
            drop(guard);
        },
    );
}
