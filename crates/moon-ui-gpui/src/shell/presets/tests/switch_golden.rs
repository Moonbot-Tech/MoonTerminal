//! Frozen v1 observations after the picker has switched all live workspace stores.

use std::collections::BTreeMap;
use std::path::Path;

use moon_core::config::presets::sections::chart_tabs::TabKind;
use moon_core::config::presets::{Preset, PresetId, PresetMode, mode_default, parse_local_preset};
use moon_core::config::{ChartBucket, ChartLabelsCfg, WorkspaceMode};
use moon_core::feed::FeedMsg;
use moon_core::market::CandleViewCfg;
use serde_json::{Value, json};

use super::terminal::{self, Terminal};
use crate::chart_tabs::TabStep;
use crate::chrome::lite::{LiteControl, LiteView};
use crate::persistence::chart_persist::ChartTabSpec;
use crate::shell::Shell;
use crate::shell::presets::{factory, sections, topology};
use crate::test_support::fixtures;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const SIZES: [[u32; 2]; 3] = [[1094, 606], [1600, 900], [2560, 1440]];
const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../moon-core/src/config/presets/fixtures/v1"
);
const EXPECTED: &str = "switch.expected.json";
const MANUAL: [&str; 8] = [
    "style_moonbot",
    "arbitrage",
    "scalping",
    "user_tabs",
    "user_controls",
    "user_sides",
    "user_columns",
    "user_full",
];
const AUTO: [&str; 3] = ["full_auto", "user_auto", "user_full_auto"];

/// The v1 Manual fixture counted the selected tab of its closed left dock as an edit.
/// Only these leaves changed semantics. The recorded dock itself stays exact on every leg.
const TAB_ONLY: [&str; 6] = [
    "user_full 1094x606 first journal edited",
    "user_full 1094x606 back journal edited",
    "user_full 1600x900 first journal edited",
    "user_full 1600x900 back journal edited",
    "user_full 2560x1440 first journal edited",
    "user_full 2560x1440 back journal edited",
];

/// Built-ins still come from the embedded catalogue when the Shell resolves the target.
fn fixture(name: &str) -> Preset {
    let path = Path::new(ROOT).join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).expect("v1 preset");
    parse_local_preset(&text).expect("valid definition")
}

/// Non-default settings make unintended writes to tabs absent from a preset visible.
fn spec(num: u32, tf_min: u32) -> ChartTabSpec {
    let mut tab = ChartTabSpec::new(GROUP.into(), num, ChartBucket::Shared);
    let mut labels = ChartLabelsCfg::default();
    labels.rows[0].name = format!("UNIT_{num:02}");
    tab.chart_labels = Some(labels);
    tab.candle_view = Some(CandleViewCfg {
        tf_min,
        ..Default::default()
    });
    tab.orderbook_enabled = Some(false);
    tab.show_zone = Some(false);
    tab
}

/// Main is seeded by the group, Custom by charts.json and Add 7 by an unexpired detect.
/// Keep Add selected so its runtime-only coin remains observable even under a parked strip.
fn start(size: [u32; 2]) -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
    backend.update(&mut cx, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        b.auto_dock_automatic_persistence_allowed = true;
        b.config.charts_split_by_core = false;
        let mut custom = spec(9, 60);
        custom.custom_coins = Some(vec![(2, "XGAMMAUSDT".into())]);
        custom.custom_label = Some("UNIT_09".into());
        b.chart_specs = vec![spec(0, 15), spec(7, 5), custom];
        *b.session.store_mut() = fixtures::core_store(2, 1, 0, 0, 0);
    });
    let focus = Some((1, "XALPHAUSDT".into()));
    let mut t = Terminal::open(cx, backend, GROUP, size.map(|n| n as f32), focus);
    // ChartTabs snapshots the current detect revision when the window opens.
    t.backend.update(&mut t.cx, |b, cx| {
        let store = fixtures::core_store(1, 1, 0, 0, 1);
        let core = store.core(1).expect("detect source");
        let mut row = (**core.detects.front().expect("detect")).clone();
        row.market = "XBETAUSDT".into();
        row.add_to_chart = 7;
        row.keep_in_chart_secs = 0;
        b.session
            .store_mut()
            .core_mut(1)
            .expect("first core")
            .apply(FeedMsg::Detects(vec![row]));
        cx.notify();
    });
    t.settle();
    let window = t.window.into();
    t.backend.update(&mut t.cx, |_, cx| {
        cx.emit(TabStep {
            host: "ChartTabs".into(),
            window,
            forward: true,
        });
    });
    t.settle();
    t.backend.read_with(&t.cx, |b, cx| {
        let tabs = b.preset_charts[GROUP].upgrade().expect("ChartTabs");
        assert_eq!(
            tabs.read(cx).preset_kinds(cx),
            [TabKind::Main, TabKind::Add, TabKind::Custom]
        );
        assert_eq!(b.main_chart_target_ref(GROUP), Some((1, "XBETAUSDT")));
    });
    t
}

