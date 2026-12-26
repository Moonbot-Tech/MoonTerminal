use super::super::schema::{
    SCHEMA_VERSION, ServersFile, SettingsFile, TelegramConfig, UiThemeMode, default_ui_scale,
};
use super::{Merged, merge, split};
use crate::config::{CoreGroup, DEFAULT_ORDER_SIZES_USD, GroupConfig, Language};
use crate::market::MarketDataMode;

/// Merge a settings file carrying UI zoom.
fn merged_with(ui_scale: f32) -> Merged {
    merge(
        ServersFile::default(),
        SettingsFile {
            ui_scale,
            ..Default::default()
        },
        None,
    )
}

/// Pins the `repair_ui_scale` CALL inside [`merge`], not the repair itself — a pure repair
/// function nobody invokes is exactly how this regresses. The plausible edit: someone reads
/// `ui_scale` back as a plain passthrough, matching its unrepaired neighbours on either side.
///
/// A stored `ui_scale = 0.0` is not hypothetical — it is what every `settings.toml` written
/// before the loader applied schema defaults contains. `MoonThemeTokens::ui` floors the factor
/// at `0.25`, so honouring the zero renders the whole interface at a quarter size: text still
/// paints, every hit rectangle shrinks past the point where clicks land, and the Settings
/// screen the user would repair it from is itself unusable. Loading has to fix it.
#[test]
fn a_degenerate_stored_ui_scale_is_repaired_on_load() {
    for broken in [0.0_f32, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            merged_with(broken).ui_scale,
            default_ui_scale(),
            "a scale of {broken} cannot mean anything; loading must repair it, not pass it on"
        );
    }
}

/// The other half of the contract, and the half that is easy to break while "hardening" the
/// first: repair must not become a range clamp.
///
/// Hand-editing `settings.toml` can select scales outside the Settings zoom range — and the loaded value is written straight back by the next `save()`. A clamp would
/// therefore not just ignore an unusual choice, it would DESTROY it on disk, with nothing in
/// the UI to restore it from. `0.25` is MoonUI's own floor in `MoonThemeTokens::ui` and `6.0`
/// is far past any preset; both are usable, so both must survive untouched.
#[test]
fn an_unusual_but_usable_scale_survives_the_load() {
    for kept in [0.25_f32, 0.4, 6.0, 10.0] {
        assert_eq!(
            merged_with(kept).ui_scale,
            kept,
            "a usable scale of {kept} must load verbatim; repair is not a clamp"
        );
    }
}

/// Restoring legacy delta mapping during merge would resize upgraded users.
/// The retired `ui_font_delta` and `ui_density` keys of an old file have no field any more and
/// must stay inert on load: the zoom beside them is what the interface uses.
#[test]
fn retired_keys_are_ignored_during_merge() {
    for legacy in [
        "ui_font_delta = -2.0",
        "ui_font_delta = nan",
        "ui_density = \"compact\"",
        "ui_density = \"large\"\nui_font_delta = 6.0",
    ] {
        let settings: SettingsFile = toml::from_str(&format!("ui_scale = 1.0\n{legacy}")).unwrap();
        let merged = merge(ServersFile::default(), settings, None);
        assert_eq!(merged.ui_scale, 1.0, "`{legacy}` must not touch the scale");
    }
}

