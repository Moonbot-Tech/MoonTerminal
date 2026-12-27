//! Regression tests for Auto-workspace Shell presentation policy.

use super::super::status_bar::{StatusInputs, StatusMemo, StatusModel};
use super::{RailInputs, RailMemo, RailModel};
use crate::test_support::{
    bench::measure,
    fixtures::{EPOCH_MS, PanelFixture},
};
use moon_core::session::{ConnDown, ConnSummary, LicenseSummary, ReportSyncRow};
use std::{collections::HashMap, rc::Rc};

/// Build fixture rows with the same canonical input assembler and flattening as the live rail.
fn build_test_rail<'a>(
    input: &RailInputs<'a>,
    live: impl IntoIterator<Item = (u64, &'a str)>,
) -> RailModel {
    let order = moon_core::session::core_order::CoreOrder::new(input.config);
    let rows = super::rail_inputs(
        &input.config.servers,
        &order,
        live,
        |id| input.store.core(id),
        |server| input.venues.get(&server.id).cloned(),
        |group, server, live| {
            let mut availability = rail_availability(group, server, live);
            if let Some(server) = server {
                availability = (input.availability)(server);
                availability.live_session = live;
            }
            availability
        },
        |server| {
            input
                .grouping
                .by_server
                .then(|| super::core_machine(server, input.store.core(server.id)))
                .flatten()
        },
    );
    let roster = crate::workspace::derive_workspace_roster(
        &rows,
        input.group,
        input.selected,
        input.config.servers.len(),
        input.grouping,
    );
    let mut items = vec![RailItem::Overview {
        selected: roster.overview_selected,
    }];
    super::append_roster_items(
        &mut items,
        roster.servers,
        |server| match server {
            crate::workspace::RosterServer::Address(address) => {
                let label = input
                    .server_names
                    .get(&address.to_string())
                    .map_or("Server", String::as_str);
                (label.to_owned().into(), "1".into())
            }
            crate::workspace::RosterServer::Unknown => ("Unknown".into(), "?".into()),
        },
        |_| "1".into(),
        |_| None,
        input.folded,
    );
    RailModel {
        items: items.into(),
        summary: roster.summary,
    }
}

/// Supply aligned fixture facts to the rail memo for a single group.
fn test_rail_inputs<'a>(
    fixture: &'a PanelFixture,
    venues: &'a HashMap<u64, moon_core::venue::CoreVenue>,
    names: &'a HashMap<String, String>,
) -> RailInputs<'a> {
    RailInputs {
        config: &fixture.config,
        store: &fixture.store,
        venues,
        group: &fixture.sessions[0].group,
        selected: None,
        grouping: crate::workspace::RosterGrouping::default(),
        server_names: names,
        availability: &|server| rail_availability(&server.group, Some(server), false),
        locale: "en",
        logos_ready: false,
        folded: &NOTHING_FOLDED,
    }
}

/// The fold state of a profile that never folded a heading.
static NOTHING_FOLDED: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

/// Apply the real status presentation builder to synthetic connection and license summaries.
fn build_test_status(input: &StatusInputs<'_>, fixture: &PanelFixture) -> StatusModel {
    let mut conn = ConnSummary {
        total: 0,
        ready: 0,
        down: Vec::new(),
        report_sync: Vec::new(),
    };
    let mut license = LicenseSummary::default();
    for session in fixture.sessions.iter().filter(|s| s.group == input.group) {
        conn.total += 1;
        let core = input.store.core(session.id).unwrap();
        if core.status == ConnStatus::Ready {
            conn.ready += 1;
            if let Some(progress) = core.report_sync {
                conn.report_sync.push(ReportSyncRow {
                    id: session.id,
                    name: session.name.clone(),
                    progress,
                });
            }
        } else {
            conn.down.push(ConnDown {
                id: session.id,
                name: session.name.clone(),
                status: core.status.clone(),
                fault: core.fault.clone(),
                startup: core.startup,
            });
        }
        if let Some(state) = core.license {
            license.known += 1;
            license.paid += usize::from(state.paid_version);
            license.free += usize::from(!state.paid_version);
        }
    }
    license.total = conn.total;
    StatusModel::build(input, conn, license)
}

/// Supply one group's status, using a fixed clock unless the test advances it.
fn test_status_inputs(fixture: &PanelFixture) -> StatusInputs<'_> {
    StatusInputs {
        config: &fixture.config,
        store: &fixture.store,
        group: &fixture.sessions[0].group,
        locale: "en",
        now_ms: EPOCH_MS,
    }
}

/// Look up model rows from the same unmodified fixture on each simulated draw.
fn cached_test_rail(
    memo: &mut RailMemo,
    input: &RailInputs<'_>,
    fixture: &PanelFixture,
) -> Rc<RailModel> {
    let live = fixture.sessions.iter().map(|s| (s.id, s.group.as_str()));
    memo.resolve(input, live.clone(), || build_test_rail(input, live))
}

/// Look up status from the same group fixture on each simulated draw.
fn cached_test_status(
    memo: &mut StatusMemo,
    input: &StatusInputs<'_>,
    fixture: &PanelFixture,
) -> Rc<StatusModel> {
    let sessions = fixture
        .sessions
        .iter()
        .filter(|row| row.group == input.group)
        .map(|s| (s.id, s.name.as_str()));
    memo.resolve(input, sessions, || build_test_status(input, fixture))
}

/// Time the warmed rail memo and its allocation-free live comparison.
#[test]
#[ignore = "synthetic 60-core rail timing"]
fn bench_s_shell_rail_model_60() {
    let fixture = PanelFixture::connecting_fleet();
    let venues = HashMap::new();
    let names = HashMap::new();
    let input = test_rail_inputs(&fixture, &venues, &names);
    let mut memo = RailMemo::default();
    measure("shell_rail_model_60", 500, || {
        cached_test_rail(&mut memo, &input, &fixture)
    });
}

/// Time the warmed status memo with 40 cores connecting or failing.
#[test]
#[ignore = "synthetic 60-core connection status timing"]
fn bench_s_status_bar_connect_60() {
    let _locale = crate::test_locale::force("en");
    let fixture = PanelFixture::connecting_fleet();
    let input = test_status_inputs(&fixture);
    let mut memo = StatusMemo::default();
    measure("status_bar_connect_60", 500, || {
        cached_test_status(&mut memo, &input, &fixture)
    });
}

/// Time rail and status models with the clock popover closed, without constructing Backend.
#[test]
#[ignore = "partial synthetic 60-core Shell model timing"]
fn bench_s_shell_root_draw_60() {
    let _locale = crate::test_locale::force("en");
    let fixture = PanelFixture::connecting_fleet();
    let venues = HashMap::new();
    let names = HashMap::new();
    let rail = test_rail_inputs(&fixture, &venues, &names);
    let status = test_status_inputs(&fixture);
    let mut rail_memo = RailMemo::default();
    let mut status_memo = StatusMemo::default();
    measure("shell_root_draw_60_partial", 500, || {
        (
            cached_test_rail(&mut rail_memo, &rail, &fixture),
            cached_test_status(&mut status_memo, &status, &fixture),
        )
    });
}

/// Compare every virtual item and count against a fresh build, and prove the memo really hits.
fn assert_rail_parity(
    memo: &mut RailMemo,
    input: &RailInputs<'_>,
    fixture: &PanelFixture,
    previous: Option<&Rc<RailModel>>,
) -> Rc<RailModel> {
    let cached = cached_test_rail(memo, input, fixture);
    let fresh = build_test_rail(
        input,
        fixture.sessions.iter().map(|s| (s.id, s.group.as_str())),
    );
    assert_eq!(cached.summary, fresh.summary);
    assert!(cached.items == fresh.items);
    if let Some(previous) = previous {
        assert!(
            !Rc::ptr_eq(previous, &cached),
            "changed rail input reused stale model"
        );
    }
    assert!(Rc::ptr_eq(&cached, &cached_test_rail(memo, input, fixture)));
    cached
}

