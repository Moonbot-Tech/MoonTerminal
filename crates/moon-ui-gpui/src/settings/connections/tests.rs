//! Deterministic regression coverage for the Connections hierarchy.

use super::core_menu::MenuRow;
use super::entries::{ConnEntry, EntryLabels, flatten_entries};
use super::page::{CoreMenuReopen, reopen_core_menu};
use super::sync_groups_from_servers;
use super::tab::{
    ServerRowMeta, apply_group_transport, pending_server_indices, visible_group_rows,
};
use crate::backend::core_cmds::MenuForm;
use crate::settings::draft_dirty;
use gpui::{AppContext as _, Context, IntoElement, Render, Styled as _, Window, px};
use moon_core::config::{
    AppConfig, CoreGroup, FeedFlags, GroupConfig, GroupExitSettings, GroupTradeSettings, Secret,
    ServerConfig, TakeProfitMode, TransportVersion,
};
use moon_core::session::core_order::CoreOrder;
use moon_core::venue::CoreVenue;
use moon_ui::{MoonContextMenuWindowExt as _, MoonMenuItem, Root};

/// Build one identified core's venue from its platform ordinal.
fn venue(code: u8) -> CoreVenue {
    CoreVenue::identify(code, "", None)
}

/// The station tick belongs to the address it was given for (#616): typing over, editing or
/// clearing a ticked address must not send the new one to the station unasked, while writing the
/// same text back (the field echoing its own value) keeps it.
#[test]
fn any_address_change_drops_the_station_tick() {
    let mut row = server("g");
    row.endpoint_override = "core.example.net:5017".into();
    row.endpoint_to_station = true;
    super::set_endpoint_override(&mut row, "core.example.net:5017".into());
    assert!(row.endpoint_to_station, "an unchanged value keeps the tick");
    super::set_endpoint_override(&mut row, "192.168.1.5".into());
    assert!(!row.endpoint_to_station, "a replaced address loses it");
    assert_eq!(row.endpoint_override, "192.168.1.5");
    row.endpoint_to_station = true;
    super::set_endpoint_override(&mut row, String::new());
    assert!(!row.endpoint_to_station, "a cleared field loses it");
}

/// `connections/tab.rs:apply_group_transport` must update every selected group member only.
///
/// Breakage: narrowing the group filter or removing it leaves a core unchanged or changes another group's core, so one bulk selection no longer produces the requested reconnections on Save.
#[test]
fn group_transport_updates_every_member_and_leaves_other_groups_untouched() {
    let mut servers = vec![server("desk"), server("desk"), server("ops")];
    servers[0].transport = Some(TransportVersion::V0);
    servers[1].transport = Some(TransportVersion::V1);
    servers[2].transport = Some(TransportVersion::V0);
    assert!(apply_group_transport(
        &mut servers,
        "desk",
        TransportVersion::V2
    ));
    assert_eq!(servers[0].transport, Some(TransportVersion::V2));
    assert_eq!(servers[1].transport, Some(TransportVersion::V2));
    assert_eq!(servers[2].transport, Some(TransportVersion::V0));
}

/// `connections/tab.rs:apply_group_transport` must report changes only when a row changes mode.
///
/// Breakage: setting `changed` for an already-matching, empty, or absent group would trigger a needless config notification and reconnect cycle without any user-visible configuration change.
#[test]
fn group_transport_skips_already_matching_empty_and_missing_groups() {
    let mut servers = vec![server("desk"), server("ops")];
    servers[0].transport = Some(TransportVersion::V1);
    servers[1].transport = Some(TransportVersion::V0);
    let before = servers
        .iter()
        .map(|server| server.transport)
        .collect::<Vec<_>>();
    assert!(!apply_group_transport(
        &mut servers,
        "desk",
        TransportVersion::V1
    ));
    assert!(!apply_group_transport(
        &mut servers,
        "",
        TransportVersion::V2
    ));
    assert!(!apply_group_transport(
        &mut servers,
        "missing",
        TransportVersion::V2
    ));
    assert_eq!(
        servers
            .iter()
            .map(|server| server.transport)
            .collect::<Vec<_>>(),
        before
    );
}

/// Build a minimal server fixture for preview-group synchronization.
fn server(group: &str) -> ServerConfig {
    ServerConfig {
        id: 1,
        uid: 1,
        name: "alpha".to_string(),
        active: true,
        feed: FeedFlags::default(),
        key: Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: group.to_string(),
        market: "BTCUSDT".to_string(),
        color: [1, 2, 3],
        synthetic: false,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config: false,
        strat_slots: None,
        manual_strategy: None,
        trade: None,
        transport: None,
        workspace_membership: moon_core::config::WorkspaceMembership::default(),
        total_mode: Default::default(),
    }
}