/// Catches a retired key regaining a migration dirty bit or a serialized field: a
/// current-version file that still carries them is not rewritten for their sake, and when it
/// is saved for another reason they are gone, with the zoom beside them intact.
#[test]
fn retired_keys_leave_the_persistence_pipeline_quietly() {
    let settings: SettingsFile = toml::from_str(&format!(
        "version = {SCHEMA_VERSION}\nnext_uid = 1\nui_density = \"large\"\nui_font_delta = 6.0\norder_book_width_px = 340.0\nui_scale = 1.25"
    ))
    .unwrap();
    let merged = merge(ServersFile::default(), settings, None);
    assert!(
        !merged.dirty,
        "a retired key is not a reason to rewrite a current-version file"
    );
    let (servers, settings) = split(
        &merged.servers,
        &merged.groups,
        &merged.core_groups,
        merged.language,
        merged.market_mode,
        merged.charts_split_by_core,
        merged.charts_stack_scroll,
        merged.charts_stack_compress,
        merged.chart_stack_height,
        merged.separate_control_zones,
        merged.main_idle_close_secs,
        merged.log_to_file,
        merged.log_retention_days,
        merged.ui_theme_mode,
        merged.ui_scale,
        merged.chart_memory_percent,
        merged.core_sort,
        merged.report_valuation_mode,
        merged.live_scope,
        merged.number_notation,
        merged.confirm_quit,
        &merged.ai_access,
        merged.next_uid.get(),
        merged.telegram,
    );
    let saved = toml::to_string(&settings).unwrap();
    assert!(!saved.contains("ui_font_delta"));
    assert!(!saved.contains("ui_density"));
    // The book width moved into the per-tab chart graphics; the startup pass reads it raw.
    assert!(!saved.contains("order_book_width_px"));
    let reloaded = merge(servers, toml::from_str(&saved).unwrap(), None);
    assert!(!reloaded.dirty, "a clean save reloads clean");
    assert_eq!(reloaded.ui_scale, 1.25);
}

#[test]
/// Regression target: restoring the removed `ServerMeta::order_sizes` assignment in
/// `config::reconcile::merge` reinterprets a legacy 0.01 BTC preset as $0.01 in the new toolbar.
fn legacy_base_coin_sizes_reset_to_group_usd_defaults() {
    let servers: ServersFile = toml::from_str(
        r#"
        [[servers]]
        uid = 1
        name = "btc-core"
        "#,
    )
    .expect("legacy servers file must parse");
    let settings: SettingsFile = toml::from_str(
        r#"
        version = 15

        [[groups]]
        name = "desk"
        active = true
        icon = 0

        [[servers]]
        uid = 1
        name = "btc-core"
        group = "desk"
        order_sizes = [0.01, 0.025, 0.05, 0.1, 0.25, 0.5]
        order_size_sel = 5
        "#,
    )
    .expect("legacy settings file must parse");

    let merged = merge(servers, settings, None);

    assert!(merged.dirty, "schema v15 must be written back as v17");
    assert_eq!(
        merged.groups[0].trade.order_sizes_usd,
        DEFAULT_ORDER_SIZES_USD
    );
    assert_eq!(merged.groups[0].trade.order_size_sel, 2);
}

/// Regression target: removing the missing-group materialization loop in `config::reconcile::merge`
/// leaves a migrated server without the local TP/SL generation promised by its toolbar.
#[test]
fn a_server_group_without_metadata_gets_complete_local_defaults() {
    let servers: ServersFile = toml::from_str(
        r#"
        [[servers]]
        uid = 1
        name = "desk-core"
        "#,
    )
    .expect("servers file must parse");
    let mut settings: SettingsFile = toml::from_str(
        r#"
        version = 17
        next_uid = 2

        [[servers]]
        uid = 1
        name = "desk-core"
        group = "desk"
        "#,
    )
    .expect("settings file without a matching group row must parse");
    settings.version = SCHEMA_VERSION;

    let merged = merge(servers, settings, None);

    assert!(
        merged.dirty,
        "materialized group metadata must be persisted"
    );
    assert_eq!(merged.groups, vec![GroupConfig::new("desk")]);
}