/// Changing config, diagnostics, session membership, selection or presentation invalidates rail rows.
#[test]
fn rail_memo_matches_fresh_model_across_input_changes() {
    use moon_core::config::{CoreSortMode, Secret, TransportVersion, WorkspaceMembership};
    use moon_core::feed::{ConnFault, ConnFaultKind, CoreEndpoint, CoreStartupState};

    let mut fixture = PanelFixture::connecting_fleet();
    let mut venues = HashMap::new();
    let mut names = HashMap::new();
    let mut memo = RailMemo::default();
    let mut model = assert_rail_parity(
        &mut memo,
        &test_rail_inputs(&fixture, &venues, &names),
        &fixture,
        None,
    );
    let edits: &[fn(&mut PanelFixture)] = &[
        |f| f.config.core_sort = CoreSortMode::AddedNewest,
        |f| f.config.servers[0].uid = 67,
        |f| f.config.servers[0].name = "CORE_RENAMED".into(),
        |f| f.config.servers[0].transport = Some(TransportVersion::V2),
        |f| f.config.servers[0].key = Secret::new("synthetic invalid key"),
        |f| f.config.servers[0].active = false,
        |f| f.config.servers[1].workspace_membership = WorkspaceMembership::ClassicOnly,
        |f| f.config.servers[2].group = "UNIT_02".into(),
        |f| f.sessions[3].group = "UNIT_02".into(),
        |f| {
            f.sessions.pop();
        },
        |f| f.config.servers.swap(0, 1),
        |f| {
            f.config.servers.pop();
        },
        |f| f.store.core_mut(21).unwrap().status = ConnStatus::Ready,
        |f| f.store.core_mut(22).unwrap().startup.state = CoreStartupState::Failed,
        |f| {
            let core = f.store.core_mut(22).unwrap();
            core.fault = Some(ConnFault {
                kind: ConnFaultKind::KeyUnparsable { empty: true },
                identity: Default::default(),
                startup: core.startup,
            });
        },
        |f| f.store.core_mut(20).unwrap().status = ConnStatus::Stage("initializing".into()),
    ];
    for edit in edits {
        edit(&mut fixture);
        model = assert_rail_parity(
            &mut memo,
            &test_rail_inputs(&fixture, &venues, &names),
            &fixture,
            Some(&model),
        );
    }

    venues.insert(
        4,
        moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(1)),
    );
    model = assert_rail_parity(
        &mut memo,
        &test_rail_inputs(&fixture, &venues, &names),
        &fixture,
        Some(&model),
    );
    let mut input = test_rail_inputs(&fixture, &venues, &names);
    input.selected = Some(4);
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.group = "UNIT_02";
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.availability = &|server| crate::workspace::WorkspaceCoreAvailability {
        group_active: false,
        core_active: server.active,
        live_session: false,
        window: crate::workspace::WorkspaceWindowState::Opening,
    };
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.logos_ready = true;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.locale = "ru";
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.grouping.by_exchange = false;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    input.grouping.by_server = true;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    // A fold is a rail input like any other: a click must rebuild the rows, and the unchanged
    // set on the next frame must hit again (`assert_rail_parity` checks both).
    let folded: std::collections::BTreeSet<String> =
        ["server/unknown".to_string()].into_iter().collect();
    input.folded = &folded;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));

    let mut input = test_rail_inputs(&fixture, &venues, &names);
    input.grouping.by_server = true;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    fixture.store.core_mut(4).unwrap().endpoint = Some(CoreEndpoint {
        address: "192.0.2.14".parse().unwrap(),
        port: 1001,
    });
    let mut input = test_rail_inputs(&fixture, &venues, &names);
    input.grouping.by_server = true;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    names.insert("192.0.2.14".into(), "UNIT_03".into());
    let mut input = test_rail_inputs(&fixture, &venues, &names);
    input.grouping.by_server = true;
    model = assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
    fixture.config.servers[5].endpoint_override = "192.0.2.15".into();
    let mut input = test_rail_inputs(&fixture, &venues, &names);
    input.grouping.by_server = true;
    assert_rail_parity(&mut memo, &input, &fixture, Some(&model));
}

/// Compare the connection text, catch-up and license state with the uncached builder.
fn assert_status_parity(
    memo: &mut StatusMemo,
    input: &StatusInputs<'_>,
    fixture: &PanelFixture,
    previous: Option<&Rc<StatusModel>>,
) -> Rc<StatusModel> {
    let cached = cached_test_status(memo, input, fixture);
    assert_eq!(*cached, build_test_status(input, fixture));
    if let Some(previous) = previous {
        assert!(
            !Rc::ptr_eq(previous, &cached),
            "changed status input reused stale model"
        );
    }
    assert!(Rc::ptr_eq(
        &cached,
        &cached_test_status(memo, input, fixture)
    ));
    cached
}

/// Invalidate the diagnosis on connection changes and exactly when report catch-up becomes visible.
#[test]
fn status_memo_matches_fresh_diagnostics_across_input_changes() {
    use moon_core::config::{CoreSortMode, Secret, TransportVersion};
    use moon_core::feed::{
        ConnFault, ConnFaultKind, CoreStartupState, LicenseState, ReportSyncProgress,
    };

    let _locale = crate::test_locale::force("en");
    let mut fixture = PanelFixture::connecting_fleet();
    let mut memo = StatusMemo::default();
    let mut model = assert_status_parity(&mut memo, &test_status_inputs(&fixture), &fixture, None);
    let edits: &[fn(&mut PanelFixture)] = &[
        |f| f.config.core_sort = CoreSortMode::AddedNewest,
        |f| f.config.servers[0].name = "CORE_RENAMED".into(),
        |f| f.config.servers[0].uid = 67,
        |f| f.config.servers[0].transport = Some(TransportVersion::V2),
        |f| f.config.servers[0].key = Secret::new("synthetic invalid key"),
        |f| f.sessions[21].name = "CORE_DOWN".into(),
        |f| f.sessions[22].group = "UNIT_02".into(),
        |f| f.store.core_mut(21).unwrap().status = ConnStatus::Ready,
        |f| f.store.core_mut(22).unwrap().startup.state = CoreStartupState::Failed,
        |f| {
            let core = f.store.core_mut(22).unwrap();
            core.fault = Some(ConnFault {
                kind: ConnFaultKind::KeyUnparsable { empty: true },
                identity: Default::default(),
                startup: core.startup,
            });
        },
        |f| {
            f.store.core_mut(2).unwrap().license = Some(LicenseState {
                paid_version: true,
                ..LicenseState::default()
            })
        },
        |f| f.store.core_mut(2).unwrap().report_sync = Some(ReportSyncProgress::started(EPOCH_MS)),
    ];
    for edit in edits {
        edit(&mut fixture);
        model = assert_status_parity(
            &mut memo,
            &test_status_inputs(&fixture),
            &fixture,
            Some(&model),
        );
    }
    assert!(model.sync_value.is_none());
    let mut input = test_status_inputs(&fixture);
    input.now_ms += 1_999;
    assert!(Rc::ptr_eq(
        &model,
        &cached_test_status(&mut memo, &input, &fixture)
    ));
    input.now_ms += 1;
    model = assert_status_parity(&mut memo, &input, &fixture, Some(&model));
    assert!(model.sync_value.is_some());
    input.locale = "ru";
    rust_i18n::set_locale("ru");
    model = assert_status_parity(&mut memo, &input, &fixture, Some(&model));
    input.group = "UNIT_02";
    assert_status_parity(&mut memo, &input, &fixture, Some(&model));
}

/// Reintroducing unconditional ranking wastes a fleet scan on empty and singleton lists.
#[test]
fn status_lists_skip_rank_table_when_nothing_to_order() {
    let mut config = rail_fleet();
    config.core_sort = moon_core::config::CoreSortMode::AddedNewest;
    for down_len in 0..=2 {
        for sync_len in 0..=2 {
            let mut down = [1, 2][..down_len].to_vec();
            let mut sync = [3, 4][..sync_len].to_vec();
            let mut expected_down = down.clone();
            let mut expected_sync = sync.clone();
            expected_down.reverse();
            expected_sync.reverse();
            let calls = std::cell::Cell::new(0);
            super::sort_status_lists(
                &mut down,
                &mut sync,
                |id| *id,
                |id| *id,
                || {
                    calls.set(calls.get() + 1);
                    moon_core::session::core_order::CoreOrder::new(&config)
                },
            );
            assert_eq!(calls.get(), usize::from(down_len > 1 || sync_len > 1));
            assert_eq!(down, expected_down);
            assert_eq!(sync, expected_sync);
        }
    }
}