/// `entries.rs:core_row_entry` must keep each sorted row's source `draft_index`; replacing it
/// with a ranked display position writes a name or key edit into a different core's saved config.
/// The same fixture keeps the unknown bucket first, so unidentified cores remain visible above
/// populated exchange sections.
#[test]
fn flatten_entries_group_known_names_and_keep_unknown_first() {
    let _locale = crate::test_locale::force("en");
    let servers: Vec<ServerRowMeta> = vec![
        (1, 11, true, "default".to_string(), Some(venue(7))),
        (2, 12, true, "default".to_string(), None),
        (3, 13, true, "default".to_string(), Some(venue(4))),
        (4, 14, false, "default".to_string(), Some(venue(7))),
        (5, 15, true, "secondary".to_string(), None),
    ];

    let config = AppConfig::load(None, false).expect("test-binary config must load");
    let entries = flatten_entries(
        &servers,
        &[("default".to_string(), true, 0)],
        &CoreOrder::new(&config),
        EntryLabels {
            pending: "Pending",
            exchange: &|venue| {
                venue
                    .map(crate::controls::venue_label)
                    .unwrap_or_else(|| "Unknown".to_string())
            },
        },
    );
    let mut sections = Vec::<(String, Vec<usize>)>::new();
    for entry in entries {
        match entry {
            ConnEntry::ExchangeHeader { caption, .. } => sections.push((caption, Vec::new())),
            ConnEntry::CoreRow { draft_index, .. } => {
                if let Some((_, members)) = sections.last_mut() {
                    members.push(draft_index);
                }
            }
            ConnEntry::PendingHeader { .. } | ConnEntry::GroupHeader { .. } => {}
        }
    }

    assert_eq!(
        sections,
        vec![
            ("Unknown".to_string(), vec![1]),
            ("Binance Futures".to_string(), vec![2]),
            ("Bybit Spot".to_string(), vec![0, 3]),
        ]
    );
}

/// `entries.rs:flatten_entries` must keep `uid == 0` rows in its top section; reversing the
/// predicate replaces it with saved cores while new cores remain excluded from groups, hiding their
/// fields.
#[test]
fn pending_section_selects_only_unsaved_cores_and_excludes_them_from_groups() {
    let _locale = crate::test_locale::force("en");
    let servers: Vec<ServerRowMeta> = vec![
        (1, 21, true, "default".to_string(), Some(venue(4))),
        (2, 0, true, "default".to_string(), None),
        (3, 0, true, "secondary".to_string(), None),
    ];

    assert_eq!(pending_server_indices(&servers), vec![1, 2]);
    let config = AppConfig::load(None, false).expect("test-binary config must load");
    let entries = flatten_entries(
        &servers,
        &[("default".to_string(), true, 0)],
        &CoreOrder::new(&config),
        EntryLabels {
            pending: "Pending",
            exchange: &|venue| {
                venue
                    .map(crate::controls::venue_label)
                    .unwrap_or_else(|| "Unknown".to_string())
            },
        },
    );
    assert_eq!(
        entries,
        vec![
            ConnEntry::PendingHeader {
                caption: "Pending".to_string(),
                member_count: 2,
            },
            ConnEntry::CoreRow {
                draft_index: 1,
                core_id: 2,
                uid: 0,
                active: true,
                indented: true,
            },
            ConnEntry::CoreRow {
                draft_index: 2,
                core_id: 3,
                uid: 0,
                active: true,
                indented: true,
            },
            ConnEntry::GroupHeader {
                name: "default".to_string(),
                active: true,
                icon: 0,
                member_count: 2,
            },
            ConnEntry::ExchangeHeader {
                group_index: 0,
                exchange_index: 0,
                caption: "Binance Futures".to_string(),
                member_count: 1,
                identified: true,
            },
            ConnEntry::CoreRow {
                draft_index: 0,
                core_id: 1,
                uid: 21,
                active: true,
                indented: true,
            },
        ]
    );
}