/// Regression target: replacing the repair loop in `config::reconcile::merge` with
/// `groups.iter_mut().any(repair)` stops after the first changed group and leaves later exits corrupt.
#[test]
fn every_group_is_repaired_even_after_an_earlier_change() {
    let mut first = GroupConfig::new("first");
    first.trade.order_sizes_usd[0] = f64::NAN;
    let mut second = GroupConfig::new("second");
    second.trade.exit.stop_loss_pct = f32::NAN;
    let settings = SettingsFile {
        version: SCHEMA_VERSION,
        groups: vec![first, second],
        ..Default::default()
    };

    let merged = merge(ServersFile::default(), settings, None);

    assert!(merged.dirty, "repaired group settings must be persisted");
    assert_eq!(
        merged.groups[0].trade.order_sizes_usd[0],
        DEFAULT_ORDER_SIZES_USD[0]
    );
    assert_eq!(merged.groups[1].trade.exit, Default::default());
}

/// Regression target: a file written while the flag meant "read the values back out of the core"
/// carries it with no `trade` block. Left unseeded, the display route (which needs a set) and the
/// write route (which needed only the flag) disagreed about that core: the toolbar showed the
/// group's numbers with the switch off while a click forked a per-core set behind it.
#[test]
fn an_enabled_core_without_a_generation_is_seeded_from_its_group() {
    let servers: ServersFile = toml::from_str(
        r#"
        [[servers]]
        uid = 1
        name = "desk-core"
        "#,
    )
    .expect("servers file must parse");
    let mut group = GroupConfig::new("desk");
    group.trade.order_sizes_usd[0] = 77.0;
    let settings: SettingsFile = toml::from_str(&format!(
        r#"
        version = {SCHEMA_VERSION}
        next_uid = 2

        [[servers]]
        uid = 1
        name = "desk-core"
        group = "desk"
        use_core_manual_config = true
        "#
    ))
    .map(|mut s: SettingsFile| {
        s.groups = vec![group.clone()];
        s
    })
    .expect("a file using the flag's previous name must parse");

    let merged = merge(servers, settings, None);

    assert!(merged.dirty, "a seeded core generation must be persisted");
    assert_eq!(
        merged.servers[0].trade.as_ref().map(|t| t.order_sizes_usd),
        Some(group.trade.order_sizes_usd),
        "the seed must come from the core's own group, not from the defaults"
    );
}

/// Regression target: skipping the per-core repair loop lets a hand-edited `trade` block size a
/// real order from a non-finite preset — the same failure the group loop above exists to prevent,
/// on values that reach the same order path.
#[test]
fn a_cores_own_generation_is_repaired_like_a_groups() {
    let servers: ServersFile = toml::from_str(
        r#"
        [[servers]]
        uid = 1
        name = "desk-core"
        "#,
    )
    .expect("servers file must parse");
    let settings: SettingsFile = toml::from_str(
        r#"
        version = 17
        next_uid = 2

        [[servers]]
        uid = 1
        name = "desk-core"
        group = "desk"
        own_trade_config = true

        [servers.trade]
        order_sizes_usd = [50.0, nan, 250.0, 500.0, 1000.0, 2500.0]
        order_size_sel = 9
        "#,
    )
    .expect("settings file with a per-core generation must parse");

    let merged = merge(servers, settings, None);

    assert!(merged.dirty, "a repaired core generation must be persisted");
    let trade = merged.servers[0]
        .trade
        .as_ref()
        .expect("the core keeps its own generation");
    assert_eq!(trade.order_sizes_usd[1], DEFAULT_ORDER_SIZES_USD[1]);
    assert_eq!(trade.order_size_sel, 5);
}