/// Both compact and wide bars must visibly separate the version from the website.
#[test]
fn live4_compact_version_keeps_a_group_separator() {
    let source = include_str!("../status_bar.rs");
    let between = source
        .split_once("terminal-version")
        .expect("version")
        .1
        .split_once("moonbot-link")
        .expect("link")
        .0;
    assert!(between.contains("MoonStatusItem::group_separator()"));
    assert!(!between.contains("if !compact"));
}

/// The status memo still uses one fleet index per build, outside the down-core loop.
#[test]
fn shell_status_builds_one_fleet_index_per_model_build() {
    let status = include_str!("../status_bar.rs");
    let render = include_str!("../render.rs");
    assert_eq!(status.matches("FleetModeIndex::new(").count(), 1);
    assert!(status.contains("if conn.down.is_empty()"));
    assert!(!status.contains("crate::conn_diag::fleet_mode_suggestion("));
    assert!(render.contains("self.status_model.resolve("));
}

/// Restoring per-row advice or bypassing rail_inputs disconnects the indexed production path.
#[test]
fn workspace_rail_calls_indexed_inputs() {
    let source: String = include_str!("../workspace.rs")
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<String>();
    let rail = source.split("fn workspace_rail(").nth(1).unwrap();
    assert!(rail.contains("rail_inputs("));
    assert!(!source.contains("fleet_mode_suggestion("));
}

/// Replay the pre-goal linear membership path against the production index at both group sizes.
#[test]
#[ignore]
fn bench_effective_scope_membership_5_and_200() {
    use crate::backend::WorkspaceLiveIndex;
    use moon_core::config::WorkspaceMode;
    use std::hint::black_box;
    let mut config = rail_fleet();
    for (ix, server) in config.servers.iter_mut().enumerate() {
        server.id = ix as u64;
        server.active = true;
        server.group = "Group".into();
    }
    let live: Vec<_> = config
        .servers
        .iter()
        .map(|s| (s.id, s.group.as_str()))
        .collect();
    for size in [5, 200] {
        let cores: Vec<_> = config.servers.iter().take(size).map(|s| s.id).collect();
        let linear =
            || {
                cores
                    .iter()
                    .copied()
                    .filter(|id| {
                        config
                            .servers
                            .iter()
                            .find(|s| s.id == *id && s.group == "Group")
                            .is_some_and(|s| s.active)
                            && live
                                .iter()
                                .any(|(core, group)| core == id && *group == "Group")
                    })
                    .filter(|id| {
                        config.servers.iter().find(|s| s.id == *id).is_none_or(|s| {
                            s.workspace_membership.displays_in(WorkspaceMode::Classic)
                        })
                    })
                    .collect::<Vec<_>>()
            };
        let indexed = || {
            let index = WorkspaceLiveIndex::new(black_box(&config.servers), live.iter().copied());
            cores
                .iter()
                .copied()
                .filter(|id| {
                    index.server("Group", *id).is_some_and(|s| s.active) && index.live("Group", *id)
                })
                .filter(|id| index.displayed(Some(WorkspaceMode::Classic), *id))
                .collect::<Vec<_>>()
        };
        assert_eq!(linear(), indexed());
        for (label, run) in [
            ("pre_goal", &linear as &dyn Fn() -> Vec<u64>),
            ("whole_fleet", &indexed),
        ] {
            let started = std::time::Instant::now();
            for _ in 0..10_000 {
                black_box(run());
            }
            println!(
                "effective_scope_membership size={size} {label} ns/iter={}",
                started.elapsed().as_nanos() / 10_000
            );
        }
    }
}

/// Synthetic fleet includes duplicate identities whose group and preset semantics differ.
fn rail_fleet() -> moon_core::config::AppConfig {
    use moon_core::config::{
        FeedFlags, Secret, ServerConfig, TransportVersion, WorkspaceMembership,
    };
    let mut config = moon_core::config::AppConfig::headless(Vec::new());
    config.servers = (0..200)
        .map(|index| {
            let id = if index >= 198 { 7 } else { index };
            ServerConfig {
                id,
                uid: index,
                name: format!("core-{:03}", 200 - index),
                active: index % 4 != 0,
                feed: FeedFlags::default(),
                key: Secret::new("synthetic"),
                replacement_key: None,
                endpoint_override: String::new(),
                endpoint_to_station: false,
                group: format!("G{}", index % 3),
                market: "BTCUSDT".into(),
                color: [0, 0, 0],
                synthetic: true,
                chart_bundle: String::new(),
                default_alert_strategy: 0,
                own_trade_config: false,
                strat_slots: None,
                manual_strategy: None,
                trade: None,
                transport: Some(if index % 2 == 0 {
                    TransportVersion::V1
                } else {
                    TransportVersion::V2
                }),
                workspace_membership: if index % 5 == 0 {
                    WorkspaceMembership::ClassicOnly
                } else {
                    WorkspaceMembership::default()
                },
                total_mode: Default::default(),
            }
        })
        .collect();
    config
}

/// Synthetic lifecycle facts exercise active, live, missing, and opening groups.
fn rail_availability(
    group: &str,
    server: Option<&moon_core::config::ServerConfig>,
    live_session: bool,
) -> crate::workspace::WorkspaceCoreAvailability {
    crate::workspace::WorkspaceCoreAvailability {
        group_active: group != "G2",
        core_active: server.is_some_and(|server| server.active),
        live_session,
        window: match group {
            "G0" => crate::workspace::WorkspaceWindowState::Live,
            "G1" => crate::workspace::WorkspaceWindowState::Opening,
            _ => crate::workspace::WorkspaceWindowState::Missing,
        },
    }
}

/// A machine for every third core uid, so the oracle catches a machine attached to the wrong row
/// after canonical reordering.
fn rail_machine(server: &moon_core::config::ServerConfig) -> Option<std::net::IpAddr> {
    server.uid.is_multiple_of(3).then(|| {
        std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            203,
            0,
            113,
            (server.uid % 200) as u8,
        ))
    })
}

/// Independent old per-row searches pin duplicate membership, order, lifecycle, and advice.
#[test]
fn rail_inputs_match_per_core_linear_path() {
    use moon_core::config::{CoreSortMode, WorkspaceMode};
    let mut config = rail_fleet();
    config.servers[198].group = "G1".into();
    config.servers[198].active = false;
    config.servers[199].group = "G0".into();
    config.servers[199].workspace_membership = moon_core::config::WorkspaceMembership::ClassicOnly;
    let live: Vec<_> = config
        .servers
        .iter()
        .enumerate()
        .filter(|(index, _)| index % 4 != 0)
        .map(|(_, server)| (server.id, server.group.as_str()))
        .collect();
    let mut ready = moon_core::session::store::CoreData::default();
    ready.status = ConnStatus::Ready;
    let get_core = |id| (id % 3 != 0).then_some(&ready);
    let get_venue = |server: &moon_core::config::ServerConfig| {
        server
            .id
            .is_multiple_of(2)
            .then(|| moon_core::venue::CoreVenue::identify(1, "", None))
    };
    let index = crate::backend::WorkspaceLiveIndex::new(&config.servers, live.iter().copied());
    for id in [7, 8, 198, 999] {
        for group in ["G0", "G1", "G2", "missing"] {
            assert_eq!(
                index.server(group, id).map(|server| server.uid),
                config
                    .servers
                    .iter()
                    .find(|server| server.id == id && server.group == group)
                    .map(|server| server.uid)
            );
            assert_eq!(
                index.live(group, id),
                live.iter()
                    .any(|&(core, owner)| core == id && owner == group)
            );
        }
        for preset in [
            None,
            Some(WorkspaceMode::Classic),
            Some(WorkspaceMode::AutoTrading),
        ] {
            assert_eq!(
                index.displayed(preset, id),
                preset.is_none_or(|preset| config
                    .servers
                    .iter()
                    .find(|server| server.id == id)
                    .is_none_or(|server| server.workspace_membership.displays_in(preset)))
            );
        }
    }
    for mode in [
        CoreSortMode::Name,
        CoreSortMode::AddedOldest,
        CoreSortMode::AddedNewest,
    ] {
        config.core_sort = mode;
        let order = moon_core::session::core_order::CoreOrder::new(&config);
        let actual = super::rail_inputs(
            &config.servers,
            &order,
            live.iter().copied(),
            get_core,
            get_venue,
            rail_availability,
            rail_machine,
        );
        let mut servers = config.servers.clone();
        order.sort_by(&mut servers, |server| server.id);
        let expected: Vec<_> = servers
            .iter()
            .map(|server| {
                let core = get_core(server.id);
                crate::workspace::WorkspaceRosterInput {
                    core: server.id,
                    name: server.name.clone(),
                    group: server.group.clone(),
                    venue: get_venue(server),
                    availability: rail_availability(
                        &server.group,
                        config.servers.iter().find(|candidate| {
                            candidate.id == server.id && candidate.group == server.group
                        }),
                        live.iter()
                            .any(|&(id, group)| id == server.id && group == server.group),
                    ),
                    ready: core.is_some_and(|core| core.status == ConnStatus::Ready),
                    connection: core.map(|core| core.status.clone()),
                    startup: core.map(|core| core.startup).unwrap_or_default(),
                    fault: core.and_then(|core| core.fault.clone()),
                    mode_suggestion: crate::conn_diag::fleet_mode_suggestion(
                        server.id,
                        &servers,
                        |id| get_core(id).is_some_and(|core| core.status == ConnStatus::Ready),
                    ),
                    server: rail_machine(server),
                }
            })
            .filter(|input| {
                config
                    .servers
                    .iter()
                    .find(|server| server.id == input.core)
                    .is_none_or(|server| {
                        server
                            .workspace_membership
                            .displays_in(WorkspaceMode::AutoTrading)
                    })
            })
            .collect();
        assert_eq!(actual, expected);
    }
}