/// Both windows must already be in Auto before the measured shared switch.
fn auto(t: &mut Terminal, size: [u32; 2], target: &PresetId) {
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
        b.presets.group_mut(PEER);
        b.layout
            .workspace_mode_by_group
            .insert(PEER.into(), WorkspaceMode::AutoTrading);
    });
    t.settle();
    let peer = if size == SIZES[0] { SIZES[2] } else { SIZES[0] };
    t.open_peer(PEER, peer.map(|n| n as f32));
    let ready = mode_default(PresetMode::Auto);
    // A pick of the already selected preset is refused. Exercise the ready preset
    // itself from the initial Auto workspace before it has any remembered edits.
    if target != &ready {
        t.choose(&ready);
    }
    t.act(|shell, _, cx| {
        let strip = sections::chart_tabs::strip(&shell.backend, GROUP, cx).expect("strip");
        strip.update(cx, |tabs, cx| {
            let mut view = tabs.preset_view(cx);
            let main = view.main.as_mut().expect("Main");
            main.chart_labels.rows[0].name = "UNIT_00".into();
            main.candle_view.tf_min = 15;
            main.orderbook_enabled = Some(false);
            main.show_zone = Some(false);
            view.add_to = None;
            tabs.apply_preset_view(&view, cx);
        });
    });
}

/// Keep shares at their original precision. Only measured pixels are rounded.
fn round_pixels(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(round_pixels),
        Value::Object(map) => {
            for (key, v) in map {
                if key != "fraction" {
                    round_pixels(v);
                }
            }
        }
        Value::Number(n) if n.is_f64() => {
            *value = json!((n.as_f64().expect("pixel") * 100.).round() / 100.);
        }
        _ => {}
    }
}

/// A parked panel is still owned by the window, even if the topology omits it.
fn dock(shell: &Shell, cx: &gpui::App) -> Value {
    let extent = shell.dock_extent.get();
    let mut hidden: Vec<_> = shell
        .preset_hidden
        .iter()
        .map(|p| p.panel_name(cx).to_string())
        .collect();
    hidden.sort();
    let mut suspended: Vec<_> = shell
        .classic_only_panels
        .iter()
        .map(|p| p.panel_name(cx).to_string())
        .collect();
    suspended.sort();
    let mut observed = json!({
        "extent": [f32::from(extent.width), f32::from(extent.height)],
        "tree": topology::raw_pixels(&shell.dock.read(cx).dump(cx)),
        "parked": hidden,
        "suspended": suspended,
    });
    round_pixels(&mut observed);
    observed
}

/// Walk the one recorded tab group independently and require exact equality everywhere else.
fn assert_tab_only(mut definition: Value, captured: &Value) {
    let left = definition.pointer_mut("/left/0").expect("left side");
    assert_eq!(left.get("kind"), Some(&json!("tabs")));
    assert_eq!(left.get("panels"), Some(&json!(["News", "Alerts"])));
    let chosen = left.get_mut("active").expect("selected tab");
    assert_eq!(*chosen, "Alerts");
    *chosen = json!("News");
    assert_eq!(&definition, captured);
}