/// Named breakage (`config::reconcile::merge`): replacing
/// `dirty |= sanitize_core_groups(&mut core_groups);` with a bare `let core_groups =
/// meta.core_groups.clone();` would stop repairing a hand-edited `settings.toml` at load time.
/// Consequence: a duplicate-name pair (`Scalpers` / `scalpers`) never converges -- the same
/// broken pair reloads every launch instead of being repaired once and written back.
#[test]
fn a_core_group_list_needing_repair_marks_the_merge_dirty() {
    let settings = SettingsFile {
        version: SCHEMA_VERSION,
        next_uid: 1,
        core_groups: vec![
            CoreGroup {
                name: "Scalpers".to_string(),
                cores: vec![1],
            },
            CoreGroup {
                name: "scalpers".to_string(),
                cores: vec![2],
            },
        ],
        ..Default::default()
    };

    let merged = merge(ServersFile::default(), settings, None);

    assert!(
        merged.dirty,
        "a duplicate-name core group list must be repaired and the merge marked dirty, so the \
         fix is written back instead of re-derived on every launch"
    );
    assert_eq!(
        merged.core_groups.len(),
        2,
        "sanitize renames a collision, it does not drop it"
    );
    assert_ne!(
        merged.core_groups[0].name, merged.core_groups[1].name,
        "the two groups must no longer collide after repair"
    );
}

/// A clean core-group list survives `merge` -> `split` unchanged: nothing in the round trip may
/// reorder, rename or drop a member, and an already-clean list must not itself mark the merge
/// dirty (or every launch would rewrite `settings.toml` for nothing).
#[test]
fn a_clean_core_group_list_round_trips_through_merge_and_split() {
    let groups = vec![
        CoreGroup {
            name: "Scalpers".to_string(),
            cores: vec![1, 2],
        },
        CoreGroup {
            name: "Swing".to_string(),
            cores: vec![3],
        },
    ];
    let settings = SettingsFile {
        version: SCHEMA_VERSION,
        next_uid: 1,
        core_groups: groups.clone(),
        ..Default::default()
    };

    let merged = merge(ServersFile::default(), settings, None);
    assert!(
        !merged.dirty,
        "an already-clean core group list must not itself mark the merge dirty"
    );
    assert_eq!(merged.core_groups, groups);

    let (_, split_settings) = split(
        &merged.servers,
        &merged.groups,
        &merged.core_groups,
        merged.language,
        merged.market_mode,
        merged.charts_split_by_core,
        merged.charts_stack_scroll,
        merged.charts_stack_compress,
        merged.chart_stack_height,
        merged.separate_control_zones,
        merged.main_idle_close_secs,
        merged.log_to_file,
        merged.log_retention_days,
        merged.ui_theme_mode,
        merged.ui_scale,
        merged.chart_memory_percent,
        merged.core_sort,
        merged.report_valuation_mode,
        merged.live_scope,
        merged.number_notation,
        merged.confirm_quit,
        &merged.ai_access,
        merged.next_uid.get(),
        TelegramConfig::default(),
    );

    assert_eq!(
        split_settings.core_groups, groups,
        "split must carry the merged groups through unchanged"
    );
}

/// Merge a one-server pair of files: `servers.enc` carries the key, `settings.toml` the metadata.
fn merged_server(key: &str, meta_toml: &str) -> crate::config::ServerConfig {
    let entry: crate::config::schema::ServerEntry =
        toml::from_str(&format!("uid = 7\nname = \"alpha\"\nkey = \"{key}\""))
            .expect("server entry fixture must parse");
    let meta: crate::config::schema::ServerMeta =
        toml::from_str(meta_toml).expect("server meta fixture must parse");
    let merged = merge(
        ServersFile {
            servers: vec![entry],
            telegram: TelegramConfig::default(),
        },
        SettingsFile {
            servers: vec![meta],
            ..Default::default()
        },
        None,
    );
    merged
        .servers
        .into_iter()
        .next()
        .expect("the merged config keeps its only server")
}