/// Measure production input assembly including fleet order, lookups, advice, and filtering.
#[test]
#[ignore]
fn bench_workspace_rail_inputs_200() {
    let config = rail_fleet();
    let live: Vec<_> = config
        .servers
        .iter()
        .map(|server| (server.id, server.group.as_str()))
        .collect();
    let mut ready = moon_core::session::store::CoreData::default();
    ready.status = ConnStatus::Ready;
    let start = std::time::Instant::now();
    for _ in 0..2000 {
        let config = std::hint::black_box(&config);
        let order = moon_core::session::core_order::CoreOrder::new(config);
        std::hint::black_box(super::rail_inputs(
            &config.servers,
            &order,
            live.iter().copied(),
            |id| (id % 3 != 0).then_some(&ready),
            |_| None,
            rail_availability,
            |_| None,
        ));
    }
    println!(
        "bench_workspace_rail_inputs_200 ns/iter={}",
        start.elapsed().as_nanos() / 2000
    );
}

#[cfg(feature = "debug-tools")]
use gpui::{AppContext as _, Context, EventEmitter};

use crate::workspace::{WorkspaceCoreStatus, WorkspaceRailDensity, WorkspaceRosterRow};

use moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_MIN;
use moon_core::feed::{ConnStatus, CoreInitStep, CoreStartupState, CoreStartupStatus};
#[cfg(feature = "debug-tools")]
use moon_ui::DockEvent;
use moon_ui::{DockTopologyByName, DockTopologyNode};

use super::topology::auto_workspace_tab_is_eligible;

#[cfg(feature = "debug-tools")]
use super::{
    DeferredAutoTopologyGuard, auto_workspace_tab_to_persist,
    auto_workspace_topology_is_persistable, defer_auto_topology_guard_release,
};
use super::{
    RailItem, append_core_section_items, auto_classic_only_panel_names,
    auto_only_detached_panel_names, auto_workspace_activation_fallback, core_rail_metrics,
    default_auto_workspace_topology, ensure_auto_topology_contains_panel, fitted_auto_rail_width,
    icon_workspace_summary, rehome_auto_panel, resolved_auto_workspace_tab, workspace_core_tooltip,
    workspace_status_label_visible,
};
use crate::window::detached::DetachedSpec;

/// Minimal event source used to exercise GPUI's queued subscription delivery.
#[cfg(feature = "debug-tools")]
struct DockEventSource;

#[cfg(feature = "debug-tools")]
impl EventEmitter<DockEvent> for DockEventSource {}

/// Minimal owner with the same deferred topology-guard contract as Shell.
#[cfg(feature = "debug-tools")]
struct AutoGuardHarness {
    applying_topology: bool,
    guard_generation: u64,
    saved_tab: String,
    topology_writes: usize,
}

#[cfg(feature = "debug-tools")]
impl DeferredAutoTopologyGuard for AutoGuardHarness {
    fn release_auto_topology_guard(&mut self, generation: u64) {
        if self.guard_generation == generation {
            self.applying_topology = false;
        }
    }
}

/// Build one rail row without coupling branch-shape expectations to roster derivation.
fn rail_row(core: u64) -> WorkspaceRosterRow {
    WorkspaceRosterRow {
        fault: None,
        mode_suggestion: None,
        core,
        name: format!("Core {core}"),
        group: "G1".to_string(),
        status: WorkspaceCoreStatus::Ready,
        selectable: true,
        selected: false,
        connection: Some(ConnStatus::Ready),
        startup: CoreStartupStatus::default(),
    }
}

/// Replacing the problem hover with the generic core identity line must fail: the operator would
/// again lose the exact live stage and the transport evidence needed to explain a stuck server.
#[test]
fn problem_hover_keeps_connection_stage_and_complete_startup_diagnostics() {
    let _locale = crate::test_locale::force("en");
    let mut row = rail_row(18);
    row.status = WorkspaceCoreStatus::Problem;
    row.connection = Some(ConnStatus::Failed("authentication refused".to_string()));
    row.startup = CoreStartupStatus {
        state: CoreStartupState::Failed,
        current_step: Some(CoreInitStep::AuthCheck),
        completed_mask: 1,
        path_mtu_bytes: Some(1400),
        ..CoreStartupStatus::default()
    };

    let tooltip = workspace_core_tooltip(&row);

    assert!(tooltip.contains("authentication refused"));
    assert!(tooltip.contains("(1/9)"));
    assert!(tooltip.contains("MTU: 1400"));
}

/// Catches making Ready rows render the same trailing label as failures in
/// `shell/workspace.rs:workspace_status_label_visible`; long server names would be truncated by a
/// redundant "Ready" even though the green dot already communicates health.
#[test]
fn ready_rows_keep_name_width_while_failures_remain_explicit() {
    assert!(!workspace_status_label_visible(
        WorkspaceCoreStatus::Ready,
        WorkspaceRailDensity::Full,
    ));
    for status in [
        WorkspaceCoreStatus::Disabled,
        WorkspaceCoreStatus::Unavailable,
        WorkspaceCoreStatus::Problem,
    ] {
        assert!(workspace_status_label_visible(
            status,
            WorkspaceRailDensity::Full,
        ));
        assert!(!workspace_status_label_visible(
            status,
            WorkspaceRailDensity::Compact,
        ));
    }
}

/// Replacing `shell/workspace.rs:fitted_auto_rail_width` with the raw preference or flooring its
/// maximum at Compact must fail: a narrow group window would squeeze the dock or choose the wrong
/// density instead of fitting the shared rail down to Icon.
#[test]
fn global_rail_preference_is_fitted_per_window_without_redefining_it() {
    let preferred = 500.0;
    assert_eq!(fitted_auto_rail_width(preferred, 1_000.0, 1.0), 500.0);
    assert_eq!(
        fitted_auto_rail_width(preferred, 700.0, 1.0),
        280.0,
        "the local window may fit the rail while the caller retains the 500 px preference"
    );
    let narrow_width = fitted_auto_rail_width(preferred, 520.0, 1.0);
    assert_eq!(narrow_width, 100.0);
    assert_eq!(520.0 - narrow_width, 420.0);
    assert_eq!(
        crate::workspace::workspace_rail_density(narrow_width),
        WorkspaceRailDensity::Icon
    );

    let workspace = include_str!("../workspace.rs");
    let body = workspace
        .split("pub(super) fn workspace_body")
        .nth(1)
        .and_then(|tail| tail.split("fn workspace_rail").next())
        .expect("workspace body must keep a bounded implementation");
    let fitted = body
        .find("let rail_width = fitted_auto_rail_width(")
        .expect("body must derive its effective fitted rail width");
    let density = body
        .find("workspace_rail_density(rail_width)")
        .expect("density must use the fitted effective width");
    assert!(fitted < density);

    let init = include_str!("../init.rs");
    let bounds_observer = init
        .split("cx.observe_window_bounds(window")
        .nth(1)
        .and_then(|tail| tail.split(".detach();").next())
        .expect("Shell must keep its native bounds observer");
    assert!(
        bounds_observer.contains("this.sync_auto_rail_width(window, cx)"),
        "native resize and DPI changes must reconcile the live MoonResizableState"
    );
}

