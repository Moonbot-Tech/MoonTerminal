//! Export actual duplicate table instances into an independent profile, then save another copy.

use super::*;
use crate::panels::instance::live as panel;
use moon_core::config::{
    ReportFilterPrefs,
    presets::{
        Preset,
        edit::EditView,
        ids::{is_copy, kind_of},
        sections::{
            blocks::{BlockEntry, BlockSettings, ReportBlock, TableBlock, TableCores, TableKind},
            columns::TableColumns,
        },
        user,
    },
};

const TABLES: [BlockKind; 3] = [BlockKind::Orders, BlockKind::Report, BlockKind::Coins];
const FILE: &str = "MOON_TEST_TABLE_TRANSFER";
const ACCOUNT: &str = "ACCOUNT_UNIT";
const MASK: &str = "STRATEGY_UNIT";

/// The original selects a local core, its duplicate follows the active one. A report
/// also has an independent Open switch and a private strategy query. Only the
/// Report and Coins copies carry their respective private core names.
fn entry(kind: BlockKind, copy: bool, local: bool) -> BlockEntry {
    let (uid, copy_core, mut keys) = match kind {
        BlockKind::Orders => (1, "CORE_A", ["size", "core"]),
        BlockKind::Report => (2, "CORE_B", ["coin", "buydate"]),
        BlockKind::Coins => (3, "CORE_C", ["vol24", "d3h"]),
        _ => unreachable!(),
    };
    let core = if copy { copy_core } else { "CORE_A" };
    if copy {
        keys.reverse();
    }
    let table = TableBlock {
        cores: if copy {
            TableCores::Active
        } else if local {
            TableCores::Uids(vec![uid])
        } else {
            TableCores::All
        },
        real: (kind == BlockKind::Orders).then_some(if copy {
            TableKind::Emu
        } else {
            TableKind::Real
        }),
        filter_row: Some(!copy),
        columns: Some(TableColumns {
            order: keys.map(String::from).into(),
            visible: vec![keys[0].to_owned()],
        }),
    };
    let settings = if kind == BlockKind::Report {
        BlockSettings::Report(ReportBlock {
            table,
            filters: Some(ReportFilterPrefs {
                show_open: Some(copy),
                strategy_name_mask: local.then(|| MASK.to_string()),
                overview_cores: local.then_some(vec![uid]),
                ..Default::default()
            }),
            show_comment: Some(!copy),
        })
    } else {
        BlockSettings::Table(table)
    };
    BlockEntry {
        label: local.then(|| format!("{core} {ACCOUNT}")),
        settings: Some(settings),
        ..Default::default()
    }
}

/// Read the dock as well as the entries. A surviving setting without its panel is a loss too.
fn check(preset: &Preset, local: bool) -> Vec<String> {
    let view = EditView::read(preset.mode, &preset.sections).unwrap();
    let names = view.panel_names();
    assert_eq!(names.len(), 2 * TABLES.len());
    for kind in TABLES {
        assert!(names.iter().any(|name| name == kind.panel_name()));
        assert_eq!(
            names
                .iter()
                .filter(|name| is_copy(name) && kind_of(name) == Some(kind))
                .count(),
            1
        );
    }
    for name in &names {
        let expected = entry(kind_of(name).unwrap(), is_copy(name), local);
        assert_eq!(view.blocks.entries[name], expected, "{name}");
    }
    names
}

/// Both editions must install six distinct views, each reading its own settings.
fn installed(t: &mut Terminal, names: &[String], local: bool) {
    t.with_shell(|s, _, cx| {
        let mut views = std::collections::HashSet::new();
        for name in names {
            let view = panel::view(s.dock.entity_id(), name, cx)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert!(views.insert(view.entity_id()), "shared {name}");
            let expected = entry(kind_of(name).unwrap(), is_copy(name), local);
            assert_eq!(
                s.backend.read(cx).block(GROUP, name),
                Some(&expected),
                "{name}"
            );
        }
    });
}

/// Register the portable file in a profile with no previous user definitions or table overrides.
fn receive(t: &mut Terminal, file: &std::path::Path) {
    let (imported, mut widened) = user::read_import(file).unwrap();
    widened.sort();
    assert_eq!(widened, ["Coins", "Orders", "Report"]);
    let names = check(&imported, false);
    let id = t.backend.update(&mut t.cx, |b, _| {
        assert!(b.presets.users.is_empty());
        b.presets
            .add_user(&paths::user_presets_dir(), imported, &[], true)
            .unwrap()
    });
    t.choose(&id);
    installed(t, &names, false);
    act(t, |s, w, cx| open(s, Entry::Current, w, cx));
    act(t, |s, w, cx| save_as(s, "Receiver".into(), w, cx));
    let state = load(t);
    assert_eq!(state.users.len(), 2);
    let active = state.active(GROUP, PresetMode::Manual);
    assert_ne!(active, id);
    let saved = state.users.iter().find(|p| p.id == active).unwrap();
    assert_eq!(saved.name, PresetName::Text("Receiver".into()));
    assert_eq!(check(saved, false), names);
    installed(t, &names, false);
}

/// A second test process gives the recipient its own config root, journal and live panels.
#[test]
fn three_table_copies_survive_export_import_and_save_as() {
    const TEST: &str = concat!(
        module_path!(),
        "::three_table_copies_survive_export_import_and_save_as"
    );
    run(TEST, |t| {
        if let Some(file) = std::env::var_os(FILE) {
            return receive(t, std::path::Path::new(&file));
        }
        act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
        for kind in TABLES {
            let name = kind.panel_name().to_owned();
            edit(t, EditOp::Add(kind));
            edit(
                t,
                EditOp::SetBlock {
                    name: name.clone(),
                    entry: Box::new(entry(kind, false, true)),
                },
            );
            let copy = act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    e.apply(EditOp::Duplicate(name), cx).unwrap().name
                })
            });
            assert!(is_copy(&copy));
            edit(
                t,
                EditOp::SetBlock {
                    name: copy,
                    entry: Box::new(entry(kind, true, true)),
                },
            );
        }
        type_name(t, "Sender");
        act(t, save);
        let state = load(t);
        let id = state.active(GROUP, PresetMode::Manual);
        let saved = state.users.iter().find(|p| p.id == id).unwrap();
        let names = check(saved, true);
        installed(t, &names, true);
        let local = moon_core::config::presets::to_json(saved);
        let file = paths::cfg_dir().join("tables.json");
        user::export_with_library(&file, saved, &state.library).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        for private in [ACCOUNT, MASK, "CORE_A", "CORE_B", "CORE_C", "\"uids\""] {
            assert!(local.contains(private), "missing {private} before export");
            assert!(!text.contains(private), "leaked {private}");
        }
        assert_eq!(check(&user::read(&file).unwrap(), false), names);

        let receiver = paths::cfg_dir().join("destination");
        fs::create_dir(&receiver).unwrap();
        let target = TEST.split_once("::").unwrap().1;
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([target, "--exact", "--nocapture"])
            .env("MOON_TEST_DATA_ROOT", receiver)
            .env(FILE, file)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&result.stderr)
        );
    });
}