/// The station tick must survive a load/save round trip through `servers.enc`, or the next Save
/// would quietly stop sending the station the address the user ticked; a file written before the
/// tick existed must read it OFF, so an upgrade never starts sending a LAN address to a VPS
/// station (#616).
#[test]
fn the_station_tick_round_trips_and_an_older_file_reads_it_off() {
    let entry: crate::config::schema::ServerEntry = toml::from_str(
        "uid = 7\nname = \"alpha\"\nkey = \"\"\nendpoint_override = \"core.example.net\"\nendpoint_to_station = true",
    )
    .expect("server entry fixture must parse");
    let merged = merge(
        ServersFile {
            servers: vec![entry],
            telegram: TelegramConfig::default(),
        },
        SettingsFile::default(),
        None,
    );
    assert!(merged.servers[0].endpoint_to_station);
    let (servers_file, _) = split(
        &merged.servers,
        &merged.groups,
        &merged.core_groups,
        merged.language,
        merged.market_mode,
        merged.charts_split_by_core,
        merged.charts_stack_scroll,
        merged.charts_stack_compress,
        merged.chart_stack_height,
        merged.separate_control_zones,
        merged.main_idle_close_secs,
        merged.log_to_file,
        merged.log_retention_days,
        merged.ui_theme_mode,
        merged.ui_scale,
        merged.chart_memory_percent,
        merged.core_sort,
        merged.report_valuation_mode,
        merged.live_scope,
        merged.number_notation,
        merged.confirm_quit,
        &merged.ai_access,
        merged.next_uid.get(),
        TelegramConfig::default(),
    );
    assert!(
        servers_file.servers[0].endpoint_to_station,
        "Save must write the tick back"
    );
    let older: crate::config::schema::ServerEntry =
        toml::from_str("uid = 7\nname = \"alpha\"\nkey = \"\"\nendpoint_override = \"x\"")
            .expect("a file without the tick must still parse");
    assert!(
        !older.endpoint_to_station,
        "an older file never sends to the station"
    );
    let written = toml::to_string(&older).unwrap();
    assert!(
        !written.contains("endpoint_to_station"),
        "off is not written: {written}"
    );
}

/// An undecided key change must survive a restart whole: dropping either half on the way would
/// leave the terminal with a key the core may no longer take. An entry written before the change
/// existed reads as none, and an entry at rest writes nothing new.
#[test]
fn an_undecided_key_change_round_trips_through_servers_enc() {
    use crate::config::schema::ServerEntry;
    let load = |entry: ServerEntry| {
        merge(
            ServersFile {
                servers: vec![entry],
                telegram: TelegramConfig::default(),
            },
            SettingsFile::default(),
            None,
        )
        .servers
        .remove(0)
    };
    let reopened = |server: &crate::config::ServerConfig| {
        let text = toml::to_string(&ServersFile {
            servers: vec![ServerEntry::of(server)],
            telegram: TelegramConfig::default(),
        })
        .unwrap();
        let mut file: ServersFile = toml::from_str(&text).unwrap();
        (text, load(file.servers.remove(0)))
    };

    let older = load(toml::from_str("uid = 7\nname = \"alpha\"\nkey = \"old\"").unwrap());
    assert!(older.replacement_key.is_none());
    let (text, _) = reopened(&older);
    assert!(
        !text.contains("replacement_key"),
        "a core at rest writes nothing new: {text}"
    );

    let mut changing = older.clone();
    changing.replacement_key = Some(crate::config::Secret::new("new"));
    let (_, back) = reopened(&changing);
    assert_eq!(back.key.expose(), "old", "the confirmed key stays the key");
    assert_eq!(
        back.replacement_key.as_ref().map(|key| key.expose()),
        Some("new")
    );
}