/// Removing Log from the upper tabs or restoring the third compact split in
/// `shell/workspace.rs:default_auto_workspace_topology` must fail: first-time Auto users would
/// again get an independently split Log instead of the requested shared top tab strip.
#[test]
fn first_auto_workspace_keeps_log_in_the_flexible_upper_tabs() {
    let topology = default_auto_workspace_topology();
    let DockTopologyNode::Split {
        horizontal,
        items,
        sizes,
    } = topology.center
    else {
        panic!("the first Auto topology must be a vertical split");
    };
    assert!(!horizontal);
    assert_eq!(items.len(), 2);
    assert_eq!(sizes.len(), 2);
    assert_eq!(sizes[0], None, "the upper operational tabs must flex");
    let DockTopologyNode::Tabs { names } = &items[0] else {
        panic!("the flexible upper region must retain the primary tab strip");
    };
    assert_eq!(names.first().map(String::as_str), Some("ChartTabs"));
    assert!(names.iter().any(|name| name == "Report"));
    assert!(names.iter().any(|name| name == "Log"));
    assert!(!names.iter().any(|name| name == "News"));
    assert!(!names.iter().any(|name| name == "Orders"));
    assert_eq!(
        items[1],
        DockTopologyNode::Panel {
            name: "Orders".to_string()
        }
    );
}

/// Replacing the Orders preferred height in
/// `shell/workspace.rs:default_auto_workspace_topology` with the old 260 px value must fail:
/// first-time Auto users would lose the four additional visible order rows they requested.
#[test]
fn first_auto_workspace_adds_exactly_four_rows_to_orders() {
    let topology = default_auto_workspace_topology();
    let DockTopologyNode::Split { sizes, .. } = topology.center else {
        panic!("the first Auto topology must be a vertical split");
    };
    assert_eq!(
        sizes[1],
        Some(260.0 + 4.0 * crate::design::TABLE_ROW_H),
        "Orders must be exactly four design table rows taller than the old seed"
    );
}

/// Removing the topology insertion in `shell/workspace.rs:ensure_auto_topology_contains_panel`
/// must fail: an Auto reveal for Assets omitted by saved `auto_dock.json` would remain a silent
/// no-op rather than making Assets available for activation.
#[test]
fn auto_surface_reveal_inserts_absent_panel_into_saved_topology() {
    let mut topology = DockTopologyByName::tab_preset(["ChartTabs", "Report"]);

    ensure_auto_topology_contains_panel(&mut topology, "Assets");

    assert!(
        topology.panel_names().iter().any(|name| name == "Assets"),
        "the requested Auto surface must become part of the saved topology"
    );
}

/// Returning the end of the strip from `shell/workspace.rs:auto_panel_insert_index` must fail:
/// Assets would appear after Core Status instead of between Report and Core Status in a repaired
/// Auto tab strip.
#[test]
fn auto_surface_reveal_preserves_the_shared_panel_order() {
    let mut topology = DockTopologyByName::tab_preset(["ChartTabs", "Report", "CoreStatus", "Log"]);

    ensure_auto_topology_contains_panel(&mut topology, "Assets");

    assert_eq!(
        topology.panel_names(),
        vec![
            "ChartTabs".to_string(),
            "Report".to_string(),
            "Assets".to_string(),
            "CoreStatus".to_string(),
            "Log".to_string(),
        ],
        "Assets must be inserted after Report and before Core Status"
    );
}

/// Removing the duplicate-name guard in `shell/workspace.rs:ensure_auto_topology_contains_panel`
/// must fail: repeated reveal notifications would create duplicate Assets tabs in the saved Auto
/// topology.
#[test]
fn repeated_auto_surface_reveal_does_not_duplicate_the_panel() {
    let mut topology = DockTopologyByName::tab_preset(["ChartTabs", "Report"]);

    ensure_auto_topology_contains_panel(&mut topology, "Assets");
    ensure_auto_topology_contains_panel(&mut topology, "Assets");

    assert_eq!(
        topology
            .panel_names()
            .iter()
            .filter(|name| name.as_str() == "Assets")
            .count(),
        1,
        "a second reveal must leave the repaired topology unchanged"
    );
}

/// Skipping split children in `shell/workspace.rs:insert_auto_panel_name` must fail: an omitted
/// Assets surface would be added beside Orders rather than to the upper operational tab strip.
#[test]
fn auto_surface_reveal_repairs_the_upper_tabs_before_the_orders_leaf() {
    let mut topology = DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                DockTopologyNode::Tabs {
                    names: ["ChartTabs", "Report", "CoreStatus", "Log"]
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                },
                DockTopologyNode::Panel {
                    name: "Orders".to_string(),
                },
            ],
            sizes: vec![None, Some(260.0 + 4.0 * crate::design::TABLE_ROW_H)],
        },
        left: None,
        right: None,
        bottom: None,
    };

    ensure_auto_topology_contains_panel(&mut topology, "Assets");

    let DockTopologyNode::Split { items, .. } = &topology.center else {
        panic!("the repaired Auto topology must retain its vertical split");
    };
    let DockTopologyNode::Tabs { names } = &items[0] else {
        panic!("Assets must be repaired into the upper tab strip");
    };
    assert_eq!(
        names,
        &[
            "ChartTabs".to_string(),
            "Report".to_string(),
            "Assets".to_string(),
            "CoreStatus".to_string(),
            "Log".to_string(),
        ]
    );
    assert_eq!(
        items[1],
        DockTopologyNode::Panel {
            name: "Orders".to_string(),
        },
        "Orders must remain the lower leaf, not become an Assets sibling"
    );
}

/// Reordering the saved-topology lookup after the fallback or restoring default-only tab
/// activation in `Shell::apply_workspace_mode` must fail: a valid user layout would be reset, or a
/// returning Auto session would ignore its independent persisted tab preference.
#[test]
fn saved_auto_topology_and_tab_preference_are_applied_independently() {
    let source = include_str!("../workspace.rs");
    let auto_branch = source
        .split("WorkspaceMode::AutoTrading =>")
        .nth(1)
        .and_then(|tail| tail.split("WorkspaceMode::Classic =>").next())
        .expect("workspace mode application must retain distinct Auto and Classic branches");
    let saved = auto_branch
        .find(".auto_dock_topology()")
        .expect("persisted Auto topology must be consulted");
    let fallback = auto_branch
        .find(".unwrap_or_else(default_auto_workspace_topology)")
        .expect("only a missing topology may use the first-run seed");
    let preference = auto_branch
        .find("backend.auto_workspace_tab(&self.group)")
        .expect("the group Auto tab preference must be read independently");
    let activation = auto_branch
        .find("dock.activate_panel_by_name(&active_panel")
        .expect("every Auto application must activate the resolved preference");
    assert!(saved < fallback && fallback < preference && preference < activation);
    assert!(!auto_branch.contains("is_default_topology"));
}

/// Removing a Classic-only panel from the helper or accepting any excluded surface in
/// `auto_workspace_tab_is_eligible` must fail: restart would restore an unavailable Auto tab.
#[test]
fn only_auto_top_strip_surfaces_are_persistable() {
    let classic_only = auto_classic_only_panel_names()
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        classic_only,
        std::collections::HashSet::from([
            "News",
            "Alerts",
            "Coins",
            "BtcMini",
            "DetectsStrip",
            "ExchangeBooks",
        ])
    );
    for eligible in [
        "ChartTabs",
        "Report",
        "Assets",
        "CoreStatus",
        "Log",
        "Detects",
    ] {
        assert!(auto_workspace_tab_is_eligible(eligible), "{eligible}");
    }
    for ineligible in ["Orders", "Unknown", ""] {
        assert!(!auto_workspace_tab_is_eligible(ineligible), "{ineligible}");
    }
    for ineligible in classic_only {
        assert!(!auto_workspace_tab_is_eligible(ineligible), "{ineligible}");
    }
}

