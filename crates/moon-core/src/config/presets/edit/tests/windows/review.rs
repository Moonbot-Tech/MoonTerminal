//! Capture reservations, lost monitors and main-dock geometry during window edits.

use super::*;

/// Keep an explicit terminal move distinct from both capture and an ordinary desktop hint.
#[test]
fn returning_main_to_the_live_position_restores_the_hint_and_history() {
    for previous in [None, Some(rect())] {
        let mut d = workspace(PresetMode::Manual);
        d.apply_window(
            enable(WindowsSection {
                main: previous,
                windows: Vec::new(),
            }),
            AREA.gap,
            1.,
        )
        .unwrap();
        assert!(!d.places_main());
        let before = d.snapshot();
        d.apply_window(
            WindowOp::PlaceMain {
                monitor: SCREEN,
                rect: GeomRect {
                    x: 70,
                    w: 850,
                    ..rect()
                },
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        assert!(d.places_main());
        let mut d: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(d.places_main());
        d.apply_window(WindowOp::FollowMain, AREA.gap, 1.).unwrap();
        assert_eq!(d.snapshot(), before);
        assert!(!d.places_main());
        assert!(d.undo() && d.places_main());
        assert!(d.redo() && !d.places_main());
        assert!(d.undo() && d.places_main());
        d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
        d.apply_window(
            enable(WindowsSection {
                main: Some(rect()),
                windows: Vec::new(),
            }),
            AREA.gap,
            1.,
        )
        .unwrap();
        assert!(!d.places_main());
        assert!(d.undo() && d.undo() && d.places_main());
    }
}

/// A shared definition can have its only placement in an enabled or a hidden dock.
#[test]
fn deleting_a_window_library_entry_and_undo_restore_every_link() {
    use crate::config::presets::library::Library;
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut d = separate(mode);
        let library = Library::default();
        d.open_window(DockId::Window(FIRST)).unwrap();
        let name = d.apply(EditOp::Add(K::Button), AREA).unwrap().name;
        let id = d.view().blocks.entries[&name].library_id().unwrap();
        d.open_window(DockId::Window(SECOND)).unwrap();
        let copy = d.apply(EditOp::Link(K::Button, id), AREA).unwrap().name;
        d.apply_window(
            WindowOp::SetEnabled {
                id: SECOND,
                enabled: false,
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        let before = d.snapshot();
        d.delete_own(&library, id).unwrap();
        for k in [FIRST, SECOND] {
            assert!(window(&d, k).dock.panel_names().is_empty());
        }
        assert!(!d.view().blocks.entries.contains_key(&name));
        assert!(!d.view().blocks.entries.contains_key(&copy));
        let mut d: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(d.undo());
        assert_eq!(d.snapshot(), before);
        for n in [&name, &copy] {
            assert_eq!(d.view().blocks.entries[n].library_id(), Some(id));
        }
        assert!(d.redo());
        assert!(window(&d, FIRST).dock.panel_names().is_empty());
    }
}

/// A detached panel owns a place in a hidden legacy dock and has real local settings.
fn with_orders(closed_side: bool) -> (Sections, WindowsSection) {
    let orders = fold::panel("Orders", None);
    let dock = if closed_side {
        PresetTopology {
            center: fold::panel("ChartTabs", None),
            right: Some((orders.clone(), 0.3)),
            right_closed: true,
            ..Default::default()
        }
    } else {
        PresetTopology {
            center: row(&["ChartTabs", "Orders", "News"]),
            ..Default::default()
        }
    };
    let input = Sections::from([
        ("manual_dock".into(), json!(dock)),
        (
            "blocks".into(),
            json!({"entries":{"Orders":{"header":false}}}),
        ),
    ]);
    let set = WindowsSection {
        main: Some(rect()),
        windows: vec![PresetWindow {
            id: FIRST,
            name: Some("Activity".into()),
            enabled: true,
            rect: rect(),
            dock: PresetTopology {
                center: orders,
                ..Default::default()
            },
        }],
    };
    (input, set)
}

/// Enabling and disabling capture must return the exact old slot and its block preferences.
#[test]
fn disabling_capture_does_not_destroy_a_detached_middle_slot() {
    let (input, set) = with_orders(false);
    let mut d = open(PresetMode::Manual, input.clone(), &["Orders".into()]).unwrap();
    d.apply_window(enable(set), AREA.gap, 1.).unwrap();
    d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
    assert_eq!(d.snapshot(), input);
    assert_eq!(d.view().blocks.entries["Orders"].header, Some(false));
    assert!(!d.is_changed());
}

/// The right dock is hidden, but it still reserves Orders when taken into the new window list.
#[test]
fn enabling_capture_removes_closed_side_reservations_then_restores_them() {
    let (input, set) = with_orders(true);
    let mut d = open(PresetMode::Manual, input.clone(), &["Orders".into()]).unwrap();
    d.apply_window(enable(set), AREA.gap, 1.).unwrap();
    assert_eq!(d.view().dock.panel_names(), ["ChartTabs"]);
    assert_eq!(window(&d, FIRST).dock.panel_names(), ["Orders"]);
    d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
    assert_eq!(d.snapshot(), input);
}

/// The fallback screen may be smaller than the lost display. A real user resize adopts it.
#[test]
fn resizing_a_missing_screen_window_commits_its_resolved_display() {
    let mut d = separate(PresetMode::Manual);
    let lost = Monitor {
        id: Uuid::from_u128(77),
        primary: false,
        ..SCREEN
    };
    d.apply_window(
        WindowOp::Move {
            target: DockId::Window(FIRST),
            monitor: lost,
            position: [50, 80],
        },
        AREA.gap,
        1.,
    )
    .unwrap();
    d.apply_window(
        WindowOp::Resize {
            id: FIRST,
            monitors: vec![SCREEN],
            size: [800, 600],
        },
        AREA.gap,
        1.,
    )
    .unwrap();
    let resized = window(&d, FIRST).rect;
    assert_eq!(
        (resized.display_uuid, resized.w, resized.h),
        (Some(SCREEN.id), 800, 600)
    );
    assert!(d.undo());
    assert_eq!(window(&d, FIRST).rect.display_uuid, Some(lost.id));
}

/// A narrow legacy main dock has already lent some of its side width to the chart.
/// Moving one tab to another window must preserve that concession in the saved wishes.
#[test]
fn transferring_a_side_tab_encodes_the_main_window_lengths() {
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"panel","name":"ChartTabs"},
            "left":[{"kind":"tabs","panels":["News","Log"],"active":"Log"},0.5]
        }),
    )]);
    let mut d = open(PresetMode::Manual, input, &[]).unwrap();
    let area = Area {
        size: [980., 680.],
        gap: 8.,
    };
    let main = GeomRect {
        w: 980,
        h: 680,
        ..rect()
    };
    d.apply_window(
        enable(WindowsSection {
            main: Some(main),
            windows: vec![],
        }),
        area.gap,
        1.,
    )
    .unwrap();
    d.apply_window(add(FIRST, "First"), area.gap, 1.).unwrap();
    let before = d.slots(area)[1].rect[2];
    d.open_window(DockId::Window(FIRST)).unwrap();
    transfer(&mut d, "Log", Target::Only);
    let fraction = d.snapshot()["manual_dock"]["center"]["children"][0][1]
        .as_f64()
        .unwrap();
    assert!((fraction * 980. - f64::from(before)).abs() < 1.);
}