/// The endpoint override must survive a load/save round trip through `servers.enc`, or Save would
/// silently send the core back to its key's address (#616).
#[test]
fn the_endpoint_override_round_trips_through_servers_enc() {
    let entry: crate::config::schema::ServerEntry = toml::from_str(
        "uid = 7\nname = \"alpha\"\nkey = \"\"\nendpoint_override = \"192.168.1.5:5020\"",
    )
    .expect("server entry fixture must parse");
    let merged = merge(
        ServersFile {
            servers: vec![entry],
            telegram: TelegramConfig::default(),
        },
        SettingsFile::default(),
        None,
    );
    assert_eq!(merged.servers[0].endpoint_override, "192.168.1.5:5020");
    let (servers_file, _) = split(
        &merged.servers,
        &merged.groups,
        &merged.core_groups,
        merged.language,
        merged.market_mode,
        merged.charts_split_by_core,
        merged.charts_stack_scroll,
        merged.charts_stack_compress,
        merged.chart_stack_height,
        merged.separate_control_zones,
        merged.main_idle_close_secs,
        merged.log_to_file,
        merged.log_retention_days,
        merged.ui_theme_mode,
        merged.ui_scale,
        merged.chart_memory_percent,
        merged.core_sort,
        merged.report_valuation_mode,
        merged.live_scope,
        merged.number_notation,
        merged.confirm_quit,
        &merged.ai_access,
        merged.next_uid.get(),
        TelegramConfig::default(),
    );
    assert_eq!(
        servers_file.servers[0].endpoint_override,
        "192.168.1.5:5020"
    );
}

/// Old `servers.enc` files still carry the `host`/`port` fields of the pre-key format. They must
/// stay ignored: an override read from them would dial an address that went stale years ago.
#[test]
fn legacy_host_and_port_fields_do_not_become_an_override() {
    let entry: crate::config::schema::ServerEntry =
        toml::from_str("uid = 7\nname = \"alpha\"\nkey = \"\"\nhost = \"10.9.8.7\"\nport = 5017")
            .expect("a legacy entry must still parse");
    assert_eq!(entry.endpoint_override, "");
    let text = toml::to_string(&entry).unwrap();
    assert!(
        !text.contains("endpoint_override"),
        "an empty override is not written: {text}"
    );
}

/// The stored transport mode is the user's choice and must outrank the key it was seeded from.
/// MoonBot moves a core's own V0/V1/V2 switch without issuing a new key, so re-reading the key on
/// every load would silently undo the switch the user made here, which is the whole point of the
/// control.
#[test]
fn a_stored_transport_outranks_the_key() {
    let server = merged_server("", "uid = 7\nname = \"alpha\"\ntransport = \"v2\"");
    assert_eq!(server.transport, Some(crate::config::TransportVersion::V2));
}

/// Nothing stored and nothing readable in the key leaves the choice unset, and the connection
/// then follows the key exactly as it did before this field existed. A default of `V0` here would
/// pin every legacy core to V0 the first time its config was rewritten.
#[test]
fn an_unreadable_key_leaves_the_transport_unset() {
    for key in ["", "not-a-key"] {
        let server = merged_server(key, "uid = 7\nname = \"alpha\"");
        assert_eq!(
            server.transport, None,
            "key {key:?} names no mode, so nothing may be pinned"
        );
    }
}

/// `split` must carry the mode back into `settings.toml`; without it the choice would live for
/// one session and the next load would fall back to the key. It also pins the on-disk spelling:
/// `settings.toml` is hand-edited, and a renamed variant would read as "unset" on the next load.
#[test]
fn the_transport_survives_a_split() {
    let server = merged_server("", "uid = 7\nname = \"alpha\"\ntransport = \"v1\"");
    let (_, meta) = split(
        std::slice::from_ref(&server),
        &[],
        &[],
        Language::default(),
        MarketDataMode::default(),
        true,
        false,
        false,
        360,
        true,
        0,
        true,
        14,
        UiThemeMode::default(),
        default_ui_scale(),
        100,
        crate::config::CoreSortMode::default(),
        crate::db::valuation::ValuationMode::default(),
        crate::config::LiveScope::default(),
        crate::config::Notation::default(),
        false,
        &Default::default(),
        8,
        TelegramConfig::default(),
    );

    assert_eq!(
        meta.servers.first().and_then(|m| m.transport),
        Some(crate::config::TransportVersion::V1),
        "a saved config must keep the mode the user chose"
    );
    let text = toml::to_string(&meta).expect("settings must serialize");
    assert!(
        text.contains("transport = \"v1\""),
        "the mode must persist as its MoonBot name, got: {text}"
    );
}