/// Returning either stale Classic-only name from `resolved_auto_workspace_tab` must fail: Auto
/// would reveal a suspended panel instead of Report, while a valid saved choice must remain intact.
#[test]
fn stale_auto_tab_values_fall_back_without_replacing_valid_choices() {
    assert_eq!(resolved_auto_workspace_tab(Some("Assets")), "Assets");
    for panel_name in auto_classic_only_panel_names() {
        assert_eq!(resolved_auto_workspace_tab(Some(panel_name)), "Report");
    }
    assert_eq!(resolved_auto_workspace_tab(Some("future-panel")), "Report");
    assert_eq!(resolved_auto_workspace_tab(None), "Report");
}

/// Removing the failed-activation branch from
/// `shell/workspace.rs:auto_workspace_activation_fallback` must fail: a saved eligible panel that
/// is absent from the actual topology would leave Auto on an arbitrary tab instead of Report.
#[test]
fn absent_saved_eligible_tab_falls_back_to_report_without_rewriting_it() {
    let saved = resolved_auto_workspace_tab(Some("Assets"));
    let topology = DockTopologyByName::tab_preset(["ChartTabs", "Report"]);
    let activated = topology.panel_names().iter().any(|name| name == saved);

    assert!(
        !activated,
        "the independent topology intentionally omits Assets"
    );
    assert_eq!(
        auto_workspace_activation_fallback(activated),
        Some("Report")
    );
    assert_eq!(
        saved, "Assets",
        "presence fallback must not rewrite the saved value"
    );

    let source = include_str!("../workspace.rs");
    let auto_branch = source
        .split("WorkspaceMode::AutoTrading =>")
        .nth(1)
        .and_then(|tail| tail.split("WorkspaceMode::Classic =>").next())
        .expect("workspace mode application must retain a bounded Auto branch");
    let guard = auto_branch
        .find("begin_auto_topology_application()")
        .expect("fallback must begin inside the topology guard");
    let fallback = auto_branch
        .find("auto_workspace_activation_fallback(activated)")
        .expect("failed activation must resolve a presence fallback");
    let report = auto_branch
        .find("dock.activate_panel_by_name(fallback, window, dock_cx)")
        .expect("presence fallback must immediately activate Report");
    let release = auto_branch
        .find("finish_auto_topology_application(guard_generation, cx)")
        .expect("topology guard must be released only after fallback activation");
    assert!(guard < fallback && fallback < report && report < release);
    assert!(!auto_branch.contains("set_auto_workspace_tab"));
}

/// Restoring the ready/configured fraction in `shell/workspace.rs:icon_workspace_summary` must
/// fail: a 200-core rail would exceed the accepted three-character Icon summary budget at 52 px.
/// Re-pinned for goal B (Auto workspace rail): the summary used to have ONE truncating child for
/// every density (`div().min_w_0().truncate().text_center().child(summary_text)`), which
/// plan-B.md Step 3 replaces with a segmented alarm render for Full/Compact density inside the
/// SAME full-width centered group. Icon density keeps routing through `icon_workspace_summary`'s
/// bounded output either way (the plan does not change that let-binding), which is what actually
/// protects the 52 px density this test is named for — that half of the old pin still holds.
/// AUTHOR-stage: the exact Icon-density wrapper shape (colour added per plan-B.md Step 3) is NOT
/// verified against real code yet, so the old exact-chain pin covering it is dropped rather than
/// guessed; PROVE must add it back once the implementation exists.
#[test]
fn icon_summary_stays_bounded_for_two_hundred_cores() {
    let summary = icon_workspace_summary(200);
    assert_eq!(summary, "200");
    assert!(summary.chars().count() <= 3);

    let source = include_str!("../workspace.rs");
    let rail = source
        .split("fn workspace_rail")
        .nth(1)
        .expect("workspace rail must retain a bounded implementation");
    let rail = rail.split_whitespace().collect::<String>();
    assert!(
        rail.contains(".child(div().w_full().min_w_0().flex().justify_center()")
            && rail.contains("icon_workspace_summary("),
        "the summary must stay inside the full-width centered group, and Icon density must keep \
         routing through icon_workspace_summary's bounded output"
    );
}

/// A2 (band A) — the three new locale segments (`workspace.summary_cores/_ready/_problem`) must
/// still compose the EXACT sentence `workspace.summary` renders, joined by the code-side " · "
/// separator, in every shipped locale — or a translator editing one segment silently desyncs the
/// rail from its own tooltip (which still reads the frozen `workspace.summary` string) in that one
/// locale only, invisible to anyone reading the source. `locales/<lang>/workspace.<lang>.yml`, the NEW keys
/// against the deliberately UNCHANGED `workspace.summary` (plan-B.md Step 3).
///
/// The oracle (`workspace.summary`) is independent of the code under test: it is the pre-existing,
/// untouched sentence: this composes the NEW keys and checks they still equal it, never the other
/// way around. Verified against the pinned `rust-i18n 4.2.1` (Cargo.lock): `t!(key, locale = "de",
/// name = "Jason")` is a documented form
/// (`rust-i18n-4.2.1/src/lib.rs` doc example), so this asserts through the real macro rather than
/// re-parsing the YAML.
///
/// Future edit that must redden this: change `workspace.summary_ready`'s `en` value from
/// `ready: %{n}` to `Ready: %{n}`, or drop the `es` sibling of any one of the three new keys.
#[test]
fn rail_summary_segments_still_compose_the_frozen_summary_sentence_per_locale() {
    let _locale = crate::test_locale::force("en");
    const SEP: &str = " · ";
    let cases: [(u32, u32, u32); 2] = [(56, 41, 3), (7, 7, 0)];
    for locale in ["ru", "en", "es"] {
        for (configured, ready, problem) in cases {
            let sentence = rust_i18n::t!(
                "workspace.summary",
                locale = locale,
                configured = configured,
                ready = ready,
                problem = problem
            )
            .to_string();
            let composed = format!(
                "{}{SEP}{}{SEP}{}",
                rust_i18n::t!("workspace.summary_cores", locale = locale, n = configured),
                rust_i18n::t!("workspace.summary_ready", locale = locale, n = ready),
                rust_i18n::t!("workspace.summary_problem", locale = locale, n = problem),
            );
            assert_eq!(
                composed, sentence,
                "locale {locale}, configured={configured} ready={ready} problem={problem}: the \
                 three segments must compose the frozen workspace.summary sentence"
            );
        }
    }
}

/// Catches clearing the topology guard in `Shell::apply_workspace_mode` before GPUI delivers
/// queued dock effects: fallback Report would overwrite an unknown saved tab and the generated
/// layout event would be persisted as if the operator changed it.
#[cfg(feature = "debug-tools")]
#[gpui::test]
fn deferred_guard_suppresses_programmatic_dock_events_until_delivery(
    cx: &mut gpui::TestAppContext,
) {
    let (source, harness) = cx.update(|cx| {
        let source = cx.new(|_| DockEventSource);
        let harness = cx.new({
            let source = source.clone();
            move |cx: &mut Context<AutoGuardHarness>| {
                cx.subscribe(&source, |this, _, event: &DockEvent, _| match event {
                    DockEvent::PanelActivated { panel_name } => {
                        if let Some(panel_name) =
                            auto_workspace_tab_to_persist(true, this.applying_topology, panel_name)
                        {
                            this.saved_tab = panel_name.to_string();
                        }
                    }
                    DockEvent::LayoutChanged => {
                        if auto_workspace_topology_is_persistable(true, this.applying_topology) {
                            this.topology_writes += 1;
                        }
                    }
                    _ => {}
                })
                .detach();
                AutoGuardHarness {
                    applying_topology: false,
                    guard_generation: 0,
                    saved_tab: "future-panel".to_string(),
                    topology_writes: 0,
                }
            }
        });
        (source, harness)
    });

    cx.update(|cx| {
        harness.update(cx, |state, cx| {
            state.guard_generation = state.guard_generation.wrapping_add(1);
            state.applying_topology = true;
            let generation = state.guard_generation;
            source.update(cx, |_, cx| {
                cx.emit(DockEvent::PanelActivated {
                    panel_name: "Report".into(),
                });
                cx.emit(DockEvent::LayoutChanged);
            });
            defer_auto_topology_guard_release(cx.entity().downgrade(), generation, cx);
        });
    });
    cx.run_until_parked();

    cx.update(|cx| {
        let state = harness.read(cx);
        assert_eq!(
            state.saved_tab, "future-panel",
            "programmatic fallback must not rewrite a stale persisted value"
        );
        assert_eq!(
            state.topology_writes, 0,
            "programmatic layout effects must not enter topology persistence"
        );
        assert!(!state.applying_topology, "the deferred guard must release");
    });

    cx.update(|cx| {
        source.update(cx, |_, cx| {
            cx.emit(DockEvent::PanelActivated {
                panel_name: "Assets".into(),
            });
            cx.emit(DockEvent::LayoutChanged);
        });
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let state = harness.read(cx);
        assert_eq!(state.saved_tab, "Assets");
        assert_eq!(state.topology_writes, 1);
    });
}