/// Untitled map additions must reserve the same names that capture and export use.
#[test]
fn editor_issues_free_names_for_empty_docks() {
    let mut d = separate(PresetMode::Manual);
    for (n, name) in [(3, "Window"), (4, "Window 2")] {
        let id = Uuid::from_u128(n);
        d.apply_window(
            WindowOp::Add {
                id,
                name: None,
                monitor: SCREEN,
                rect: rect(),
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        assert!(window(&d, id).name.is_none());
        let titles = d.view().windows.as_ref().unwrap().titles(|kinds| {
            assert!(kinds.is_empty());
            "Window".into()
        });
        assert_eq!(titles.last().unwrap().1, name);
    }
    assert_eq!(
        d.apply_window(add(Uuid::from_u128(5), "  "), AREA.gap, 1.),
        Err(WindowRefusal::InvalidName)
    );
}

/// Capture is one operation, including the detached chart's selected market and extra tabs.
#[test]
fn enable_takes_chart_settings_and_coin_in_one_undo_step() {
    use crate::config::presets::sections::blocks::CoinRef;
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut d = workspace(mode);
        let before = d.snapshot();
        let windows = WindowsSection {
            main: Some(rect()),
            windows: vec![PresetWindow {
                id: FIRST,
                name: Some("Market".into()),
                enabled: true,
                rect: rect(),
                dock: PresetTopology {
                    engine: Some(crate::config::presets::DockEngine::Editor),
                    center: fold::panel("ChartTabs~abcd", None),
                    ..Default::default()
                },
            }],
        };
        let blocks: BlocksSection = serde_json::from_value(json!({
            "entries":{"ChartTabs~abcd":{"settings":{"kind":"chart","tabs":[
                {"id":"one","kind":"main","core":"active","coin":{"fixed":"XALPHAUSDT"}},
                {"id":"two","kind":"add","core":"active","coin":"stack"}
            ],"shown":"two"}}}
        }))
        .unwrap();
        d.apply_window(WindowOp::Enable { windows, blocks }, AREA.gap, 1.)
            .unwrap();
        let captured = d.snapshot();
        let mut d: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        let tabs = chart(&d, "ChartTabs~abcd");
        assert_eq!(tabs.tabs[0].coin, CoinRef::Fixed("XALPHAUSDT".into()));
        assert_eq!(tabs.tabs[1].kind, TabKind::Add);
        assert_eq!(tabs.shown.as_deref(), Some("two"));
        assert!(d.undo());
        assert_eq!(d.snapshot(), before);
        assert!(!d.can_undo());
        assert!(d.redo());
        assert_eq!(d.snapshot(), captured);
    }
}

/// A return target belongs to the moment of capture, even when 64 later edits evict that step.
/// AUTO must also restore local and shared values to their respective layers.
#[test]
fn release_after_restart_preserves_edits_from_before_capture() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let (mut input, set) = with_orders(true);
        if mode == PresetMode::Auto {
            let dock = input.remove("manual_dock").unwrap();
            input.insert("auto_dock".into(), dock);
            input.insert(
                "auto_blocks".into(),
                json!({"entries":{"Orders":{"header":true}}}),
            );
        }
        let mut d = open(mode, input, &["Orders".into()]).unwrap();
        d.apply(EditOp::Add(K::Assets), AREA).unwrap();
        let prior = d.snapshot();
        let blocks = serde_json::from_value(json!({"entries":{"Orders":{"header":true}}})).unwrap();
        d.apply_window(
            WindowOp::Enable {
                windows: set,
                blocks,
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        for n in 0..68 {
            d.apply_window(
                WindowOp::Rename {
                    id: FIRST,
                    name: Some(format!("Watch {n}")),
                },
                AREA.gap,
                1.,
            )
            .unwrap();
        }
        let mut restored: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        let captured = restored.snapshot();
        restored
            .apply_window(WindowOp::Disable, AREA.gap, 1.)
            .unwrap();
        assert_eq!(restored.snapshot(), prior);
        assert!(restored.undo());
        assert_eq!(restored.snapshot(), captured);
        assert!(restored.redo());
        assert_eq!(restored.snapshot(), prior);
    }
}

/// Two captured neighbours can part company before the trader turns the window list off.
#[test]
fn disabling_only_returns_the_outstanding_part_of_a_side() {
    let (mut input, mut windows) = with_orders(true);
    let mut dock: PresetTopology = serde_json::from_value(input["manual_dock"].clone()).unwrap();
    let side = row(&["Orders", "News"]);
    dock.right = Some((side.clone(), 0.3));
    input.insert("manual_dock".into(), json!(dock));
    windows.windows[0].dock.center = side;
    let mut d = open(PresetMode::Manual, input, &[]).unwrap();
    d.apply_window(enable(windows), AREA.gap, 1.).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::Existing("News".into()),
            target: Target::Window { side: Side::Right },
        },
        AREA,
    )
    .unwrap();
    let before = d.snapshot();
    d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
    assert_eq!(d.view().dock.panel_names(), ["ChartTabs", "News", "Orders"]);
    assert_eq!(
        d.view().dock.right.as_ref().unwrap().0,
        fold::panel("Orders", None)
    );
    assert!(d.view().dock.right_closed);
    assert!(d.undo());
    assert_eq!(d.snapshot(), before);
}