/// Match the picker's disposable capture and projection before comparing with the definition.
fn journal(
    shell: &mut Shell,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Shell>,
    tab_only: Option<&Preset>,
) -> Value {
    let snapshot = shell.preset_snapshot(window, cx).expect("live snapshot");
    let mut state = shell.backend.read(cx).presets.clone();
    let mode = shell.applied_workspace_mode.into();
    let id = state.active(GROUP, mode);
    let auto = mode == PresetMode::Auto;
    let key = if auto { "auto_dock" } else { "manual_dock" };
    let extent = shell.dock_extent.get();
    let host = [extent.width.into(), extent.height.into()];
    let detached = shell.preset_detached(cx);
    let project = |value: &mut Value| topology::effective(value, host, &detached, auto);
    state.remember(GROUP, &id, snapshot);
    let memory = if auto {
        &mut state.auto_memory
    } else {
        &mut state.group_mut(GROUP).memory
    };
    if let Some(value) = memory.get_mut(&id).and_then(|s| s.get_mut(key)) {
        project(value);
    }
    if let Some(target) = tab_only {
        assert_eq!(mode, PresetMode::Manual);
        assert_eq!(id, target.id);
        let mut base = target.sections.get(key).expect("defined dock").clone();
        project(&mut base);
        let captured = memory
            .get(&id)
            .and_then(|s| s.get(key))
            .expect("captured dock");
        assert_tab_only(base, captured);
    }
    let edited = state.edited_with(
        GROUP,
        &id,
        |id| factory(mode, id),
        |name, value| {
            if name == key {
                project(value);
            }
        },
    );
    json!({
        "manual": state.active(GROUP, PresetMode::Manual),
        "auto": state.active(GROUP, PresetMode::Auto),
        "edited": edited,
    })
}

/// Compare the public target for visible charts and the retained selection for hidden strips.
fn observe(t: &mut Terminal, tab_only: Option<&Preset>) -> Value {
    let peer = t.peer.as_ref().map(|(shell, _)| shell.clone());
    t.with_shell(|shell, window, cx| {
        let selection = journal(shell, window, cx, tab_only);
        let b = shell.backend.read(cx);
        let strip = b.preset_charts[GROUP].upgrade().expect("live strip");
        let tabs = strip.read(cx);
        let (_, retained) = b.preset_charts[GROUP].live().next().expect("live strip");
        let active = if retained.visible && !b.preset_charts[GROUP].legacy_hidden {
            b.main_chart_target_ref(GROUP)
                .map(|(core, market)| (core, market.to_owned()))
        } else {
            match &retained.tab {
                Some(tab) => tab.keys.clone().market(),
                None => retained.target.clone(),
            }
        };
        let mut specs: Vec<_> = b.chart_specs.iter().filter(|s| s.group == GROUP).collect();
        specs.sort_by_key(|s| (s.num, s.bucket()));
        let lite = LiteView::for_group(&b.layout, GROUP);
        let hidden: Vec<_> = LiteControl::ALL
            .into_iter()
            .filter(|control| !lite.shows(*control))
            .map(LiteControl::key)
            .collect();
        let style = b.preset_books.get(GROUP).and_then(|e| e.upgrade());
        let auto = peer.as_ref().map(|other| {
            let other = other.read(cx);
            assert_eq!(other.applied_workspace_mode, WorkspaceMode::AutoTrading);
            let mut shared = json!(b.auto_dock_topology.as_ref().expect("shared topology"));
            round_pixels(&mut shared);
            json!({
                "rail_width": b.auto_workspace_rail_width(),
                "shared": shared,
                "peer": dock(other, cx),
            })
        });
        json!({
            "dock": dock(shell, cx),
            "specs": specs,
            "strip": {
                "kinds": tabs.preset_kinds(cx),
                "view": tabs.preset_view(cx),
                "main": b.main_open_markets(GROUP),
                "active": active,
            },
            "columns": sections::columns::saved(&b.layout, GROUP, b.dock_states.get(GROUP)),
            "lite": {
                "hidden": hidden,
                "size_buttons": lite.size_buttons(),
                "sell_buttons": lite.sell_buttons(),
                "silence": b.layout.lite_silence_by_group.get(GROUP),
            },
            "detects": b.detects_view.group(GROUP),
            "exchange_books": style.as_ref().and_then(|s| *s.read(cx)),
            "journal": selection,
            "auto": auto,
        })
    })
}