/// Catches restoring the Full-row connector, dot, gaps, or padding in
/// `shell/workspace.rs:core_rail_metrics` for Icon density: the 52 px minimum would leave no
/// readable space for even the one-character core label.
#[test]
fn icon_core_geometry_reserves_a_deterministic_label_budget() {
    let metrics = core_rail_metrics(WorkspaceRailDensity::Icon);
    let occupied = 2.0 * metrics.horizontal_padding
        + metrics.connector_width
        + metrics.dot_size
        + 2.0 * metrics.gap;
    let label_budget = AUTO_WORKSPACE_RAIL_WIDTH_MIN - occupied;
    assert!(
        label_budget >= 16.0,
        "Icon core chrome may occupy at most 36 px of the 52 px minimum, got {occupied}"
    );
}

/// Catches dropping `RailItem::Core::is_last_in_section` or marking every leaf terminal in
/// `shell/workspace.rs:append_core_section_items`: the branch stem would either continue through
/// the section boundary or break between sibling cores.
#[test]
fn core_section_shape_marks_only_the_final_leaf_terminal() {
    let mut items = Vec::new();
    append_core_section_items(
        &mut items,
        vec![rail_row(10), rail_row(20), rail_row(30)],
        false,
    );
    let actual = items
        .into_iter()
        .map(|item| match item {
            RailItem::Core {
                row,
                is_last_in_section,
                ..
            } => (row.core, is_last_in_section),
            _ => panic!("core section helper must append only core leaves"),
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, vec![(10, false), (20, false), (30, true)]);

    let mut singleton = Vec::new();
    append_core_section_items(&mut singleton, vec![rail_row(40)], false);
    assert!(matches!(
        singleton.as_slice(),
        [RailItem::Core {
            is_last_in_section: true,
            ..
        }]
    ));
}

/// Routing `DockEvent::PanelActivated` through topology persistence or removing the transition
/// guard must fail: a real eligible activation should dirty only the per-group layout preference,
/// while Auto installation and its fallback activation must not overwrite the user's choice.
#[test]
fn auto_panel_activation_has_a_narrow_guarded_persistence_path() {
    let init = include_str!("../init.rs");
    let arm = init
        .split("DockEvent::PanelActivated { panel_name } =>")
        .nth(1)
        .and_then(|tail| tail.split("DockEvent::TabContextMenu").next())
        .expect("Dock activation must have an explicit event arm");
    assert!(arm.contains("auto_workspace_tab_to_persist("));
    assert!(arm.contains("this.applying_auto_topology"));
    assert!(arm.contains("backend.set_auto_workspace_tab(&group, panel_name)"));
    assert!(arm.contains("return;"));
    assert!(!arm.contains("set_auto_dock_topology"));

    let backend = include_str!("../../backend/workspace_scope.rs");
    let setter = backend
        .split("pub(crate) fn set_auto_workspace_tab")
        .nth(1)
        .and_then(|tail| {
            tail.split("pub(crate) fn workspace_core_availability")
                .next()
        })
        .expect("Backend must retain a bounded Auto tab writer");
    assert!(setter.contains("self.layout_dirty = true"));
    assert!(!setter.contains("publish_workspace_revision"));
    assert!(!setter.contains("publish_auto_workspace_layout_revision"));
}

/// Removing either shared Classic-only exclusion in `auto_only_detached_panel_names` must fail:
/// stale detached state would recreate News or Figures inside Auto with a second panel identity.
#[test]
fn live_classic_panel_name_outranks_a_stale_detached_record() {
    let classic = vec!["ChartTabs".to_string(), "Orders".to_string()];
    let detached = vec![
        DetachedSpec::new("G1".to_string(), "Orders".to_string()),
        DetachedSpec::new("G1".to_string(), "Log".to_string()),
        DetachedSpec::new("G1".to_string(), "Log".to_string()),
        DetachedSpec::new("G1".to_string(), "News".to_string()),
        DetachedSpec::new("G1".to_string(), "Alerts".to_string()),
        DetachedSpec::new("G2".to_string(), "Assets".to_string()),
    ];

    assert_eq!(
        auto_only_detached_panel_names("G1", &classic, &detached),
        vec!["Log".to_string()],
        "only a unique detached name absent from the live Classic dock needs an Auto instance"
    );
}

/// Rebuilding either docked Classic-only panel or omitting `classic_only_panels` from restoration
/// must fail: selection, zoom, and local state survive only when each exact retained `Rc` returns.
#[test]
fn docked_classic_only_panels_are_taken_before_auto_and_restore_the_same_identities() {
    let source = include_str!("../workspace.rs");
    let mode = source
        .split("pub(super) fn apply_workspace_mode")
        .nth(1)
        .and_then(|tail| tail.split("fn sync_auto_dock_topology").next())
        .expect("workspace mode application must remain bounded");
    let names = mode
        .find("auto_classic_only_panel_names()")
        .expect("Auto entry must iterate the shared Classic-only name helper");
    let take = mode
        .find("dock.take_panel_by_name(panel_name, window, dock_cx)")
        .expect("Auto entry must extract each exact docked Classic-only identity");
    let apply_auto = mode
        .find("dock.apply_topology_by_name(")
        .expect("Auto topology must still be applied");
    let retain = mode
        .find("self.classic_only_panels = classic_only_panels")
        .expect("the extracted identities must be retained by Shell");
    let restore = mode
        .find("self.classic_only_panels.clone()")
        .expect("Classic named-layout restoration must receive the retained identity");
    let clear = mode
        .rfind("self.classic_only_panels.clear()")
        .expect("retained identities must be released only after restoration");
    assert!(
        names < take
            && take < apply_auto
            && apply_auto < retain
            && retain < restore
            && restore < clear
    );
}

/// Strip `//` line comments before a source-slicing assertion runs, so prose that merely NAMES a
/// call under discussion (e.g. an explanatory comment quoting `resize_panel_silently`) can't
/// satisfy an assertion whose actual code was deleted or swapped.
fn code_only(body: &str) -> String {
    body.lines()
        .map(|line| match line.find("//") {
            Some(at) => &line[..at],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replacing `resize_panel_silently` in `shell/workspace.rs:sync_auto_rail_width` with the emitting
/// resize API must fail: a narrow window would publish its fitted width as a new global preference
/// and shrink every other Auto workspace.
#[test]
fn window_local_rail_fitting_does_not_emit_a_preference_resize() {
    let source = include_str!("../workspace.rs");
    let body = code_only(
        source
            .split("pub(super) fn sync_auto_rail_width")
            .nth(1)
            .and_then(|tail| tail.split("pub(super) fn apply_workspace_mode").next())
            .expect("Auto rail synchronization must retain a bounded implementation"),
    );
    assert!(body.contains("resize_panel_silently"));
    assert!(!body.contains("state.resize_panel("));
}

/// Deleting the `is_resizing()` early return in `shell/workspace.rs:sync_auto_rail_width`, or
/// moving it below the stored-width read, must fail: mid-drag reconciliation would again yank the
/// rail back to the stale preference and kill the in-flight drag via `resize_panel_silently`,
/// leaving the pointer dragging nothing and mouse-up never persisting the width.
#[test]
fn auto_rail_sync_defers_to_an_in_flight_drag_before_reading_the_stored_width() {
    let source = include_str!("../workspace.rs");
    let body = code_only(
        source
            .split("pub(super) fn sync_auto_rail_width")
            .nth(1)
            .and_then(|tail| tail.split("pub(super) fn apply_workspace_mode").next())
            .expect("Auto rail synchronization must retain a bounded implementation"),
    );
    let guard = body
        .find("self.workspace_resize_state.read(cx).is_resizing()")
        .expect("mid-drag width reconciliation must be guarded before it runs");
    let stored_width_read = body
        .find("self.backend.read(cx).auto_workspace_rail_width()")
        .expect("the stored rail-width preference must still be read once the guard clears");
    assert!(
        guard < stored_width_read,
        "the in-flight-drag guard must precede the stored-width read, not follow it"
    );
}

/// Removing recursive split cleanup from `shell/workspace.rs:rehome_auto_panel` must fail: close
/// would leave Report outside the upper Auto tab strip after one or repeated split drops.
#[test]
fn rehome_auto_panel_returns_split_leaves_to_the_upper_strip_in_preset_order() {
    let topology = DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                DockTopologyNode::Panel {
                    name: "Report".into(),
                },
                DockTopologyNode::Tabs {
                    names: ["ChartTabs", "Assets", "Log"]
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                },
                DockTopologyNode::Panel {
                    name: "Orders".into(),
                },
            ],
            sizes: vec![None, None, Some(260.0)],
        },
        left: None,
        right: None,
        bottom: None,
    };

    let rehoused = rehome_auto_panel(topology, "Report");

    assert_eq!(
        rehoused.panel_names(),
        ["ChartTabs", "Report", "Assets", "Log", "Orders"],
        "Report must rejoin the upper strip before Assets and remain above Orders"
    );
}

/// Replacing the ChartTabs-strip insertion with the generic first-accepting walker must fail:
/// Report would be wrapped with the unrelated Assets leaf instead of returning to its home strip.
#[test]
fn rehome_auto_panel_targets_chart_tabs_instead_of_the_first_panel_leaf() {
    let topology = DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                DockTopologyNode::Panel {
                    name: "Assets".into(),
                },
                DockTopologyNode::Tabs {
                    names: ["ChartTabs", "Report", "CoreStatus", "Log"]
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                },
                DockTopologyNode::Panel {
                    name: "Orders".into(),
                },
            ],
            sizes: vec![None, None, Some(260.0)],
        },
        left: None,
        right: None,
        bottom: None,
    };

    let rehoused = rehome_auto_panel(topology, "Report");
    let DockTopologyNode::Split { items, .. } = rehoused.center else {
        panic!("the non-default split must retain its surrounding leaves");
    };

    assert!(matches!(
        items.first(),
        Some(DockTopologyNode::Panel { name }) if name == "Assets"
    ));
    assert!(matches!(
        items.get(1),
        Some(DockTopologyNode::Tabs { names })
            if names == &[
                "ChartTabs".to_string(),
                "Report".to_string(),
                "CoreStatus".to_string(),
                "Log".to_string(),
            ]
    ));
}