/// Editing the main dock while windows are on must not make a hidden side return beside a chart.
#[test]
fn release_preserves_new_main_panels_and_the_closed_return_side() {
    let (input, windows) = with_orders(true);
    let mut d = open(PresetMode::Manual, input, &["Orders".into()]).unwrap();
    d.apply_window(enable(windows), AREA.gap, 1.).unwrap();
    d.apply(EditOp::Add(K::Log), AREA).unwrap();
    d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
    assert_eq!(d.view().dock.panel_names(), ["ChartTabs", "Log", "Orders"]);
    assert!(d.view().dock.right_closed);
    assert_eq!(
        d.view().dock.right.as_ref().unwrap().0,
        fold::panel("Orders", None)
    );
    assert_eq!(d.view().blocks.entries["Orders"].header, Some(false));
}

/// Resize the exact rectangle that the user can see after a display shrinks.
#[test]
fn followup_resize_adopts_fitted_origin_on_the_same_display() {
    for (x, expected, width) in [(1400, 550, 1000), (-100, 0, 1600)] {
        let mut start = separate(PresetMode::Manual).snapshot();
        *start
            .get_mut("windows")
            .unwrap()
            .pointer_mut("/windows/0/rect/x")
            .unwrap() = json!(x);
        let mut d = open(PresetMode::Manual, start, &[]).unwrap();
        d.apply_window(
            WindowOp::Resize {
                id: FIRST,
                monitors: vec![SCREEN],
                size: [width, 500],
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        let fitted = window(&d, FIRST).rect;
        assert_eq!((fitted.x, fitted.w), (expected, width));
        assert!(d.undo());
        assert_eq!(window(&d, FIRST).rect.x, x);
    }
}

/// A saved offset on an implicit primary is unchanged only on that physical screen.
#[test]
fn returning_to_an_implicit_primary_restores_the_original_spelling() {
    let (mut input, mut set) = with_orders(false);
    input.insert(
        "manual_dock".into(),
        json!(PresetTopology {
            center: fold::panel("ChartTabs", None),
            ..Default::default()
        }),
    );
    set.windows[0].rect.display_uuid = None;
    set.main.as_mut().unwrap().display_uuid = None;
    input.insert("windows".into(), json!(set));
    let mut d = open(PresetMode::Manual, input.clone(), &[]).unwrap();
    let other = Monitor {
        id: Uuid::from_u128(77),
        primary: false,
        ..SCREEN
    };
    for target in [DockId::Main, DockId::Window(FIRST)] {
        let move_to = |monitor, x| WindowOp::Move {
            target,
            monitor,
            position: [x, 80],
        };
        assert_eq!(
            d.apply_window(move_to(SCREEN, 100), 8., 1.),
            Err(WindowRefusal::Edit(Refusal::SamePlace))
        );
        d.apply_window(move_to(SCREEN, 101), 8., 1.).unwrap();
        assert!(d.is_changed());
        d.apply_window(move_to(SCREEN, 100), 8., 1.).unwrap();
        assert!(!d.is_changed());
        assert!(!d.places_main());
        assert_eq!(d.snapshot(), input);
        d.apply_window(move_to(other, 100), 8., 1.).unwrap();
        assert!(d.is_changed());
        d.apply_window(move_to(SCREEN, 100), 8., 1.).unwrap();
        assert_eq!(d.snapshot(), input);
    }
}

/// A chart needs 320 by 180 inside a one-pixel frame below the 34-pixel native header.
#[test]
fn a_window_reserves_chrome_and_every_visible_side_before_scaling() {
    use crate::config::presets::edit::windows::window_minimum;
    let mut dock = PresetTopology {
        center: fold::panel("ChartTabs", None),
        left: Some((fold::panel("Orders", None), 0.25)),
        right: Some((fold::panel("ExchangeBooks", None), 0.25)),
        bottom: Some((fold::panel("Report", None), 0.25)),
        ..Default::default()
    };
    assert_eq!(window_minimum(&dock, 8., 1., SCREEN).unwrap(), [812, 336]);
    dock.left_closed = true;
    dock.right_closed = true;
    dock.bottom_closed = true;
    assert_eq!(window_minimum(&dock, 8., 1., SCREEN).unwrap(), [322, 216]);
    assert_eq!(window_minimum(&dock, 8., 2., SCREEN).unwrap(), [644, 432]);
    let mut d = separate(PresetMode::Manual);
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(EditOp::Add(K::Chart), AREA).unwrap();
    let resize = |h| WindowOp::Resize {
        id: FIRST,
        monitors: vec![SCREEN],
        size: [800, h],
    };
    assert_eq!(
        d.apply_window(resize(360), 8., 2.),
        Err(WindowRefusal::TooSmall {
            minimum: [644, 432]
        })
    );
    d.apply_window(resize(432), 8., 2.).unwrap();
    assert_eq!(window(&d, FIRST).rect.h, 432);
}

/// Growth stops at the work area. The fitted floor is both achievable and enforced.
#[test]
fn followup_scaled_minimum_never_exceeds_the_work_area() {
    let mut d = separate(PresetMode::Manual);
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(EditOp::Add(K::Orders), AREA).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::New(K::Report),
            target: Target::Window { side: Side::Right },
        },
        AREA,
    )
    .unwrap();
    let monitor = Monitor {
        work: (0, 0, 800, 600),
        ..SCREEN
    };
    let resize = |w| WindowOp::Resize {
        id: FIRST,
        monitors: vec![monitor],
        size: [w, 400],
    };
    assert_eq!(
        d.apply_window(resize(799), 8., 2.),
        Err(WindowRefusal::TooSmall {
            minimum: [800, 296]
        })
    );
    d.apply_window(resize(800), 8., 2.).unwrap();
    assert_eq!(window(&d, FIRST).rect.x, 0);
    assert_eq!(window(&d, FIRST).rect.w, 800);
    let tiny = Monitor {
        work: (0, 0, 240, 125),
        ..SCREEN
    };
    let id = Uuid::from_u128(33);
    d.apply_window(
        WindowOp::Add {
            id,
            name: None,
            monitor: tiny,
            rect: GeomRect {
                w: 240,
                h: 125,
                ..rect()
            },
        },
        8.,
        2.,
    )
    .unwrap();
    let r = window(&d, id).rect;
    assert_eq!((r.x, r.y, r.w, r.h), (0, 0, 240, 125));
}

