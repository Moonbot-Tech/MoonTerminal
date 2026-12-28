//! Runtime configuration-constructor regressions.

use super::{AppConfig, BadgesConfig, ChartThemeSet, OrdersStyleSet, UiThemeMode};

/// A validation failure must not copy an unsanitized editor name into a save diagnostic.
#[test]
fn save_error_uses_the_duplicate_rows_own_label() {
    let mut cfg = one_core_in_the_default_group();
    let mut row = cfg.servers[0].clone();
    row.id = 42;
    row.name = "FIRST".into();
    cfg.servers.push(row);
    let error = cfg.validate().expect_err("duplicate name");
    assert_eq!(error.to_string(), "duplicate server name: FIRST");
    assert_eq!(
        super::save_error_for_log(&error).to_string(),
        "duplicate server name: core 42 «FIRST»"
    );
    cfg.servers[1].name = "UNIT»\nB".into();
    let error = cfg.validate().expect_err("duplicate key");
    assert_eq!(error.to_string(), "duplicate API key (server: UNIT»\nB)");
    assert_eq!(
        super::save_error_for_log(&error).to_string(),
        "duplicate API key (core 42 «UNIT> B»)"
    );
}

/// Hiding the entire error instead of just private fields loses the OS cause of a refused save.
#[test]
fn save_error_keeps_io_context_and_reason() {
    let dir = tempfile::tempdir().expect("private config directory");
    let file = dir.path().join("blocked");
    std::fs::write(&file, b"occupied").expect("block parent");
    let error =
        super::toml_io::write_atomic(&file.join("settings.toml"), b"enabled = true", "settings")
            .expect_err("a file cannot contain a directory");
    let cause = error.downcast_ref::<std::io::Error>().expect("OS cause");
    let line = super::save_error_for_log(&error).to_string();
    assert!(
        line.contains("settings") && line.contains(&cause.to_string()),
        "{line}"
    );
}