/// Regression target: restoring the old retain-and-recreate loop in
/// `connections::sync_groups_from_servers` makes `desk -> "" -> desk` replace every visible local
/// manual-trading setting before the user presses Save.
#[test]
fn retyping_a_group_name_preserves_its_complete_local_state_until_save() {
    let original = GroupConfig {
        name: "desk".to_string(),
        active: false,
        icon: 17,
        trade: GroupTradeSettings {
            order_sizes_usd: [10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
            order_size_sel: 4,
            exit: GroupExitSettings {
                take_profit_pct: 12.0,
                take_profit_mode: TakeProfitMode::Normal,
                fixed_sell_pcts: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
                fixed_sell_slot: Some(5),
                stop_loss_pct: -7.5,
                stop_loss_enabled: true,
                use_stop_market: true,
            },
        },
    };
    let mut servers = vec![server("desk")];
    let mut groups = vec![original.clone()];

    servers[0].group.clear();
    sync_groups_from_servers(&servers, &mut groups);
    servers[0].group = "desk".to_string();
    sync_groups_from_servers(&servers, &mut groups);

    assert_eq!(
        groups.iter().find(|group| group.name == "desk"),
        Some(&original),
        "retyping must preserve the complete original GroupConfig"
    );
    assert!(
        groups.iter().any(|group| group.name.is_empty()),
        "the intermediate row stays in preview until AppConfig::save_impl prunes it"
    );
}

/// Regression target: removing the server-name filter from `tab.rs:visible_group_rows` renders
/// every retained intermediate value as another group header while a user types a group name.
#[test]
fn only_current_server_group_names_become_visible_branches() {
    let servers: Vec<ServerRowMeta> = vec![
        (1, 0, true, String::new(), None),
        (2, 21, true, "desk".to_string(), Some(venue(7))),
        (3, 22, true, "desk".to_string(), None),
        (4, 23, true, "ops".to_string(), None),
    ];
    let mut empty = GroupConfig::new("");
    empty.active = false;
    empty.icon = 7;
    let mut desk = GroupConfig::new("desk");
    desk.active = false;
    desk.icon = 17;
    let mut ops = GroupConfig::new("ops");
    ops.icon = 27;
    let groups = vec![
        GroupConfig::new("d"),
        empty,
        GroupConfig::new("de"),
        desk,
        GroupConfig::new("des"),
        ops,
    ];

    assert_eq!(
        visible_group_rows(&servers, &groups),
        vec![
            (String::new(), false, 7),
            ("desk".to_string(), false, 17),
            ("ops".to_string(), true, 27),
        ],
        "pending, shared, and separate current names must keep their stored metadata"
    );
}

/// `settings/mod.rs:draft_dirty` must include the masked core key in the draft signature.
///
/// Breakage: skipping `Secret` because it is masked lets a newly pasted core key read clean, so
/// closing Settings silently loses an authentication change with no recovery path.
#[test]
fn draft_dirty_detects_a_core_key_change() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups = vec![GroupConfig::new("desk")];
    let mut draft = saved.clone();

    draft.servers[0].key = Secret::new("k2");

    assert!(draft_dirty(&saved, &draft));
}

/// `settings/mod.rs:draft_dirty` must normalize missing saved group rows before comparing.
///
/// Breakage: removing `ensure_server_group_configs` from the saved baseline makes a seeded-open
/// Connections window read dirty forever, teaching users that its Save indicator means nothing.
#[test]
fn draft_dirty_treats_seeded_preview_groups_as_clean() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups.clear();
    let mut draft = saved.clone();
    sync_groups_from_servers(&draft.servers, &mut draft.groups);

    assert!(!draft_dirty(&saved, &draft));
}

/// `settings/mod.rs:draft_dirty` must include the per-core MoonProto transport mode.
///
/// Breakage: reusing `settings_sig`, which does not hash transport, makes a protocol-mode change
/// read clean and disappear when the user closes Settings.
#[test]
fn draft_dirty_detects_a_transport_change() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups = vec![GroupConfig::new("desk")];
    let mut draft = saved.clone();

    draft.servers[0].transport = Some(TransportVersion::V2);

    assert!(draft_dirty(&saved, &draft));
}

/// `settings/mod.rs:draft_dirty` must include each server's chart-bundle override.
///
/// Breakage: using `AppConfig::structural_sig`, which deliberately blanks this field, makes a
/// chart-bundle edit read clean and lose the user's per-core chart selection on close.
#[test]
fn draft_dirty_detects_a_chart_bundle_change() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups = vec![GroupConfig::new("desk")];
    let mut draft = saved.clone();

    draft.servers[0].chart_bundle = "x".into();

    assert!(draft_dirty(&saved, &draft));
}