/// A separate window's narrow viewport cannot set lengths on an unmeasured main dock.
#[test]
fn delta_transfer_without_main_bounds_preserves_native_wishes() {
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"panel","name":"ChartTabs"},
            "left":[{"kind":"tabs","panels":["News","Log"],"active":"Log"},0.5]
        }),
    )]);
    let mut d = open(PresetMode::Manual, input, &[]).unwrap();
    d.apply_window(enable(WindowsSection::default()), AREA.gap, 1.)
        .unwrap();
    d.apply_window(add(FIRST, "First"), AREA.gap, 1.).unwrap();
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::Existing("Log".into()),
            target: Target::Only,
        },
        Area {
            size: [720., 600.],
            gap: 8.,
        },
    )
    .unwrap();
    assert_eq!(d.snapshot()["manual_dock"]["center"]["children"][0][1], 0.5);
}

/// The editor and journal keep automatic titles distinct from actual typed text, even when
/// the typed text happens to be the localized name of a different window's active panel.
#[test]
fn automatic_titles_follow_tabs_and_language_without_dirtying_the_draft() {
    use crate::config::presets::sections::windows::WindowBlock;
    let mut d = separate(PresetMode::Manual);
    d.apply_window(
        WindowOp::Rename {
            id: FIRST,
            name: None,
        },
        AREA.gap,
        1.,
    )
    .unwrap();
    d.apply_window(
        WindowOp::Rename {
            id: SECOND,
            name: Some("Activity".into()),
        },
        AREA.gap,
        1.,
    )
    .unwrap();
    d.open_window(DockId::Window(FIRST)).unwrap();
    transfer(&mut d, "Orders", Target::Only);
    transfer(
        &mut d,
        "ChartTabs",
        Target::Tab {
            strip: "Orders".into(),
            index: 1,
        },
    );
    assert!(window(&d, FIRST).name.is_none());
    assert_eq!(
        window(&d, FIRST).visible_kinds(),
        [WindowBlock::Panel(K::Chart)]
    );
    assert!(d.show("Orders"));
    let bytes = serde_json::to_vec(&d).unwrap();
    let restored: Draft = serde_json::from_slice(&bytes).unwrap();
    let set = restored.view().windows.as_ref().unwrap();
    let titles = set.titles(|kinds| {
        assert_eq!(kinds, &[WindowBlock::Panel(K::Orders)]);
        "Activity".into()
    });
    assert_eq!(
        titles,
        [(FIRST, "Activity 2".into()), (SECOND, "Activity".into())]
    );
    assert_eq!(set.titles(|_| "Trades".into())[0].1, "Trades");
    assert_eq!(restored.snapshot(), d.snapshot());
}