/// Removing nested same-axis recursion from `shell/workspace.rs:rehome_auto_panel` must fail: a
/// panel dropped twice would remain pinned in a stale dock area after close.
#[test]
fn rehome_auto_panel_collapses_nested_same_axis_splits() {
    let topology = DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                DockTopologyNode::Split {
                    horizontal: false,
                    items: vec![
                        DockTopologyNode::Panel {
                            name: "Report".into(),
                        },
                        DockTopologyNode::Tabs {
                            names: ["ChartTabs", "Assets", "Log"]
                                .into_iter()
                                .map(str::to_string)
                                .collect(),
                        },
                    ],
                    sizes: vec![None, None],
                },
                DockTopologyNode::Panel {
                    name: "Orders".into(),
                },
            ],
            sizes: vec![None, Some(260.0)],
        },
        left: None,
        right: None,
        bottom: None,
    };

    let rehoused = rehome_auto_panel(topology, "Report");

    assert_eq!(
        rehoused.panel_names(),
        ["ChartTabs", "Report", "Assets", "Log", "Orders"],
        "re-homing must remove Report from every nested split before restoring its preset tab"
    );
}

/// Re-typing Orders' height in `shell/workspace.rs:rehome_auto_panel` must fail: a future default
/// change would make a recovered Orders surface disagree with first-run Auto geometry.
#[test]
fn rehome_auto_panel_restores_orders_with_the_default_builder_height() {
    let topology = DockTopologyByName::tab_preset(["ChartTabs", "Report", "Assets", "Log"]);
    let rehoused = rehome_auto_panel(topology, "Orders");
    let default = default_auto_workspace_topology();

    let DockTopologyNode::Split { sizes, .. } = rehoused.center else {
        panic!("Orders must return below the upper tab strip");
    };
    let DockTopologyNode::Split {
        sizes: default_sizes,
        ..
    } = default.center
    else {
        panic!("the default Auto topology must define the Orders split");
    };
    assert_eq!(sizes[1], default_sizes[1]);
}

/// Letting `shell/workspace.rs:rehome_auto_panel` move ChartTabs or unknown names must fail:
/// pinned Charts or a Classic-only panel could be destructively rewritten by an Auto close event.
#[test]
fn rehome_auto_panel_leaves_pinned_and_unknown_names_unchanged() {
    let topology = DockTopologyByName::tab_preset(["ChartTabs", "Report", "News"]);

    assert_eq!(rehome_auto_panel(topology.clone(), "ChartTabs"), topology);
    assert_eq!(rehome_auto_panel(topology.clone(), "News"), topology);
    assert_eq!(
        rehome_auto_panel(topology.clone(), "ExchangeBooks"),
        topology
    );
}

/// Catches the rail's ⚙ popup flag outliving the rail. The popup disappears without reporting a
/// close both when the workspace leaves Auto and when the rail narrows to Icon density; a flag left
/// true stands the popup open on the way back, and the user's first ⚙ click then shuts it.
#[test]
fn rail_settings_flag_is_cleared_wherever_the_popup_stops_being_drawn() {
    let source = include_str!("../workspace.rs");
    let classic = source
        .split("pub(super) fn apply_workspace_mode")
        .nth(1)
        .and_then(|tail| tail.split("WorkspaceMode::Classic => {").nth(1))
        .and_then(|tail| tail.split("fn rehome_auto_panel_from_user").next())
        .expect("the Classic branch of workspace mode application must remain bounded");
    assert!(
        classic.contains("self.rail_settings_open = false;"),
        "leaving Auto must close the rail's settings popup flag"
    );
    let icon = source
        .split("let gear = match density {")
        .nth(1)
        .and_then(|tail| {
            tail.split("WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact")
                .next()
        })
        .expect("the rail's gear must still be chosen per density");
    assert!(
        icon.contains("set_rail_settings_open(false, cx)"),
        "Icon density, which draws no gear, must close the popup flag"
    );
}

/// Auto must neither adopt a manually opened panel nor reserve a top tab for it.
#[test]
fn auto_topology_excludes_manual_panels() {
    for name in ["Coins", "BtcMini", "DetectsStrip", "ExchangeBooks"] {
        assert!(auto_classic_only_panel_names().contains(&name), "{name}");
        assert!(!super::topology::AUTO_PANEL_ORDER.contains(&name), "{name}");
    }
}

#[test]
fn the_status_cache_expires_on_a_sustained_loss_without_a_new_message() {
    let _locale = crate::test_locale::force("en");
    let mut fixture = PanelFixture::new(1, 0, 0, 0, 0);
    let mut memo = StatusMemo::default();
    let core = fixture.sessions[0].id;
    fixture.store.core_mut(core).unwrap().status = ConnStatus::Stage("reconnecting…".into());
    assert!(!cached_test_status(&mut memo, &test_status_inputs(&fixture), &fixture).any_failed);
    fixture.store.core_mut(core).unwrap().link_lost = true;
    assert!(cached_test_status(&mut memo, &test_status_inputs(&fixture), &fixture).any_failed);
}