/// Custom's delayed order-book suspension holds its stack until the five-second timer fires.
/// Drain it after observing the last frame, before GPUI checks the app for leaked handles.
fn finish(t: Terminal) {
    t.cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    t.cx.run_until_parked();
}

/// A ready preset needs a different destination for the away leg of its round trip.
fn trip(name: &str, size: [u32; 2]) -> Value {
    let target = fixture(name);
    let mut t = start(size);
    let mut away = mode_default(target.mode);
    t.backend.update(&mut t.cx, |b, _| {
        if target.id == away {
            away = match target.mode {
                PresetMode::Manual => PresetId::builtin("scalping"),
                PresetMode::Auto => {
                    let other = fixture("user_auto");
                    let id = other.id.clone();
                    b.presets.users.push(other);
                    id
                }
            };
        }
        if target.id.0.starts_with("user.") {
            b.presets.users.push(target.clone());
        } else {
            assert_eq!(
                crate::presets::builtin::find(target.mode, &target.id),
                Some(&target)
            );
        }
    });
    if target.mode == PresetMode::Auto {
        auto(&mut t, size, &target.id);
    }
    let measure = |t: &mut Terminal, step: &str| {
        let [w, h] = size;
        let path = format!("{name} {w}x{h} {step} journal edited");
        observe(t, TAB_ONLY.contains(&path.as_str()).then_some(&target))
    };
    t.choose(&target.id);
    let first = measure(&mut t, "first");
    t.choose(&away);
    let away = measure(&mut t, "away");
    t.choose(&target.id);
    let back = measure(&mut t, "back");
    finish(t);
    json!({"first": first, "away": away, "back": back})
}

/// Record each size in a fresh app so a remembered edit cannot seed the next size.
fn measurements(name: &str) -> Value {
    let mut sizes = serde_json::Map::new();
    for [w, h] in SIZES {
        sizes.insert(format!("{w}x{h}"), trip(name, [w, h]));
    }
    let bytes = serde_json::to_vec(&sizes).expect("observations");
    serde_json::from_slice(&bytes).expect("JSON precision")
}

/// Visit steps explicitly so first-use ids never depend on the JSON map's iteration order.
fn map_sections(name: &str, sizes: &mut Value, mut map: impl FnMut(&str, &str, &Value) -> Value) {
    for [w, h] in SIZES {
        let size = format!("{w}x{h}");
        let steps = sizes
            .get_mut(&size)
            .unwrap_or_else(|| panic!("missing {name} {size}"));
        for step in ["first", "away", "back"] {
            let path = format!("{name} {size} {step}");
            let frame = steps
                .get_mut(step)
                .and_then(Value::as_object_mut)
                .unwrap_or_else(|| panic!("missing {path}"));
            for (key, value) in frame {
                *value = map(&path, key, value);
            }
        }
    }
}

/// Expand references before comparison so a mismatch still identifies the original leaf.
#[derive(serde::Deserialize)]
struct Golden {
    sections: BTreeMap<String, Value>,
    cases: BTreeMap<String, Value>,
}