/// The preset's own name and the map use one history, but a window gesture separates keystrokes.
#[test]
fn preset_rename_and_window_enable_have_separate_history_boundaries() {
    let mut d = workspace(PresetMode::Manual);
    d.rename("First", false);
    d.apply_window(enable(WindowsSection::default()), AREA.gap, 1.)
        .unwrap();
    d.rename("Second", false);
    d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
    assert_eq!(d.typed_name(), Some("Second"));
    let mut resumed: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    assert!(resumed.undo());
    assert!(resumed.view().windows.is_some());
    assert_eq!(resumed.typed_name(), Some("Second"));
    assert!(resumed.undo());
    assert_eq!(resumed.typed_name(), Some("First"));
    assert!(resumed.undo());
    assert!(resumed.view().windows.is_none());
    assert_eq!(resumed.typed_name(), Some("First"));
    assert!(resumed.undo());
    assert_eq!(resumed.typed_name(), None);
}

/// The main dock may be measured after loading a window set without main restore bounds.
#[test]
fn measured_main_lengths_override_a_scaled_preview_after_restart() {
    let input = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"panel","name":"ChartTabs"},
            "left":[{"kind":"tabs","panels":["News","Log"],"active":"Log"},0.5]
        }),
    )]);
    let mut d = open(PresetMode::Manual, input, &[]).unwrap();
    d.apply_window(enable(WindowsSection::default()), AREA.gap, 1.)
        .unwrap();
    d.apply_window(add(FIRST, "First"), AREA.gap, 1.).unwrap();
    let mut d: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    let main = Area {
        size: [980., 680.],
        gap: 12.,
    };
    let before = d.slots(main)[1].rect[2];
    let saved = d.snapshot();
    d.set_main_area(main).unwrap();
    d.open_window(DockId::Window(FIRST)).unwrap();
    assert_eq!(d.snapshot(), saved);
    transfer(&mut d, "Log", Target::Only);
    let fraction = d.snapshot()["manual_dock"]["center"]["children"][0][1]
        .as_f64()
        .unwrap();
    assert!((fraction * 980. - f64::from(before)).abs() < 1.);
    assert!(d.undo());
    assert_eq!(d.snapshot(), saved);
}

