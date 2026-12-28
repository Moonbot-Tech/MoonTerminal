//! Regression tests for dock-layout schema compatibility and save acknowledgement.

mod instances;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{DockMap, is_compatible_version, save_all_to_path};

/// Sequence making every unwritable test path unique inside one process.
static NEXT_TEMP_PATH: AtomicU64 = AtomicU64::new(1);

/// Return a destination below a path that is deliberately a file, not a directory.
///
/// Returns:
///     Unique destination plus the blocking parent file to remove after the assertion.
fn unwritable_path() -> (PathBuf, PathBuf) {
    let sequence = NEXT_TEMP_PATH.fetch_add(1, Ordering::Relaxed);
    let blocker = std::env::temp_dir().join(format!(
        "moonterminal-blocked-docks-parent-{}-{sequence}",
        std::process::id()
    ));
    std::fs::write(&blocker, b"not a directory").expect("blocking test file must be written");
    (blocker.join("docks.json"), blocker)
}

/// `dock_persist.rs:DOCK_VERSION` changing from 8 back to 7 must fail here; accepting a saved v7
/// layout would leave existing users with Log before News and Core Status.
#[test]
fn version_seven_layouts_are_rebuilt_for_log_last() {
    assert!(!is_compatible_version(Some(7)));
}

/// Adding an optional book must not reset v8 layouts or create a tab in an existing group.
#[test]
fn version_eight_without_exchange_books_still_restores() {
    let old: DockMap = serde_json::from_str(
        r#"{"GROUP_A":{"version":8,"center":{"panel_name":"ChartTabs",
            "children":[],"info":{"panel":{"group":"GROUP_A"}}}}}"#,
    )
    .expect("saved v8 layout");
    let panels = super::docked_panels(&old);
    assert!(panels.contains(&("GROUP_A", "ChartTabs")));
    assert!(!panels.contains(&("GROUP_A", "ExchangeBooks")));
}

/// A v8 dock must restore the book against its own Main chart while keeping a preset's
/// omitted panel state out of the visible panel list.
#[test]
fn exchange_books_round_trip_their_group_in_version_eight() {
    let state = moon_ui::DockAreaState {
        version: Some(8),
        center: crate::panels::ExchangeBooksPanel::saved_state(
            "GROUP_B",
            moon_core::config::BookKind::Ladder,
        ),
        ..Default::default()
    };
    let mut stored = super::StoredDock::from(state);
    stored.hidden.insert(
        "Coins".into(),
        super::panel_state_with_group("Coins", "GROUP_B"),
    );
    let encoded = serde_json::to_string(&DockMap::from([("GROUP_B".into(), stored)]))
        .expect("serialize books");
    let decoded: DockMap = serde_json::from_str(&encoded).expect("restore books");
    let docked = super::docked_panels(&decoded);
    assert!(docked.contains(&("GROUP_B", "ExchangeBooks")));
    assert!(!docked.contains(&("GROUP_B", "Coins")));
    let stored = decoded.get("GROUP_B").expect("group layout");
    assert_eq!(super::group_of(&stored.hidden["Coins"].info), "GROUP_B");
    let panel = &stored.dock.center;
    assert_eq!(super::group_of(&panel.info), "GROUP_B");
    assert!(crate::panels::registry::supports(&panel.panel_name));
}

/// Changing `dock_persist.rs:save_all_to_path` to return success after an atomic-write error must
/// fail: startup would clear `dock_dirty` and never retry the user's Classic layout.
#[test]
fn dock_save_reports_an_atomic_write_failure() {
    let (path, blocker) = unwritable_path();
    let saved = save_all_to_path(&DockMap::new(), &path);
    std::fs::remove_file(blocker).expect("blocking test file must be removed");
    assert!(!saved);
    assert!(!path.exists());
}

/// A v8 layout holding Detects, DetectsStrip, Coins and BtcMini saves and loads back with every
/// panel under its own stable name and group, and each name has a restore factory: Detects and
/// DetectsStrip registered by hand, Coins and BtcMini through the shared registry.
#[test]
fn new_panels_round_trip_v8_save_load() {
    use moon_ui::{DockAreaState, PanelInfo, PanelState};
    let names = ["Detects", "DetectsStrip", "Coins", "BtcMini"];
    let center = PanelState {
        panel_name: String::new(),
        children: names
            .iter()
            .map(|n| super::panel_state_with_group(n, "G1"))
            .collect(),
        info: PanelInfo::panel(serde_json::json!({})),
    };
    let mut map = DockMap::new();
    map.insert(
        "G1".to_string(),
        DockAreaState {
            version: Some(super::DOCK_VERSION),
            center,
            left_dock: None,
            right_dock: None,
            bottom_dock: None,
        }
        .into(),
    );
    let path = std::env::temp_dir().join(format!(
        "moonterminal-docks-roundtrip-{}.json",
        std::process::id()
    ));
    assert!(save_all_to_path(&map, &path));
    let text = std::fs::read_to_string(&path).expect("saved layout must be readable");
    std::fs::remove_file(&path).expect("temp layout must be removed");
    let loaded: DockMap = serde_json::from_str(&text).expect("saved layout must parse");
    let docked = super::docked_panels(&loaded);
    for name in names {
        assert!(docked.contains(&("G1", name)), "{name} lost on reload");
    }
    let src = include_str!("../dock_persist.rs");
    assert!(src.contains("register_panel(cx, \"Detects\""));
    assert!(src.contains("register_panel(cx, \"DetectsStrip\""));
    assert!(src.contains("DetectsPanel::new_strip("));
    for name in ["Coins", "BtcMini"] {
        assert!(crate::panels::registry::find(name).is_some(), "{name}");
    }
}