/// A failed startup read must not let a later save overwrite the document with fallback values.
#[test]
fn failed_config_load_preserves_the_original_on_save() {
    const CHILD: &str = "MOON_CONFIG_PRESERVATION_CASE";
    const ROOT: &str = "MOON_CONFIG_PRESERVATION_ROOT";
    let Ok(case) = std::env::var(CHILD) else {
        let mut failures = Vec::new();
        for kind in [
            "layout",
            "hotkeys",
            "theme-flat",
            "theme-paired",
            "orders-flat",
            "orders-paired",
            "storage",
            "detects",
            "arb",
            "badges",
            "detect-badges",
            "news-tags",
            "updates",
            "figures",
        ] {
            for mode in ["corrupt", "unreadable"] {
                let case = format!("{kind}-{mode}");
                let root = std::env::temp_dir()
                    .join(format!("moon-preserve-{case}-{}", std::process::id()));
                std::fs::create_dir_all(&root).unwrap();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "config::tests::failed_config_load_preserves_the_original_on_save",
                        "--nocapture",
                    ])
                    .env(CHILD, &case)
                    .env(ROOT, &root)
                    .output()
                    .unwrap();
                std::fs::remove_dir_all(root).unwrap();
                if !output.status.success()
                    || !String::from_utf8_lossy(&output.stdout).contains("1 passed")
                {
                    failures.push(format!(
                        "{case}: {}",
                        String::from_utf8_lossy(&output.stderr)
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os(ROOT).unwrap());
    assert!(super::paths::set_data_dir_override(root));
    let unreadable = case.ends_with("-unreadable");
    let kind = case.rsplit_once('-').unwrap().0;
    let body: &[u8] = if kind.ends_with("-paired") {
        b"[dark\n"
    } else {
        b"[broken\n"
    };
    use super::paths;
    match kind {
        "layout" => preserve_config_fixture(
            paths::layout_path(),
            body,
            unreadable,
            || super::WindowLayout::load(super::ProfileAge::Established),
            |cfg| {
                cfg.save();
            },
        ),
        "hotkeys" => preserve_config_fixture(
            paths::hotkeys_path(),
            body,
            unreadable,
            || super::HotkeysConfig::load().expect("existing file is not a migration source"),
            |cfg| {
                let _ = cfg.save();
            },
        ),
        "theme-flat" | "theme-paired" => preserve_config_fixture(
            paths::theme_path(),
            body,
            unreadable,
            ChartThemeSet::load,
            |cfg| {
                let _ = cfg.save();
            },
        ),
        "orders-flat" | "orders-paired" => preserve_config_fixture(
            paths::orders_path(),
            body,
            unreadable,
            OrdersStyleSet::load,
            |cfg| {
                let _ = cfg.save();
            },
        ),
        "storage" => preserve_config_fixture(
            paths::storage_path(),
            body,
            unreadable,
            super::storage::load,
            |cfg| super::storage::save(&cfg),
        ),
        "detects" => preserve_config_fixture(
            paths::detects_view_path(),
            body,
            unreadable,
            super::detect_view::DetectViewFile::load,
            |cfg| {
                cfg.save();
            },
        ),
        "arb" => preserve_config_fixture(
            paths::arb_view_path(),
            body,
            unreadable,
            super::arb_view::ArbViewCfg::load,
            |cfg| cfg.save(),
        ),
        "badges" => preserve_config_fixture(
            paths::tab_badges_path(),
            body,
            unreadable,
            super::TabBadgeSettings::load,
            |cfg| {
                cfg.save();
            },
        ),
        "detect-badges" => preserve_config_fixture(
            paths::badges_path(),
            body,
            unreadable,
            super::BadgesConfig::load,
            |cfg| cfg.save(),
        ),
        "news-tags" => preserve_config_fixture(
            paths::news_tags_path(),
            body,
            unreadable,
            super::NewsTagSettings::load,
            |cfg| cfg.save(),
        ),
        "updates" => preserve_config_fixture(
            paths::core_updates_path(),
            body,
            unreadable,
            super::CoreUpdateHistory::load,
            |cfg| assert!(cfg.save().is_err()),
        ),
        "figures" => preserve_config_fixture(
            paths::figures_path(),
            body,
            unreadable,
            crate::figures::FigureStore::load,
            |mut cfg| {
                use crate::figures::tools::HLine;
                use crate::figures::{DrawStyle, Figure, FigureKind};
                cfg.add(
                    1,
                    "BTCUSDT",
                    Figure::new(
                        FigureKind::HLine(HLine { price: 42.0 }),
                        DrawStyle::default(),
                        0.0,
                    ),
                );
                cfg.save();
            },
        ),
        _ => panic!("unknown fixture {case}"),
    }
}

/// Simulate either malformed bytes or a read failure that disappears before the next save.
fn preserve_config_fixture<T>(
    path: std::path::PathBuf,
    original: &[u8],
    unreadable: bool,
    load: impl FnOnce() -> T,
    save: impl FnOnce(T),
) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    if unreadable {
        std::fs::create_dir(&path).unwrap();
    } else {
        std::fs::write(&path, original).unwrap();
    }
    let cfg = load();
    if unreadable {
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, original).unwrap();
    }
    save(cfg);
    assert!(
        std::fs::read(&path).unwrap() == original,
        "a fallback must not replace the unread original"
    );
    let unrelated = path.with_extension("unrelated");
    super::write_file_atomic(&unrelated, b"independent saved state", "fixture").unwrap();
    assert_eq!(
        std::fs::read(unrelated).unwrap(),
        b"independent saved state"
    );
}

/// Failed atomic writes must retain figure edits and report badge failure for the next save window.
#[test]
fn figures_and_badges_retry_after_transient_write_failure() {
    const ROOT: &str = "MOON_SAVE_RETRY_TEST_ROOT";
    let Some(root) = std::env::var_os(ROOT) else {
        let root = std::env::temp_dir().join(format!("moon-save-retry-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "config::tests::figures_and_badges_retry_after_transient_write_failure",
                "--nocapture",
            ])
            .env(ROOT, &root)
            .output()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    assert!(super::paths::set_data_dir_override(root.into()));
    use crate::figures::tools::HLine;
    use crate::figures::{DrawStyle, Figure, FigureKind, FigureStore};
    let mut figures = FigureStore::default();
    figures.add(
        1,
        "BTCUSDT",
        Figure::new(
            FigureKind::HLine(HLine { price: 42.0 }),
            DrawStyle::default(),
            0.0,
        ),
    );
    let path = super::paths::figures_path();
    std::fs::create_dir_all(&path).unwrap();
    figures.save();
    assert!(figures.dirty, "a failed write must leave the edit pending");
    std::fs::remove_dir(path).unwrap();
    figures.save();
    assert!(!figures.dirty);
    assert_eq!(
        FigureStore::load().figures(1, "BTCUSDT")[0].kind,
        FigureKind::HLine(HLine { price: 42.0 })
    );

    let mut badges = super::TabBadgeSettings::default();
    badges.set_counters_visible("Orders", false);
    let path = super::paths::tab_badges_path();
    std::fs::create_dir_all(&path).unwrap();
    assert!(
        !badges.save(),
        "the coordinator must be told to retain dirty"
    );
    std::fs::remove_dir(path).unwrap();
    assert!(badges.save());
    assert!(!super::TabBadgeSettings::load().counters_visible("Orders"));
}

/// Regression target: removing `ensure_server_group_configs` from
/// `AppConfig::build_plaintext_config` leaves the environment-backed core without durable
/// group-local Size, TP, or SL state.
#[test]
fn plaintext_config_materializes_its_server_group() {
    let config = AppConfig::build_plaintext_config(
        None,
        ChartThemeSet::default(),
        OrdersStyleSet::default(),
        BadgesConfig::default(),
        vec![(1, "synthetic".to_string())],
        "desk".to_string(),
        "BTCUSDT".to_string(),
        "synthetic".to_string(),
        true,
        super::schema::SettingsFile::default(),
    );

    assert_eq!(
        config.groups,
        vec![super::GroupConfig::new("desk")],
        "the plaintext runtime must own concrete local controls for its server group"
    );
}

/// The bench's cores must BE the cores its data belongs to, so the list arrives as uid/name pairs
/// read out of the reports database rather than as one fixed core.
#[test]
fn a_plaintext_config_carries_every_core_it_was_given() {
    let config = AppConfig::build_plaintext_config(
        None,
        ChartThemeSet::default(),
        OrdersStyleSet::default(),
        BadgesConfig::default(),
        vec![(1, "BB1".to_string()), (3, "BinF1".to_string())],
        "desk".to_string(),
        "BTCUSDT".to_string(),
        "synthetic".to_string(),
        true,
        super::schema::SettingsFile::default(),
    );

    let cores: Vec<(u64, &str)> = config
        .servers
        .iter()
        .map(|s| (s.uid, s.name.as_str()))
        .collect();
    assert_eq!(cores, vec![(1, "BB1"), (3, "BinF1")]);
    // Breakage: since schema v11 the runtime CoreId EQUALS the uid, and everything binds to it.
    // A positional id brought the second core up as core 2 while its trades said core 3.
    for server in &config.servers {
        assert_eq!(server.id, server.uid, "CoreId must equal the uid");
    }
    // Breakage: a counter fixed at 2 hands the next core a uid that is already in use here.
    let mut counter = config.next_uid.clone();
    assert_eq!(
        counter.issue(),
        4,
        "the counter must start above the highest uid given"
    );
}

/// Breakage: a malformed list silently configuring fewer cores than asked for shows up as empty
/// panels, which reads as a data problem rather than as a typo in the environment.
#[test]
fn a_malformed_core_list_is_refused() {
    assert!(AppConfig::parse_plaintext_cores("1:BB1,3:BinF1").is_ok());
    assert!(AppConfig::parse_plaintext_cores("  1 : BB1 , 3 : BinF1 ").is_ok());
    for bad in ["", "BB1", "1:", "0:BB1", "x:BB1", "1:BB1,1:Other"] {
        assert!(
            AppConfig::parse_plaintext_cores(bad).is_err(),
            "{bad:?} must be refused"
        );
    }
}

/// Breakage: the test config used to hardcode its own defaults, so nothing arranged in Settings
/// survived a bench launch - two cores opened six chart tabs however the developer had set it, and
/// a pinned layout was impossible.
#[test]
fn a_plaintext_config_keeps_the_settings_it_was_given() {
    let settings = super::schema::SettingsFile {
        charts_split_by_core: false,
        chart_stack_height: 321,
        ..super::schema::SettingsFile::default()
    };

    let config = AppConfig::build_plaintext_config(
        None,
        ChartThemeSet::default(),
        OrdersStyleSet::default(),
        BadgesConfig::default(),
        vec![(1, "BB1".to_string())],
        "desk".to_string(),
        "BTCUSDT".to_string(),
        "synthetic".to_string(),
        true,
        settings,
    );

    assert!(!config.charts_split_by_core);
    assert_eq!(config.chart_stack_height, 321);
    // …except the one thing a bench must never inherit: a Main chart that closes itself after a
    // quiet minute takes the screenshot with it.
    assert_eq!(config.main_idle_close_secs, 0);
}

/// Catches `config/mod.rs:AppConfig::chart_theme` treating Graphite as light.
/// If it selects the light chart set, Graphite's dark interface paints charts with the wrong palette.
#[test]
fn graphite_chart_theme_uses_the_existing_dark_chart_set() {
    let mut config = AppConfig::blank(None);
    config.ui_theme_mode = UiThemeMode::Graphite;
    assert_eq!(config.chart_theme(), &config.theme.dark);
}

/// Catches `config/mod.rs:AppConfig::chart_theme` or `chart_theme_mut` choosing the table by
/// `is_light()` again. Obsidian is dark by that answer, so the chart would draw the dark set's grey
/// ground inside near-black panels, and every Appearance picker would write into `[dark]` — a
/// table the Obsidian chart never reads — while the pair disagreeing would show one set's colour
/// and store it in the other.
#[test]
fn obsidian_chart_theme_reads_and_writes_its_own_table() {
    let mut config = AppConfig::blank(None);
    config.ui_theme_mode = UiThemeMode::Obsidian;
    config.theme.dark.bg = [1, 1, 1];
    config.theme.light.bg = [2, 2, 2];
    config.theme.obsidian.bg = [3, 3, 3];
    let (dark, light) = (config.theme.dark.clone(), config.theme.light.clone());

    assert_eq!(config.chart_theme().bg, [3, 3, 3]);

    config.chart_theme_mut().grid = [9, 9, 9];
    assert_eq!(config.theme.obsidian.grid, [9, 9, 9]);
    assert_eq!(
        config.theme.dark, dark,
        "the dark table must stay untouched"
    );
    assert_eq!(
        config.theme.light, light,
        "the light table must stay untouched"
    );
}

/// A config with one core in the window group `default`, the group every core of a fresh profile
/// joins, and no group row yet unless the caller keeps the one the builder materializes.
fn one_core_in_the_default_group() -> AppConfig {
    AppConfig::build_plaintext_config(
        None,
        ChartThemeSet::default(),
        OrdersStyleSet::default(),
        BadgesConfig::default(),
        vec![(1, "first".to_string())],
        "default".to_string(),
        "BTCUSDT".to_string(),
        "first".to_string(),
        true,
        super::schema::SettingsFile::default(),
    )
}

/// Protects established profiles: a `settings.toml` written before the newcomer exit existed
/// omits the flag and must read as "not pending", so a later group row stays neutral — no stop
/// switched on by an update.
#[test]
fn an_old_settings_file_never_gets_the_newcomer_exit() {
    let old: super::schema::SettingsFile =
        toml::from_str("version = 17\nnext_uid = 4\n").expect("an old settings file parses");
    assert!(!old.newcomer_exit_pending);

    let mut config = one_core_in_the_default_group();
    assert!(!config.newcomer_exit_pending);
    config.groups.clear();
    config.prepare_save().expect("save prepares");
    assert_eq!(
        config.group("default").trade.exit,
        super::GroupExitSettings::default()
    );
}

/// Protects the newcomer seed across what a fresh profile does before its first core: a save with
/// no core (the connect wizard's language or theme pick) prunes every group row, and a restart
/// reads only `settings.toml` — the flag must survive both, and a group read meanwhile shows the
/// newcomer exit.
#[test]
fn the_newcomer_exit_stays_pending_until_the_first_core() {
    let mut config = AppConfig::blank(None);
    config.newcomer_exit_pending = true;
    config.prepare_save().expect("a coreless save prepares");
    assert!(config.newcomer_exit_pending, "no core yet: still pending");
    assert_eq!(
        config.group("default").trade.exit,
        super::GroupExitSettings::newcomer()
    );

    let (_, settings) = config.split_files();
    let text = toml::to_string(&settings).expect("settings serialize");
    let back: super::schema::SettingsFile = toml::from_str(&text).expect("settings parse back");
    assert!(
        back.newcomer_exit_pending,
        "a restart still finds it pending"
    );
}

/// Protects the hand-over: the first save with a core writes the newcomer exit into that core's
/// group row — whether the row was made by this save or already made, neutral, by the Settings
/// draft — and only then clears the flag, so a group added later is neutral. An exit the trader
/// already set is left alone.
#[test]
fn the_first_core_gets_the_newcomer_exit_and_the_flag_clears() {
    for keep_draft_row in [false, true] {
        let mut config = one_core_in_the_default_group();
        if !keep_draft_row {
            config.groups.clear();
        }
        config.newcomer_exit_pending = true;
        config.prepare_save().expect("save prepares");
        let exit = config
            .group_ref("default")
            .expect("the core's group row is stored")
            .trade
            .exit;
        assert!(exit.stop_loss_enabled);
        assert_eq!(exit.stop_loss_pct, -2.0);
        assert_eq!(exit.fixed_sell_pcts, [1.0, 3.0, 5.0, 10.0, 20.0, 30.0]);
        assert!(!config.newcomer_exit_pending);
        assert_eq!(
            config.group("later").trade.exit,
            super::GroupExitSettings::default()
        );
    }

    let mut chosen = one_core_in_the_default_group();
    chosen.groups[0].trade.exit.stop_loss_pct = -7.0;
    let before = chosen.groups[0].trade.exit;
    chosen.newcomer_exit_pending = true;
    chosen.prepare_save().expect("save prepares");
    assert_eq!(chosen.groups[0].trade.exit, before);
    assert!(!chosen.newcomer_exit_pending);
}

/// Protects the "one group" rule: a first save that brings cores in two groups (an import) gives
/// the newcomer exit only to the first core's group; the other group stays neutral.
#[test]
fn only_the_first_cores_group_gets_the_newcomer_exit() {
    let mut config = one_core_in_the_default_group();
    let mut second = config.servers[0].clone();
    second.uid = 2;
    second.id = 2;
    second.name = "second".to_string();
    second.group = "other".to_string();
    second.key = super::Secret::default();
    config.servers.push(second);
    config.groups.clear();
    config.newcomer_exit_pending = true;
    config.prepare_save().expect("save prepares");

    let exit_of = |name: &str| {
        config
            .group_ref(name)
            .expect("every core's group row is stored")
            .trade
            .exit
    };
    assert_eq!(exit_of("default"), super::GroupExitSettings::newcomer());
    assert_eq!(exit_of("other"), super::GroupExitSettings::default());
}

/// Protects the wizard-then-Settings path. The wizard stores the first core (the live flag
/// clears) and pushes it into an open Settings preview, which still carries the flag it was opened
/// with and gets a NEUTRAL row for the core's group (`ensure_server_group_configs`). A Settings
/// Save saves that preview — and its own `prepare_save` must still give the untouched row the
/// newcomer exit, or the Save would write a neutral row over the one the wizard stored. The exit
/// engages S1, so the first order sells at the visible 1 % preset, not the hidden main TP.
#[test]
fn a_settings_save_after_the_wizard_keeps_the_newcomer_exit() {
    let mut preview = one_core_in_the_default_group();
    preview.newcomer_exit_pending = true;
    assert_eq!(
        preview.group_ref("default").map(|g| g.trade.exit),
        Some(super::GroupExitSettings::default()),
        "the preview holds a neutral row for the wizard's core"
    );
    preview.prepare_save().expect("the Settings Save prepares");

    let exit = preview
        .group_ref("default")
        .expect("the core's group row is stored")
        .trade
        .exit;
    assert_eq!(exit, super::GroupExitSettings::newcomer());
    assert_eq!(exit.fixed_sell_slot, Some(1));
    assert_eq!(exit.effective_take_profit_pct(), 1.0);
    assert!(!preview.newcomer_exit_pending);
}

/// Keep process-wide paths, profile age and write protection private to one test.
pub(super) fn in_test_profile(run: impl FnOnce()) {
    const CHILD: &str = "MOON_TEMP_PROFILE_TEST";
    let test = std::thread::current();
    if std::env::var(CHILD).ok().as_deref() == test.name() {
        assert!(super::paths::set_data_dir_override(
            std::env::current_dir().unwrap()
        ));
        return run();
    }
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test.name().unwrap(), "--nocapture"])
        .current_dir(dir.path())
        .env_remove("MOON_CONFIG_PLAINTEXT")
        .env(CHILD, test.name().unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn foreign_working_directory_toml_is_not_a_profile() {
    in_test_profile(|| {
        std::fs::write("config.toml", "[unrelated").unwrap();
        assert_eq!(super::profile_age(), super::ProfileAge::FirstRun);
        let cfg = AppConfig::load(None, false).unwrap();
        assert!(cfg.newcomer_exit_pending && cfg.servers.is_empty());
        std::fs::write("config.toml", "other = true").unwrap();
        assert!(AppConfig::load(None, false).unwrap().servers.is_empty());
        assert!(!super::paths::servers_path().exists());
    });
}

#[test]
fn starting_over_without_servers_keeps_the_profile() {
    in_test_profile(|| {
        let text = r#"
            version = 18
            language = "vi"
            ui_scale = 1.25
            next_uid = 42
            [[core_groups]]
            name = "desk"
            cores = [3, 7, 9]
        "#;
        std::fs::write(super::paths::settings_path(), text).unwrap();
        for _ in 0..2 {
            let cfg = AppConfig::load(None, false).unwrap();
            assert!(cfg.servers.is_empty() && !cfg.newcomer_exit_pending);
            assert_eq!(cfg.language, super::Language::Vi);
            assert_eq!(cfg.ui_scale, 1.25);
            assert_eq!(cfg.next_uid.get(), 42);
            assert_eq!(cfg.core_groups[0].cores, [3, 7, 9]);
            super::store::write_settings(&cfg.split_files().1).unwrap();
        }
        assert!(!super::paths::servers_path().exists());
    });
}

#[test]
fn login_quarantine_survives_the_second_read_and_prevents_daily_rotation() {
    use super::{SettingsReset, config_problems, paths, presentation_prefs, store};
    in_test_profile(|| {
        std::fs::write(paths::settings_path(), "[broken").unwrap();
        std::fs::write(paths::servers_path(), "fixture").unwrap();
        presentation_prefs();
        assert_eq!(
            std::fs::read_to_string(paths::settings_path().with_extension("toml.bak")).unwrap(),
            "[broken"
        );
        let (settings, status) = store::read_settings();
        assert_eq!(status, super::toml_io::ConfigLoad::Corrupt);
        assert_eq!(
            config_problems().settings_reset,
            Some(SettingsReset::Quarantined)
        );
        store::write_settings(&settings).unwrap();
        assert!(matches!(
            super::backup_due_at(0),
            Ok(crate::backups::DueOutcome::SourceMissing)
        ));
    });
}

#[test]
fn only_missing_metadata_beside_connections_is_a_reset() {
    use super::{SettingsReset, config_problems, paths, store};
    in_test_profile(|| {
        store::read_settings();
        assert_eq!(config_problems().settings_reset, None);
        std::fs::write(paths::servers_path(), "fixture").unwrap();
        store::read_settings();
        assert_eq!(
            config_problems().settings_reset,
            Some(SettingsReset::Missing)
        );
        std::fs::create_dir(paths::settings_path()).unwrap();
        store::read_settings();
        assert_eq!(
            config_problems().settings_reset,
            Some(SettingsReset::Unreadable)
        );
        std::fs::remove_dir(paths::settings_path()).unwrap();
        std::fs::write(paths::settings_path(), "version = 18").unwrap();
        store::read_settings();
        assert_eq!(config_problems().settings_reset, None);
        assert!(super::is_sealed(&paths::settings_path()));
    });
}

#[test]
fn a_bad_layout_key_keeps_its_neighbours_and_the_original() {
    use super::{ProfileAge, WindowLayout, config_problems, paths};
    in_test_profile(|| {
        let path = paths::layout_path();
        let text = "groups = 7\nscreener_columns = ['kept']\nchart_action_buttons_migrated = true";
        std::fs::write(&path, text).unwrap();
        let load = || WindowLayout::load(ProfileAge::Established);
        let layout = load();
        assert!(layout.chart_action_buttons_migrated);
        assert_eq!(config_problems().layout_keys, ["groups"]);
        assert!(layout.save());
        assert_eq!(
            std::fs::read_to_string(path.with_extension("toml.bak")).unwrap(),
            text
        );
        assert_eq!(load().screener_columns, layout.screener_columns);
        assert!(std::fs::read_to_string(&path).unwrap().contains("kept"));
    });
}

#[test]
fn only_a_readable_layout_can_request_legacy_chart_migrations() {
    use super::{ProfileAge, WindowLayout, paths};
    in_test_profile(|| {
        let markers = || {
            let layout = WindowLayout::load(ProfileAge::Established);
            [
                layout.chart_graphics_from_theme_migrated,
                layout.chart_action_buttons_migrated,
                layout.chart_strategy_filters_migrated,
                layout.chart_path_visibility_migrated,
                layout.chart_book_width_migrated,
            ]
        };
        assert_eq!(markers(), [true; 5]);
        std::fs::write(paths::layout_path(), "groups = {}").unwrap();
        assert_eq!(markers(), [false; 5]);
        std::fs::write(paths::layout_path(), "[broken").unwrap();
        assert_eq!(markers(), [true; 5]);
    });
}

#[test]
fn truncated_preferences_cannot_certify_a_profile_or_legacy_layout() {
    use super::{ProfileAge, SettingsReset, WindowLayout, config_problems, paths, store};
    in_test_profile(|| {
        std::fs::write(paths::servers_path(), "fixture").unwrap();
        std::fs::write(paths::settings_path(), "").unwrap();
        std::fs::write(paths::layout_path(), "  ").unwrap();
        store::read_settings();
        assert_eq!(
            config_problems().settings_reset,
            Some(SettingsReset::Quarantined)
        );
        assert!(WindowLayout::load(ProfileAge::Established).chart_action_buttons_migrated);
        assert!(matches!(
            super::backup_due_at(0),
            Ok(crate::backups::DueOutcome::SourceMissing)
        ));
    });
}