/// The JSON decimal for a measured f32 can parse to the adjacent f64. Undo must recover the
/// exact native value without expanding omitted fields or changing opaque user payloads.
#[test]
fn restart_preserves_generated_fractions_and_opaque_input_in_both_docks() {
    let mut main = row(&["Log", "News"]);
    let mut extra = row(&["Orders", "Report"]);
    for node in [&mut main, &mut extra] {
        let Node::Split { children, .. } = node else {
            panic!("split")
        };
        children[1].1 = Some(0.49474606);
    }
    let topology = |center| PresetTopology {
        engine: Some(crate::config::presets::DockEngine::Editor),
        center,
        ..Default::default()
    };
    let set = WindowsSection {
        main: Some(rect()),
        windows: vec![PresetWindow {
            id: FIRST,
            name: None,
            enabled: true,
            rect: rect(),
            dock: topology(extra),
        }],
    };
    let original = Sections::from([
        ("manual_dock".into(), json!(topology(main))),
        ("windows".into(), json!(set)),
        ("future".into(), json!({"unchanged":0.3})),
    ]);
    let mut draft = open(PresetMode::Manual, original.clone(), &[]).unwrap();
    draft
        .apply_window(
            WindowOp::Rename {
                id: FIRST,
                name: Some("Other".into()),
            },
            6.,
            1.,
        )
        .unwrap();
    let edited = draft.snapshot();
    let mut restored: Draft = serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
    assert_eq!(restored.snapshot(), edited);
    assert!(restored.undo());
    assert_eq!(restored.snapshot(), original);
    assert!(restored.redo());
    assert_eq!(restored.snapshot(), edited);
}