/// Regression target: adding a per-core field to `ServerConfig` without wiring BOTH halves of
/// `merge`/`split`. The manual-strategy mode is the only record of which strategy a core fires, and
/// a missing `split` line would drop it on every save while the running session looked correct.
#[test]
fn the_manual_strategy_mode_survives_a_split() {
    let server = merged_server(
        "",
        "uid = 7\nname = \"alpha\"\n[manual_strategy]\non = true\nstrategy = \"Beta\"
id = 2981",
    );
    assert_eq!(
        server.manual_strategy,
        Some(crate::config::ManualStratState {
            on: true,
            strategy: "Beta".to_string(),
            id: 2981,
            ..Default::default()
        }),
        "merge must carry the stored mode into the running config"
    );
    assert!(
        server
            .manual_strategy
            .as_ref()
            .is_some_and(|manual| manual.mb_logic),
        "a file written before the switch existed follows Moonbot's own stop rule, as Moonbot does"
    );
    let (_, meta) = split(
        std::slice::from_ref(&server),
        &[],
        &[],
        Language::default(),
        MarketDataMode::default(),
        true,
        false,
        false,
        360,
        true,
        0,
        true,
        14,
        UiThemeMode::default(),
        default_ui_scale(),
        100,
        crate::config::CoreSortMode::default(),
        crate::db::valuation::ValuationMode::default(),
        crate::config::LiveScope::default(),
        crate::config::Notation::default(),
        false,
        &Default::default(),
        8,
        TelegramConfig::default(),
    );

    assert_eq!(
        meta.servers.first().and_then(|m| m.manual_strategy.clone()),
        server.manual_strategy,
        "a saved config must keep the strategy the core is set to"
    );
    let text = toml::to_string(&meta).expect("settings must serialize");
    assert!(
        text.contains("strategy = \"Beta\""),
        "the selection must persist by name, got: {text}"
    );
}

/// Regression target: `reconcile::split` dropping `total_mode` — the user's Exclude/Separate
/// choice would hold for one session and every save would reset it to Auto, silently
/// re-adding the core to the Assets total.
#[test]
fn the_total_mode_survives_a_split_and_reload() {
    for (code, mode) in [
        ("exclude", crate::config::TotalMode::Exclude),
        ("separate", crate::config::TotalMode::Separate),
    ] {
        let server = merged_server(
            "",
            &format!("uid = 7\nname = \"alpha\"\ntotal_mode = \"{code}\""),
        );
        assert_eq!(server.total_mode, mode, "merge must read the stored mode");
        let (_, meta) = split(
            std::slice::from_ref(&server),
            &[],
            &[],
            Language::default(),
            MarketDataMode::default(),
            true,
            false,
            false,
            360,
            true,
            0,
            true,
            14,
            UiThemeMode::default(),
            default_ui_scale(),
            100,
            crate::config::CoreSortMode::default(),
            crate::db::valuation::ValuationMode::default(),
            crate::config::LiveScope::default(),
            crate::config::Notation::default(),
            false,
            &Default::default(),
            8,
            TelegramConfig::default(),
        );
        let text = toml::to_string(&meta.servers[0]).expect("server meta must serialize");
        let reloaded = merged_server("", &text);
        assert_eq!(
            reloaded.total_mode, mode,
            "a saved {code} must reload, got: {text}"
        );
    }
}