impl Golden {
    /// Resolve only the requested workspace and keep a missing id distinct from a null value.
    fn resolve(&mut self, name: &str) -> Value {
        let mut sizes = self
            .cases
            .remove(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        map_sections(name, &mut sizes, |path, key, reference| {
            reference
                .as_str()
                .and_then(|id| self.sections.get(id))
                .unwrap_or_else(|| panic!("{path} {key}: invalid reference {reference}"))
                .clone()
        });
        sizes
    }
}

/// Report the first changed leaf instead of printing the whole profile on failure.
fn compare(path: &str, actual: &Value, expected: &Value) {
    if TAB_ONLY.contains(&path) {
        assert_eq!(expected, &json!(true), "{path} recorded");
        assert_eq!(actual, &json!(false), "{path} current");
        return;
    }
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => {
            for (key, value) in a {
                let next = format!("{path} {key}");
                let saved = e.get(key).unwrap_or_else(|| panic!("missing {next}"));
                compare(&next, value, saved);
            }
            for key in e.keys() {
                assert!(a.contains_key(key), "{path} lost {key}");
            }
        }
        (Value::Array(a), Value::Array(e)) => {
            assert_eq!(a.len(), e.len(), "{path} length");
            for (i, (v, saved)) in a.iter().zip(e).enumerate() {
                compare(&format!("{path}[{i}]"), v, saved);
            }
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}

/// Keep each mode in its own profile so the two window suites can run concurrently.
fn compare_cases(test: &str, cases: &'static [&'static str]) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let bytes = std::fs::read(Path::new(ROOT).join(EXPECTED)).expect("switch golden");
            let mut golden: Golden = serde_json::from_slice(&bytes).expect("golden JSON");
            assert_eq!(golden.cases.len(), MANUAL.len() + AUTO.len());
            for &name in cases {
                let expected = golden.resolve(name);
                compare(name, &measurements(name), &expected);
            }
        });
    });
}

/// Changing a glue or the switch plan must not alter a saved Classic workspace.
#[test]
fn manual_switch_and_return() {
    compare_cases(
        concat!(module_path!(), "::manual_switch_and_return"),
        &MANUAL,
    );
}

/// A shared switch must still fit the same topology to both Auto windows.
#[test]
fn auto_switch_and_return() {
    compare_cases(concat!(module_path!(), "::auto_switch_and_return"), &AUTO);
}

/// Indent the index only. Each step and each distinct section stays on one line.
fn lines(value: &Value, levels: usize, indent: usize) -> String {
    if levels == 0 {
        return value.to_string();
    }
    let pad = "  ".repeat(indent);
    let entries = value
        .as_object()
        .expect("index")
        .iter()
        .map(|(key, item)| {
            let child = lines(item, levels - 1, indent + 1);
            format!("{pad}  {}: {child}", json!(key))
        })
        .collect::<Vec<_>>()
        .join(",\n");
    format!("{{\n{entries}\n{pad}}}")
}

/// Assign a one-based id on first use within a section, then sort the dictionary by id.
fn record() -> String {
    let mut variants = BTreeMap::<String, Vec<Value>>::new();
    let mut cases = serde_json::Map::new();
    for name in MANUAL.into_iter().chain(AUTO) {
        let mut sizes = measurements(name);
        map_sections(name, &mut sizes, |_, key, value| {
            let values = variants.entry(key.into()).or_default();
            let number = match values.iter().position(|v| v == value) {
                Some(index) => index + 1,
                None => {
                    values.push(value.clone());
                    values.len()
                }
            };
            Value::String(format!("{key}-{number}"))
        });
        cases.insert(name.into(), sizes);
    }
    let mut sections = BTreeMap::new();
    for (key, values) in variants {
        for (index, value) in values.into_iter().enumerate() {
            sections.insert(format!("{key}-{}", index + 1), value);
        }
    }
    let sections = lines(&json!(sections), 1, 1);
    let cases = lines(&Value::Object(cases), 3, 1);
    format!("{{\n  \"sections\": {sections},\n  \"cases\": {cases}\n}}\n")
}

/// Re-record only after reviewing the compatibility change for all v1 files.
#[test]
#[ignore = "writes the frozen v1 switch observations"]
fn write_v1_switch_goldens() {
    terminal::ignored(concat!(module_path!(), "::write_v1_switch_goldens"), || {
        let _locale = crate::test_locale::force("en");
        std::fs::write(Path::new(ROOT).join(EXPECTED), record()).expect("write switch golden");
    });
}