/// `settings/mod.rs:draft_dirty` must canonicalize an orphaned intermediate group on both sides.
///
/// Breakage: normalizing only the saved side leaves `des` behind after `desk -> des -> desk`, so
/// a reverted group rename reads dirty forever and Save no longer tells users whether work remains.
#[test]
fn draft_dirty_is_clean_after_a_group_rename_is_reverted() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups = vec![GroupConfig::new("desk")];
    let mut draft = saved.clone();

    assert!(!draft_dirty(&saved, &draft));
    draft.servers[0].group = "des".into();
    sync_groups_from_servers(&draft.servers, &mut draft.groups);
    assert!(draft_dirty(&saved, &draft));
    draft.servers[0].group = "desk".into();
    sync_groups_from_servers(&draft.servers, &mut draft.groups);
    assert!(!draft_dirty(&saved, &draft));
}

/// `settings/mod.rs:draft_dirty` must serialize Settings aggregates as well as servers.
///
/// Breakage: dropping one aggregate from the streamed signature makes Hotkeys, per-group trading,
/// or a saved core set look clean, so an entire Settings tab can be discarded on close.
#[test]
fn draft_dirty_detects_hotkey_group_trade_and_core_group_changes() {
    let mut saved = AppConfig::load(None, false).expect("test-binary config must load");
    saved.servers = vec![server("desk")];
    saved.groups = vec![GroupConfig::new("desk")];

    let mut hotkey_draft = saved.clone();
    hotkey_draft.hotkeys.cancel_buy = "ctrl-shift-k".into();
    assert!(draft_dirty(&saved, &hotkey_draft));

    let mut group_draft = saved.clone();
    group_draft.groups[0].trade.exit.stop_loss_pct = -3.0;
    assert!(draft_dirty(&saved, &group_draft));

    let mut core_group_draft = saved.clone();
    core_group_draft.core_groups.push(CoreGroup {
        name: "desk".into(),
        cores: vec![1],
    });
    assert!(draft_dirty(&saved, &core_group_draft));
}

/// Minimal Root-backed host for the production deferred core-menu replacement handler.
struct MenuHarness {
    form: MenuForm,
    rows: Vec<MenuRow>,
    opens: usize,
}

impl MenuHarness {
    /// Open the actual MoonUI menu with the enabled state produced by the core row builder.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opens += 1;
        self.rows = super::core_menu::core_menu_rows(self.form, Some(true));
        let items = self
            .rows
            .iter()
            .map(|row| match row {
                MenuRow::Caption(caption) => MoonMenuItem::label(caption.clone()),
                MenuRow::Separator => MoonMenuItem::separator(),
                MenuRow::Note(key) => MoonMenuItem::label(rust_i18n::t!(*key).to_string()),
                MenuRow::Item {
                    id,
                    label_key,
                    enabled,
                    ..
                } => MoonMenuItem::with_key(*id, rust_i18n::t!(*label_key).to_string())
                    .disabled(!enabled),
            })
            .collect();
        window.open_fitted_moon_context_menu(
            cx,
            "test-core-menu",
            gpui::point(px(20.0), px(20.0)),
            items,
            240.0,
            560.0,
        );
    }

    /// Return the current builder's enabled state for one command row.
    fn enabled(&self, id: &str) -> bool {
        self.rows
            .iter()
            .find_map(|row| match row {
                MenuRow::Item {
                    id: found, enabled, ..
                } if *found == id => Some(*enabled),
                _ => None,
            })
            .expect("command row")
    }
}

impl Render for MenuHarness {
    /// Render inert content below the Root-owned context-menu overlay.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().size_full()
    }
}

impl CoreMenuReopen for MenuHarness {
    /// Reopen through the same MoonUI path as the production Settings handler.
    fn reopen_core_menu(&mut self, _: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.open(window, cx);
    }
}

/// Ownership delivery must replace the retained Checking menu with enabled configuration rows.
#[gpui::test]
fn ownership_discovery_replaces_the_open_menu(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let mut view = None;
    let handle = cx.open_window(gpui::size(px(720.0), px(480.0)), |window, cx| {
        let inner = cx.new(|_| MenuHarness {
            form: MenuForm::Checking,
            rows: Vec::new(),
            opens: 0,
        });
        view = Some(inner.clone());
        Root::new(inner, window, cx).bordered(false)
    });
    let view = view.expect("menu harness");
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(gpui::size(px(720.0), px(480.0)));
    visual.update(|window, cx| view.update(cx, |this, cx| this.open(window, cx)));
    visual.run_until_parked();
    assert!(visual.debug_bounds("test-core-menu:menu:popup").is_some());
    visual.update(|_, cx| assert!(!view.read(cx).enabled("exchange")));

    visual.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.form = MenuForm::Managed;
            reopen_core_menu(7, window, cx);
        })
    });
    visual.run_until_parked();

    assert!(visual.debug_bounds("test-core-menu:menu:popup").is_some());
    visual.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.opens, 2);
        assert!(view.enabled("exchange"));
    });
}