/// Regression target: `TotalMode`'s deserializer rejecting a malformed value — one hand-edited
/// field would fail the whole `settings.toml` load instead of falling back to Auto.
#[test]
fn a_malformed_total_mode_reads_as_auto_and_keeps_the_rest() {
    for bad in ["\"sometimes\"", "3", "{ a = 1 }", "[1, 2]", "true"] {
        let server = merged_server(
            "",
            &format!("uid = 7\nname = \"alpha\"\ntotal_mode = {bad}\ntransport = \"v2\""),
        );
        assert_eq!(server.total_mode, crate::config::TotalMode::Auto, "{bad}");
        assert_eq!(
            server.transport,
            Some(crate::config::TransportVersion::V2),
            "{bad} must not cost the neighbouring fields"
        );
    }
}

/// Catches the quit question (#1170) going on by default or getting lost on the way to disk. A
/// `settings.toml` written before the setting existed — or one carrying a value that is not a
/// bool — must load with the question OFF and the rest of the file intact; a stored `true` must
/// come out of `merge` and go back into the file through `split`, or a ticked box would hold for
/// one session and silently untick on the next launch.
#[test]
fn the_quit_question_defaults_off_and_survives_merge_and_split() {
    for old in [
        "ui_scale = 1.25\n",
        "confirm_quit = \"yes\"\nui_scale = 1.25\n",
    ] {
        let meta: SettingsFile = toml::from_str(old)
            .unwrap_or_else(|e| panic!("`{old}` must load without the setting: {e}"));
        assert_eq!(meta.ui_scale, 1.25, "`{old}` must keep its other fields");
        let merged = merge(ServersFile::default(), meta, None);
        assert!(!merged.confirm_quit, "`{old}` must leave the question off");
    }

    let stored: SettingsFile =
        toml::from_str("confirm_quit = true\n").expect("a stored question must load");
    let merged = merge(ServersFile::default(), stored, None);
    assert!(merged.confirm_quit, "merge must read the stored choice");
    let (_, meta) = split(
        &merged.servers,
        &merged.groups,
        &merged.core_groups,
        merged.language,
        merged.market_mode,
        merged.charts_split_by_core,
        merged.charts_stack_scroll,
        merged.charts_stack_compress,
        merged.chart_stack_height,
        merged.separate_control_zones,
        merged.main_idle_close_secs,
        merged.log_to_file,
        merged.log_retention_days,
        merged.ui_theme_mode,
        merged.ui_scale,
        merged.chart_memory_percent,
        merged.core_sort,
        merged.report_valuation_mode,
        merged.live_scope,
        merged.number_notation,
        merged.confirm_quit,
        &merged.ai_access,
        merged.next_uid.get(),
        TelegramConfig::default(),
    );
    let text = toml::to_string(&meta).expect("settings must serialize");
    assert!(text.contains("confirm_quit = true"), "{text}");
}

/// Protects established profiles at the load: a pending newcomer exit is honoured only while
/// `servers.enc` holds no core. The app clears the flag in the same pair write that stores the first
/// core, so pending next to cores is a mismatched pair — a copied or partly restored
/// `settings.toml` — and must never arm a −2 % stop on a profile that is not new.
#[test]
fn a_pending_newcomer_exit_is_ignored_once_cores_exist() {
    let pending = || SettingsFile {
        newcomer_exit_pending: true,
        ..Default::default()
    };
    assert!(
        merge(ServersFile::default(), pending(), None).newcomer_exit_pending,
        "no core yet: still pending"
    );

    let servers: ServersFile = toml::from_str(
        r#"
        [[servers]]
        uid = 1
        name = "desk-core"
        "#,
    )
    .expect("servers file must parse");
    assert!(!merge(servers, pending(), None).newcomer_exit_pending);
}

#[test]
fn only_explicit_pre_uid_settings_remap_chart_owners() {
    for (version, remap) in [(0, false), (10, true), (11, false), (SCHEMA_VERSION, false)] {
        let settings = SettingsFile {
            version,
            ..Default::default()
        };
        let merged = merge(ServersFile::default(), settings, None);
        assert_eq!(merged.chart_core_remap_needed, remap);
    }
}
