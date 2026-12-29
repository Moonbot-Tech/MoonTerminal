//! Column projection for the flat Core Status table.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};
use moon_core::feed::{ConnStatus, CoreTimeOffsetStatus};
use moon_core::session::core_order::ExchangeSection;
use moon_core::session::{CoreStartupStatus, CoreSysStatus};
use moon_core::venue::CoreVenue;
use moon_ui::{
    MoonDataTable, MoonDataTableState, MoonDataTableWidthPolicy, MoonPalette, MoonRect, v_flex,
};

use super::super::columns_fit;
use super::super::layout_fixture::{self, LOCALES, WIDTHS};
use super::super::ordering::{self, FlatLine};
use super::super::same_line::same_line;
use super::super::uniform::UniformFact;
use super::{
    cell_text_for, default_column_width, flat_measure_host, projected_column_keys,
    visible_column_keys,
};
use crate::backend::core_warn::LatencySeverity;
use crate::design;
use crate::panels::core_status::model::{ApiKeyState, CoreStatusRow, ServerKey};

/// A timeout after a partial answer and a long sync are not silent sockets.
#[test]
fn report_silence_requires_no_incoming_packets_or_payload() {
    use super::{FailureClass, silence_ms};
    let response = |packets_received, bytes| FailureClass::NoResponse {
        packets_sent: 5,
        packets_received,
        bytes,
        elapsed_ms: 30_000,
    };
    assert_eq!(silence_ms(&response(0, 0)), Some(30_000));
    for class in [
        response(1, 0),
        response(0, 1),
        response(1, 2),
        FailureClass::Syncing {
            step: None,
            done: 1,
            total: 3,
            elapsed_ms: 30_000,
            stalled: false,
        },
        FailureClass::KeyUnparsable { empty: true },
        FailureClass::Endpoint { unresolved: true },
        FailureClass::LocalPort { attempts: 1 },
        FailureClass::Access {
            refused: true,
            message: None,
        },
        FailureClass::CoreUnidentified { message: None },
        FailureClass::Aborted,
        FailureClass::Undetermined {
            raw_stage: String::new(),
        },
    ] {
        assert_eq!(silence_ms(&class), None, "{class:?}");
    }
}

/// Dropping a uniform column, and putting it back when nothing is uniform, is the whole
/// job of the extra argument. A later edit that ignores the list leaves a repeated value
/// in the table; one that drops columns when the list is empty hides a column the user
/// can still tell apart.
#[test]
fn visible_column_keys_drops_uniform_keys_and_keeps_them_when_none_are_uniform() {
    let hidden = HashSet::new();
    let kept = visible_column_keys(&hidden, &[]);
    assert!(kept.contains(&"cpus"), "an empty uniform list keeps cpus");
    assert!(
        kept.contains(&"version"),
        "an empty uniform list keeps version"
    );
    assert!(kept.contains(&"ping"), "an empty uniform list keeps ping");

    let dropped = visible_column_keys(&hidden, &["cpus", "version"]);
    assert!(
        !dropped.contains(&"cpus"),
        "cpus leaves while it is uniform"
    );
    assert!(
        !dropped.contains(&"version"),
        "version leaves while it is uniform"
    );
    assert!(
        dropped.contains(&"ping"),
        "a column that is not uniform stays"
    );
    assert_eq!(
        dropped.len(),
        kept.len() - 2,
        "only the named uniform keys leave"
    );
}

/// Both undiagnosed states carry a stable public reason, even before a localized view exists.
#[test]
fn report_reason_distinguishes_restart_from_an_outage() {
    let mut row = sample_row(ConnStatus::Disconnected);
    assert_eq!(super::fault_key(&row, None), "core_run.status_offline");
    row.restarting = true;
    assert_eq!(super::fault_key(&row, None), "core_status.restart.status");
    row.restarting = false;
    row.status = ConnStatus::Connecting;
    assert_eq!(super::fault_key(&row, None), "status.connecting");
}

/// A checked API column is drawn whatever the fleet reports: every key perpetual, no core
/// answered, every core on the same dated key, no quota anywhere. Unchecking it in the Columns
/// menu is the one way to take it off. Breaks when a data rule or the same-for-all line hides
/// a checked API column again — the "checked but never shown" report this replaced.
#[test]
fn checked_api_columns_stay_in_the_table() {
    let fleet = |key: ApiKeyState| -> Vec<CoreStatusRow> {
        (1..=3)
            .map(|id| {
                let mut row = sample_row(ConnStatus::Ready);
                row.id = id;
                row.api_key = key;
                row.api_quota = None;
                row
            })
            .collect()
    };
    let shown = HashSet::new();
    for key in [
        ApiKeyState::Perpetual,
        ApiKeyState::Unknown,
        ApiKeyState::Days(30),
    ] {
        let rows = fleet(key);
        let facts = super::super::uniform::uniform_columns(&rows);
        let uniform: Vec<&str> = facts.iter().map(|fact| fact.key).collect();
        let keys = visible_column_keys(&shown, &uniform);
        for column in ["api_key", "api_quota"] {
            assert!(keys.contains(&column), "{column} for a fleet of {key:?}");
        }
    }
    let unchecked: HashSet<String> = ["api_key".to_string()].into_iter().collect();
    let keys = visible_column_keys(&unchecked, &[]);
    assert!(!keys.contains(&"api_key") && keys.contains(&"api_quota"));
}

/// Offline and failed cores show an em dash for every numeric column. A ready core shows the
/// figure. The dash is not the ASCII marker a missing sample uses, so the two cannot be confused.
/// The clock column's never-measured marker is already that em dash, so this fixture measures an
/// offset. An unmeasured clock and an offline clock still read the same.
///
/// Breaks when a dropped core keeps painting its last CPU or ping.
#[test]
fn cell_text_for_dashes_numeric_keys_when_the_core_is_offline() {
    let live = sample_row(ConnStatus::Ready);
    let down = sample_row(ConnStatus::Failed("down".to_string()));
    let numeric = [
        "ping",
        "ping_exch",
        "cpu_proc",
        "cpu_sys",
        "mem_used",
        "free_phys",
        "cpus",
        "startup",
        "tz_off",
    ];
    for key in numeric {
        assert_eq!(cell_text_for(&down, key), "—", "{key} of a failed core");
        assert_ne!(
            cell_text_for(&live, key),
            "—",
            "{key} of a ready core is a real figure"
        );
    }
    assert_eq!(cell_text_for(&live, "cpu_proc"), "7%");
    assert_eq!(cell_text_for(&live, "cpu_sys"), "11%");
    assert_eq!(cell_text_for(&live, "cpus"), "4");
    assert_eq!(cell_text_for(&live, "api_quota"), "50");
    assert_eq!(cell_text_for(&live, "tz_off"), "UTC+02:00");
}

/// A reconnect can still report its startup step, but the last process load and ping are stale.
#[test]
fn a_connecting_core_has_no_live_health_readings() {
    let _locale = crate::test_locale::force("en");
    let connecting = sample_row(ConnStatus::Connecting);
    assert_eq!(cell_text_for(&connecting, "cpu_proc"), "—");
    assert_eq!(cell_text_for(&connecting, "ping"), "—");
    assert_eq!(cell_text_for(&connecting, "api_quota"), "50");
}

/// A fixed name budget leaves numeric padding while cutting the only differing digits.
#[gpui::test]
fn core_name_uses_numeric_slack_before_truncating(cx: &mut gpui::TestAppContext) {
    layout_fixture::install_light(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        for length in [25, 36] {
            let rows = ["12", "32"].map(|suffix| {
                let mut row = sample_row(ConnStatus::Ready);
                row.name = format!("CORE_{}{suffix}", "X".repeat(length - 7));
                row
            });
            let (floors, needed) = cx.update(|app| {
                let name = design::ui_text_width(app, &rows[0].name, 10.5, 400.0, true);
                (super::content_floors(&rows, app), name + 20.0 + 16.0)
            });
            let keys = [
                "core",
                "cpu_proc",
                "cpu_sys",
                "mem_used",
                "free_phys",
                "ping",
            ];
            let state = MoonDataTableState::new();
            let columns = cx.update(|app| super::filled_columns(&keys, &state, &floors, app));
            assert!(columns[0].width >= needed, "{length} chars need {needed}");
            assert!(columns[1..].iter().all(|c| c.width >= c.min_width));
            if needed > default_column_width("core") {
                assert!(
                    columns[1..]
                        .iter()
                        .any(|c| c.width < default_column_width(&c.key))
                );
            }
            assert_eq!(columns[0].min_width, super::CORE_MIN);
            let mut saved = MoonDataTableState::new();
            saved.set_column_width("core", 144.0);
            let restored = cx.update(|app| super::filled_columns(&keys, &saved, &floors, app));
            assert_eq!(saved.column_widths["core"], 144.0);
            assert_eq!(restored[1].width, default_column_width("cpu_proc"));
            cx.update(|app| {
                for col in &columns[1..] {
                    let title = design::ui_text_width(app, &col.title, 9.5, 400.0, true) + 18.0;
                    assert!(col.width + 0.5 >= title.min(default_column_width(&col.key)));
                }
                let mut compact = rows[0].clone();
                compact.sys.extreme_memory_mode = Some(true);
                let marked = super::content_floors(&[compact], app);
                assert!(marked["core"] > floors["core"] + 30.0);
            });
        }
    }
}

/// An offline reason must still leave the distinguishing digits in the minimum name cell.
#[gpui::test]
fn core_name_survives_a_problem_reason(cx: &mut gpui::TestAppContext) {
    use std::cell::RefCell;
    for (width, length) in [(120.0, 25), (120.0, 36), (360.0, 36)] {
        for suffix in ["12", "32"] {
            let layout = Rc::new(RefCell::new(gpui::TextLayout::default()));
            let painted = layout.clone();
            crate::controls::trigger_fit::probe::at_width(
                cx,
                width,
                move |_, app| {
                    let mut row = sample_row(ConnStatus::Disconnected);
                    row.name = format!("CORE_{}{suffix}", "X".repeat(length - 7));
                    let text = gpui::StyledText::new(row.name.clone());
                    painted.replace(text.layout().clone());
                    div()
                        .w_full()
                        .h(px(26.0))
                        .pl(px(12.0))
                        .pr(px(8.0))
                        .text_size(px(design::font_value(app, super::CELL_FONT)))
                        .child(super::name_cell(
                            &row,
                            text,
                            None,
                            &[],
                            true,
                            MoonPalette::active(app),
                            app,
                        ))
                        .into_any_element()
                },
                |frame| {
                    let shown = layout.borrow().text();
                    assert!(
                        shown.starts_with('C') && shown.ends_with(suffix),
                        "{} {shown}",
                        frame.at
                    );
                    frame.assert_inside("cs-core-reason-1", "cs-core-cell-1");
                },
            );
        }
    }
}

/// Columns shrink before any of them leaves: a width below the declared sum but above the sum
/// of the columns' minimums keeps every column. Below the minimums the drop tiers go in order;
/// ping and the name stay. Width 0 has not been measured and removes nothing.
///
/// Breaks when the drop is decided on declared or dragged widths again (a window a little
/// narrower than the saved layout then hides a whole tier instead of narrowing the columns),
/// when the render helper drops the name, or when it strips columns before the canvas has a
/// width.
#[test]
fn projected_column_keys_shrink_before_they_drop() {
    let hidden = HashSet::new();
    let floors = HashMap::new();
    let wide = projected_column_keys(&hidden, &[], 100_000.0, &floors);
    let unmeasured = projected_column_keys(&hidden, &[], 0.0, &floors);
    assert_eq!(unmeasured, wide);

    let minimum = |key: &str| super::column_minimum(key, &floors);
    let declared: f32 = wide.iter().map(|key| default_column_width(key)).sum();
    let sum: f32 = wide.iter().map(|key| minimum(key)).sum();
    assert!(
        sum < declared - 100.0,
        "minimums {sum} vs declared {declared}"
    );
    let shrunk = projected_column_keys(&hidden, &[], sum + 1.0, &floors);
    assert_eq!(
        shrunk, wide,
        "between the minimums and the declared widths nothing drops"
    );

    let tier0: f32 = ["cpu_sys", "startup"].into_iter().map(minimum).sum();
    let tier1: f32 = ["free_phys", "ping_exch"].into_iter().map(minimum).sum();
    let available = sum - tier0 - tier1 + 1.0;
    let narrow = projected_column_keys(&hidden, &[], available, &floors);
    let expected: Vec<&str> = wide
        .iter()
        .copied()
        .filter(|key| !matches!(*key, "cpu_sys" | "startup" | "free_phys" | "ping_exch"))
        .collect();
    assert_eq!(narrow, expected);
    for kept in ["ping", "core"] {
        assert!(narrow.contains(&kept), "{kept} never drops");
    }
}

/// Quiet row with known telemetry. The connection is the only field the caller changes.
fn sample_row(status: ConnStatus) -> CoreStatusRow {
    // Startup cells translate; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    CoreStatusRow {
        fault: None,
        mode_suggestion: None,
        id: 1,
        name: "Core 1".to_string(),
        status,
        sys: CoreSysStatus {
            process_cpu_percent: Some(7),
            system_cpu_percent: Some(11),
            used_memory_mb: Some(40),
            free_physical_memory_mb: Some(800),
            round_trip_ms: Some(12),
            order_api_latency_ms: Some(20),
            logical_cpu_count: Some(4),
            ..CoreSysStatus::default()
        },
        endpoint: None,
        ping_warn: false,
        ping_sev: LatencySeverity::Normal,
        exch_sev: LatencySeverity::Normal,
        api_key: ApiKeyState::Unknown,
        api_warn: false,
        api_notice: false,
        api_quota: Some(50),
        api_quota_warn: false,
        startup: CoreStartupStatus::default(),
        time_offset: CoreTimeOffsetStatus {
            offset_secs: Some(7_200),
            ..CoreTimeOffsetStatus::default()
        },
        server_version: None,
        server_version_suffix: None,
        version_behind: None,
        update: None,
        restarting: false,
        link_lost: false,
        moon_streamer: Default::default(),
    }
}

/// Production flat cells inside `MoonDataTable`, plus the same-for-all line.
struct ProductionProbe {
    /// Fixture rows. One ready core carries a five-digit ping.
    rows: Vec<CoreStatusRow>,
    /// Column ids after the drop for this width.
    keys: Vec<&'static str>,
    /// Content floors the descriptors take their `min_width` from.
    floors: HashMap<String, f32>,
    /// Dock width. Also the table's Fit viewport.
    width: f32,
    /// Shared facts. Each one is shorter than the narrow dock; the set is not.
    facts: Vec<UniformFact>,
}

impl Render for ProductionProbe {
    /// Paint production row cells. A missing backend leaves the update button off.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = MoonPalette::active(cx);
        let keys = self.keys.clone();
        let rows = self.rows.clone();
        let names: HashMap<ServerKey, String> = HashMap::new();
        let columns =
            super::filled_columns(&self.keys, &MoonDataTableState::new(), &self.floors, cx);
        let width = self.width;
        let table = MoonDataTable::new("cs-flat-layout", rows.len(), move |index, _, app| {
            super::core_status_row(&rows[index], &keys, &names, None, false, palette, app)
        })
        .bounds(MoonRect::new(0.0, 0.0, width, 360.0))
        .columns(columns)
        .width_policy(MoonDataTableWidthPolicy::Fit);
        let line = same_line(&self.facts, cx).expect("facts");
        v_flex()
            .size_full()
            .min_w(px(0.0))
            .debug_selector(|| "cs-flat-probe".into())
            .child(
                div()
                    .debug_selector(|| "cs-same-host".into())
                    .w_full()
                    .min_w(px(0.0))
                    .child(line),
            )
            .child(
                div()
                    .debug_selector(|| "cs-flat-host".into())
                    .w(px(width))
                    .h(px(360.0))
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(table),
            )
    }
}

/// The measuring host must stay at the dock width when its child is wider than that dock.
struct MeasureProbe {
    /// Width of the child, deliberately past the tier boundary.
    content_w: f32,
}

impl Render for MeasureProbe {
    /// Paint the production measure host around a child wider than the window.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content_w = self.content_w;
        flat_measure_host(
            div()
                .w(px(content_w))
                .h(px(40.0))
                .debug_selector(|| "cs-flat-content".into()),
            |_, _| {},
        )
    }
}

/// Columns still on screen at this dock width, in display order.
///
/// 1640 fits every declared column. 1100 is narrower than the declared sum but wider than the
/// columns' minimums, so every column stays and the table shrinks them; 720 is below even the
/// minimums. The lists are written out: a helper that walked the tiers again would stay green
/// after the order changed.
fn expected_keys(width: f32) -> &'static [&'static str] {
    if width >= 1_100.0 {
        &[
            "core",
            "server",
            "version",
            "ping",
            "ping_exch",
            "cpu_proc",
            "cpu_sys",
            "cpus",
            "mem_used",
            "free_phys",
            "api_key",
            "api_quota",
            "startup",
            "tz_off",
        ]
    } else {
        // All three tiers are gone: the CPU minimum carries its bar and the build column does
        // not shrink below its declared width, so even process memory and the server name do
        // not fit at their minimums here.
        &[
            "core",
            "version",
            "ping",
            "cpu_proc",
            "cpus",
            "api_key",
            "api_quota",
            "tz_off",
        ]
    }
}

fn shared_facts() -> Vec<UniformFact> {
    vec![
        UniformFact {
            key: "tz_off",
            text: "+02:00".to_string(),
            tip: None,
        },
        UniformFact {
            key: "cpus",
            text: "8".to_string(),
            tip: None,
        },
        UniformFact {
            key: "version",
            text: "7.71".to_string(),
            tip: None,
        },
    ]
}

/// Dropped columns follow the tier order, figures stay inside their columns, and the same-for-all
/// line wraps instead of clipping. A second measure of a too-wide child does not restore a tier.
#[gpui::test]
fn flat_columns_and_same_line_stay_inside_every_locale(cx: &mut gpui::TestAppContext) {
    layout_fixture::install_dark(cx);
    let mut rows = layout_fixture::cores();
    rows.iter_mut()
        .find(|row| row.id == 2)
        .expect("ready core")
        .sys
        .round_trip_ms = Some(12_345);
    let hidden = HashSet::new();
    let empty_floors = HashMap::new();
    let wide = projected_column_keys(&hidden, &[], 100_000.0, &empty_floors);
    let mut line_h: HashMap<(&str, i32), f32> = HashMap::new();

    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        for width in WIDTHS {
            let floors = cx.update(|app| super::content_floors(&rows, app));
            let keys = projected_column_keys(&hidden, &[], width, &floors);
            if !(1_000.0..1_640.0).contains(&width) {
                assert_eq!(keys, expected_keys(width), "{code} @ {width}");
            } else {
                // 1100 sits at the edge of the first tier: its startup cells carry each
                // language's own words, so a long translation (Turkish) gives up that cheapest
                // tier while a short one keeps every column. Nothing beyond it may go.
                let gone: Vec<&str> = expected_keys(width)
                    .iter()
                    .copied()
                    .filter(|key| !keys.contains(key))
                    .collect();
                assert!(
                    gone.iter()
                        .all(|key| columns_fit::DROP_TIERS[0].contains(key)),
                    "{code} @ {width}: only the first tier may drop, gone {gone:?}"
                );
            }
            let ping_text = cell_text_for(
                rows.iter().find(|row| row.id == 2).expect("ready core"),
                "ping",
            );
            let mut visual = layout_fixture::open(cx, width, 420.0, {
                let keys = keys.clone();
                let rows = rows.clone();
                let floors = floors.clone();
                let facts = shared_facts();
                move |_, _| ProductionProbe {
                    rows,
                    keys,
                    floors,
                    width,
                    facts,
                }
            });
            layout_fixture::draw(&mut visual);
            let at = format!("{code} @ {width}");
            let host = visual.debug_bounds("cs-flat-host").expect("column host");
            let probe = visual.debug_bounds("cs-flat-probe").expect("probe");
            assert!(
                layout_fixture::inside(host, probe),
                "column host left the probe at {at}"
            );
            let ping = visual.debug_bounds("cs-ping-2").expect("ping cell");
            let measured =
                visual.update(|_, app| design::ui_text_width(app, &ping_text, 10.5, 400.0, true));
            assert!(
                layout_fixture::inside(ping, host)
                    && layout_fixture::width_of(ping) + 0.5 >= measured,
                "ping clipped at {at}: measured {measured}, cell {ping:?}, host {host:?}"
            );
            let line = visual.debug_bounds("cs-same").expect("same line");
            let line_host = visual.debug_bounds("cs-same-host").expect("same host");
            assert!(
                layout_fixture::inside(line, line_host),
                "same line left its host at {at}: {line:?} / {line_host:?}"
            );
            let title = visual.debug_bounds("cs-same-title").expect("same title");
            assert!(
                layout_fixture::inside(title, line),
                "same-line title clipped at {at}"
            );
            for fact in shared_facts() {
                let bounds = visual
                    .debug_bounds(layout_fixture::leak_selector(format!(
                        "cs-same-{}",
                        fact.key
                    )))
                    .unwrap_or_else(|| panic!("fact {} at {at}", fact.key));
                let measured =
                    visual.update(|_, app| design::mono_caption_text_width(app, &fact.text, 400.0));
                assert!(
                    layout_fixture::inside(bounds, line)
                        && layout_fixture::width_of(bounds) + 0.5 >= measured,
                    "fact {} clipped at {at}: measured {measured}, box {bounds:?}",
                    fact.key
                );
            }
            line_h.insert((code, width as i32), layout_fixture::height_of(line));
        }
    }

    // Caption text fits the three facts on one line at 720. A 260-wide host is narrower than
    // that line in every locale, so the row has to wrap instead of clipping a fact.
    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        let floors = cx.update(|app| super::content_floors(&rows, app));
        let keys = projected_column_keys(&hidden, &[], 260.0, &floors);
        let mut visual = layout_fixture::open(cx, 260.0, 420.0, {
            let rows = rows.clone();
            let floors = floors.clone();
            let facts = shared_facts();
            move |_, _| ProductionProbe {
                rows,
                keys,
                floors,
                width: 260.0,
                facts,
            }
        });
        layout_fixture::draw(&mut visual);
        let line = visual.debug_bounds("cs-same").expect("same line");
        let line_host = visual.debug_bounds("cs-same-host").expect("same host");
        assert!(
            layout_fixture::inside(line, line_host),
            "{code}: same line left its host at 260px: {line:?} / {line_host:?}"
        );
        for fact in shared_facts() {
            let bounds = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-same-{}",
                    fact.key
                )))
                .unwrap_or_else(|| panic!("fact {} at 260 {code}", fact.key));
            assert!(
                layout_fixture::inside(bounds, line),
                "{code}: fact {} clipped at 260px: {bounds:?} / {line:?}",
                fact.key
            );
        }
        let wrapped = layout_fixture::height_of(line);
        let wide_h = line_h[&(code, 1640)];
        assert!(
            wrapped > wide_h + 2.0,
            "{code}: the same-for-all line did not wrap at 260px ({wrapped} vs {wide_h})"
        );
    }

    let _locale = crate::test_locale::force("en");
    let shown0: f32 = wide.iter().copied().map(default_column_width).sum();
    let tier0: f32 = ["cpu_sys", "startup"]
        .into_iter()
        .map(default_column_width)
        .sum();
    let boundary = shown0 - tier0 + 8.0;
    let measured: Vec<(&str, f32)> = wide
        .iter()
        .copied()
        .map(|key| (key, default_column_width(key)))
        .collect();
    assert!(shown0 > boundary + 0.5, "level 0 must not fit");
    assert!(
        shown0 - tier0 <= boundary + 0.5,
        "level 1 must fit just across the boundary"
    );
    let mut visual = layout_fixture::open(cx, boundary, 120.0, move |_, _| MeasureProbe {
        content_w: shown0,
    });
    layout_fixture::draw(&mut visual);
    let host = visual
        .debug_bounds("cs-flat-measure")
        .expect("measure host");
    let content = visual.debug_bounds("cs-flat-content").expect("wide child");
    let host_w = layout_fixture::width_of(host);
    assert!(
        layout_fixture::width_of(content) > host_w + 20.0,
        "the child must be wider than the host or the cap is untested: content {} host {host_w}",
        layout_fixture::width_of(content)
    );
    assert!(
        (host_w - boundary).abs() < 2.0,
        "measure host grew toward the child: host {host_w}, dock {boundary}"
    );
    let level = columns_fit::drop_level(&measured, host_w);
    assert_eq!(level, 1, "boundary width must sit on drop level 1");
    layout_fixture::draw(&mut visual);
    let again = visual.debug_bounds("cs-flat-measure").expect("second pass");
    let again_w = layout_fixture::width_of(again);
    assert!(
        (again_w - host_w).abs() <= 0.5,
        "second layout pass changed the host width from {host_w} to {again_w}"
    );
    assert_eq!(
        columns_fit::drop_level(&measured, again_w),
        level,
        "drop level oscillated on the second pass"
    );
}

/// Width a vertical scrollbar may take off the right edge of the dock slot.
const SCROLLBAR_SLACK: f32 = 16.0;

/// Core count of the dock-shaped fixture: enough rows that the list must scroll in a 420 px dock.
const DOCK_CORES: u64 = 44;

/// `DOCK_CORES` healthy cores split across two exchanges, laid out by the production
/// [`ordering::flat_lines`] so both exchange headings are real lines.
fn dock_fixture() -> (Vec<CoreStatusRow>, Vec<FlatLine>) {
    let rows: Vec<CoreStatusRow> = (1..=DOCK_CORES)
        .map(|id| {
            let mut row = sample_row(ConnStatus::Ready);
            row.id = id;
            row.name = format!("CORE-{id:02}");
            // The first core of each exchange is dropped, so a red dot and an inline reason are
            // on screen whichever exchange heads the list.
            if id <= 2 {
                row.status = ConnStatus::Disconnected;
            }
            row
        })
        .collect();
    let venues: HashMap<u64, CoreVenue> = rows
        .iter()
        .map(|row| {
            let code = if row.id % 2 == 0 { 2 } else { 13 };
            (row.id, CoreVenue::identify(code, "", None))
        })
        .collect();
    let lines = ordering::flat_lines(&rows, &venues);
    (rows, lines)
}

/// The Flat table mounted the way `render.rs` mounts it: a fixed strip, then the `flex_1`
/// content slot, then [`flat_measure_host`] around [`data_table_host`] around the table.
struct DockProbe {
    rows: Rc<Vec<CoreStatusRow>>,
    lines: Rc<Vec<FlatLine>>,
    keys: Vec<&'static str>,
    /// Table state carrying the persisted drags the probe restores.
    state: Entity<MoonDataTableState>,
    /// Content floors the descriptors take their minimums from; empty leaves the shared ones.
    floors: HashMap<String, f32>,
}

impl Render for DockProbe {
    /// Paint the production row and heading builders inside the production host chain.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let rows = self.rows.clone();
        let lines = self.lines.clone();
        let keys = self.keys.clone();
        let columns = super::filled_columns(&keys, self.state.read(cx), &self.floors, cx);
        let count = keys.len();
        let names: HashMap<ServerKey, String> = HashMap::new();
        let table = MoonDataTable::new(
            "cs-dock-table",
            lines.len(),
            move |ix, _, app| match &lines[ix] {
                FlatLine::Section(section) => {
                    super::section_row(section, false, false, count, p, app)
                }
                FlatLine::Core(row) => {
                    super::core_status_row(&rows[*row], &keys, &names, None, false, p, app)
                }
            },
        )
        .columns(columns)
        .state(&self.state)
        .style(design::table_style(p));
        v_flex()
            .size_full()
            // The panel root sets the mono face; headings inherit it.
            .font_family(design::mono())
            .child(div().w_full().h(px(56.0)).flex_none())
            .child(
                v_flex()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .debug_selector(|| "cs-dock-slot".into())
                    .child(flat_measure_host(
                        crate::panels::common::data_table_host(
                            "cs-dock-host",
                            false,
                            String::new(),
                            p,
                            cx,
                            table,
                        ),
                        |_, _| {},
                    )),
            )
    }
}

/// Table state as an older build left it: a drag on the status column that no longer exists.
fn legacy_state() -> MoonDataTableState {
    let mut state = MoonDataTableState::new();
    state.set_column_width("status", 130.0);
    state
}

/// Table state where the user has dragged every visible column narrow, below even 720 px.
fn dragged_state(keys: &[&str]) -> MoonDataTableState {
    let mut state = legacy_state();
    for key in keys {
        state.set_column_width(*key, 50.0);
    }
    state
}

/// The Flat view must lay its rows out with real height inside the dock's content slot.
///
/// The measuring host wrapped `data_table_host` in a block box, so the host's `flex_1` had no
/// flex parent to grow in and the table resolved to zero height: header, headings and rows
/// all vanished while the strip above still counted every core.
#[gpui::test]
fn flat_rows_have_height_inside_the_dock_slot(cx: &mut gpui::TestAppContext) {
    // Section captions translate, and the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    layout_fixture::install_dark(cx);
    let (rows, lines) = dock_fixture();
    let sections = lines
        .iter()
        .filter(|line| matches!(line, FlatLine::Section(_)))
        .count();
    assert_eq!(sections, 2, "fixture must span two exchanges");
    let rows = Rc::new(rows);
    let lines = Rc::new(lines);
    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        for (width, all_dragged) in WIDTHS
            .into_iter()
            .flat_map(|width| [(width, false), (width, true)])
        {
            // The columns production draws at this width: the drop runs before the table, so
            // the probe never asks the table to fit more than their minimums allow.
            let keys = projected_column_keys(&HashSet::new(), &[], width, &HashMap::new());
            let mut visual = layout_fixture::open(cx, width, 420.0, {
                let rows = rows.clone();
                let lines = lines.clone();
                let keys = keys.clone();
                move |_, cx| {
                    let state = if all_dragged {
                        dragged_state(&keys)
                    } else {
                        legacy_state()
                    };
                    DockProbe {
                        rows,
                        lines,
                        keys,
                        state: cx.new(|_| state),
                        floors: HashMap::new(),
                    }
                }
            });
            layout_fixture::draw(&mut visual);
            let at = format!("{code} @ {width}, all dragged {all_dragged}");
            let slot = visual.debug_bounds("cs-dock-slot").expect("content slot");
            assert!(
                layout_fixture::height_of(slot) > 100.0,
                "content slot collapsed at {at}: {slot:?}"
            );
            // Lines 0 and 1 are the first heading and its first core, both above the fold.
            let first_core = match &lines[1] {
                FlatLine::Core(index) => rows[*index].id,
                FlatLine::Section(_) => panic!("a heading must be followed by its members"),
            };
            let ping = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-ping-{first_core}"
                )))
                .unwrap_or_else(|| panic!("first core row was never laid out at {at}"));
            assert!(
                layout_fixture::height_of(ping) > 4.0 && layout_fixture::inside(ping, slot),
                "first core row has no height or left the slot at {at}: {ping:?} / {slot:?}"
            );
            // The first heading is on screen: its caption and its aggregate draw unclipped.
            let FlatLine::Section(section) = &lines[0] else {
                panic!("the first line must be a heading");
            };
            let key = match section.section {
                ExchangeSection::Venue(id) => format!("cs-section-{}-{}", id.code, id.dex),
                ExchangeSection::Unidentified => "cs-section-unknown".to_string(),
            };
            let banner = visual
                .debug_bounds(layout_fixture::leak_selector(key.clone()))
                .unwrap_or_else(|| panic!("heading was never laid out at {at}"));
            assert!(
                layout_fixture::height_of(banner) > 4.0 && layout_fixture::inside(banner, slot),
                "heading has no height or left the slot at {at}: {banner:?} / {slot:?}"
            );
            // The band is the banner's own fill, so the banner must span the row, not stop
            // where the columns end. A vertical scrollbar may take the slot's last pixels.
            assert!(
                layout_fixture::width_of(banner) + SCROLLBAR_SLACK
                    >= layout_fixture::width_of(slot),
                "heading band stops short of the row at {at}: {banner:?} / {slot:?}"
            );
            // The status is an 8 px dot, not a filled square, and it stays inside the slot.
            let dot = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-status-dot-{first_core}"
                )))
                .unwrap_or_else(|| panic!("status dot at {at}"));
            assert!(
                (layout_fixture::width_of(dot) - 8.0).abs() <= 0.5
                    && (layout_fixture::height_of(dot) - 8.0).abs() <= 0.5
                    && layout_fixture::inside(dot, slot),
                "status dot is not an 8 px disc inside the slot at {at}: {dot:?}"
            );
            // The columns reach the panel edge: the last cell plus its right padding ends where
            // the row does, dragged or not, because the last column fills.
            let last = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-tz-off-{first_core}"
                )))
                .unwrap_or_else(|| panic!("last cell at {at}"));
            let edge = f32::from(last.right()) + super::CELL_PAD_RIGHT;
            let band_edge = f32::from(banner.right());
            assert!(
                (edge - band_edge).abs() <= 2.0
                    && band_edge + SCROLLBAR_SLACK + 2.0 >= f32::from(slot.right()),
                "columns end at {edge}, band at {band_edge}, panel at {} ({at})",
                f32::from(slot.right())
            );
            // The dot sits right before the name, even with the old status column's width on file.
            let name = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-core-name-{first_core}"
                )))
                .unwrap_or_else(|| panic!("core name at {at}"));
            let gap = f32::from(name.origin.x) - f32::from(dot.right());
            assert!(
                (0.0..=12.0).contains(&gap),
                "dot-name gap is {gap} px at {at}: {dot:?} / {name:?}"
            );
            // The dropped core's reason follows its name, whole.
            let dropped = rows
                .iter()
                .find(|row| row.id == first_core)
                .expect("dropped core");
            let reason_text = super::problem_reason(dropped, None)
                .expect("a dropped core has a reason")
                .0;
            let reason = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-core-reason-{first_core}"
                )))
                .unwrap_or_else(|| panic!("reason text at {at}"));
            let reason_w =
                visual.update(|_, app| design::ui_caption_text_width(app, &reason_text, 400.0));
            // Whole at the name's declared width; at 720 px or dragged narrow it may ellipsize.
            assert!(
                (all_dragged
                    || width < 1_000.0
                    || layout_fixture::width_of(reason) + 0.5 >= reason_w)
                    && layout_fixture::inside(reason, slot),
                "reason text clipped at {at}: measured {reason_w}, box {reason:?}"
            );
            // The name cell clips its overflow, so the reason must end inside that cell.
            let name_cell = visual
                .debug_bounds(layout_fixture::leak_selector(format!(
                    "cs-core-cell-{first_core}"
                )))
                .unwrap_or_else(|| panic!("name cell at {at}"));
            assert!(
                layout_fixture::inside(reason, name_cell),
                "reason text crosses the name cell edge at {at}: {reason:?} / {name_cell:?}"
            );
            assert!(
                f32::from(reason.origin.x) > f32::from(dot.right()),
                "reason must sit after the dot and the name at {at}: {reason:?} / {dot:?}"
            );
            let summary = ordering::section_aggregate_text(&section.aggregate);
            for (suffix, text, weight) in [
                ("label", section.label.as_str(), 600.0),
                ("agg", summary.as_str(), 400.0),
            ] {
                let bounds = visual
                    .debug_bounds(layout_fixture::leak_selector(format!("{key}-{suffix}")))
                    .unwrap_or_else(|| panic!("heading {suffix} at {at}"));
                let measured =
                    visual.update(|_, app| design::mono_caption_text_width(app, text, weight));
                assert!(
                    layout_fixture::inside(bounds, banner)
                        && layout_fixture::width_of(bounds) + 0.5 >= measured,
                    "heading {suffix} clipped at {at}: measured {measured}, box {bounds:?}, banner {banner:?}"
                );
            }
        }
    }
}

/// A persisted layout narrower than the panel must still reach the panel's right edge.
///
/// Every column carries a saved drag. The last VISIBLE column in display order absorbs the
/// leftover, as in Orders, Problems and Warnings; every other column, the name included, keeps
/// its saved width. Mutations this catches: filling the name (or any column left of the edge),
/// filling the last SOURCE column after the user moved another one to the end, stretching a
/// column away from its saved width, and writing the rendered width back into the table state,
/// which would mark the saved layout dirty on every render.
#[gpui::test]
fn persisted_layout_last_column_absorbs_the_leftover(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    layout_fixture::install_dark(cx);
    let (rows, lines) = dock_fixture();
    let rows = Rc::new(rows);
    let lines = Rc::new(lines);
    let all_keys = visible_column_keys(&HashSet::new(), &[]);
    let first_core = match &lines[1] {
        FlatLine::Core(index) => rows[*index].id,
        FlatLine::Section(_) => panic!("a heading must be followed by its members"),
    };
    let without = |gone: &str| -> Vec<&'static str> {
        all_keys
            .iter()
            .copied()
            .filter(|key| *key != gone)
            .collect()
    };
    let mut core_last = without("core");
    core_last.push("core");
    let tz = format!("cs-tz-off-{first_core}");
    let startup = format!("cs-startup-{first_core}");
    let name = format!("cs-core-cell-{first_core}");
    // (case, visible keys, column order, (key, selector) of the edge cell that fills,
    // (key, selector) of a cell left of it that must keep its saved width)
    type Cell = (&'static str, String);
    let cases: [(&str, Vec<&'static str>, Vec<&'static str>, Cell, Cell); 4] = [
        (
            "source order",
            all_keys.clone(),
            Vec::new(),
            ("tz_off", tz.clone()),
            ("core", name.clone()),
        ),
        (
            "tz_off hidden",
            without("tz_off"),
            Vec::new(),
            ("startup", startup.clone()),
            ("core", name.clone()),
        ),
        (
            "core moved last",
            all_keys.clone(),
            core_last,
            ("core", name.clone()),
            ("tz_off", tz.clone()),
        ),
        (
            "core hidden",
            without("core"),
            Vec::new(),
            ("tz_off", tz),
            ("startup", startup),
        ),
    ];
    let width = WIDTHS[0];
    for code in LOCALES {
        let _locale = crate::test_locale::force(code);
        for (case, keys, order, (last_key, last_selector), (kept_key, kept_selector)) in &cases {
            // Saved widths at 60% of the defaults: well under the panel, like a layout saved
            // on a narrower monitor.
            let mut seeded = MoonDataTableState::new();
            for key in keys {
                seeded.set_column_width(*key, (default_column_width(key) * 0.6).round());
            }
            seeded.set_column_order(order.iter().map(|key| gpui::SharedString::from(*key)));
            let saved = seeded.column_widths.clone();
            let saved_order = seeded.column_order.clone();
            let state_slot: Rc<std::cell::RefCell<Option<Entity<MoonDataTableState>>>> =
                Rc::default();
            let mut visual = layout_fixture::open(cx, width, 420.0, {
                let rows = rows.clone();
                let lines = lines.clone();
                let keys = keys.clone();
                let state_slot = state_slot.clone();
                move |_, cx| {
                    let state = cx.new(|_| seeded);
                    *state_slot.borrow_mut() = Some(state.clone());
                    DockProbe {
                        rows,
                        lines,
                        keys,
                        state,
                        floors: HashMap::new(),
                    }
                }
            });
            layout_fixture::draw(&mut visual);
            let at = format!("{code}, {case} @ {width}");
            let slot = visual.debug_bounds("cs-dock-slot").expect("content slot");
            let last = visual
                .debug_bounds(layout_fixture::leak_selector(last_selector.clone()))
                .unwrap_or_else(|| panic!("last cell at {at}"));
            let edge = f32::from(last.right()) + super::CELL_PAD_RIGHT;
            let FlatLine::Section(section) = &lines[0] else {
                panic!("the first line must be a heading");
            };
            let banner_key = match section.section {
                ExchangeSection::Venue(id) => format!("cs-section-{}-{}", id.code, id.dex),
                ExchangeSection::Unidentified => "cs-section-unknown".to_string(),
            };
            let banner = visual
                .debug_bounds(layout_fixture::leak_selector(banner_key))
                .unwrap_or_else(|| panic!("heading at {at}"));
            let band_edge = f32::from(banner.right());
            assert!(
                (edge - band_edge).abs() <= 2.0
                    && band_edge + SCROLLBAR_SLACK + 2.0 >= f32::from(slot.right()),
                "last column ends at {edge}, band at {band_edge}, panel at {} ({at})",
                f32::from(slot.right())
            );
            let mut drawn = |selector: &String| {
                let cell = visual
                    .debug_bounds(layout_fixture::leak_selector(selector.clone()))
                    .unwrap_or_else(|| panic!("{selector} at {at}"));
                layout_fixture::width_of(cell) + super::CELL_PAD_LEFT + super::CELL_PAD_RIGHT
            };
            // The edge cell is the one that fills; a column left of it keeps its saved width.
            let kept = drawn(kept_selector);
            let saved_kept = saved[*kept_key];
            assert!(
                (kept - saved_kept).abs() <= 1.0,
                "{kept_key} drew {kept} px instead of its saved {saved_kept} at {at}"
            );
            let grown = drawn(last_selector);
            let saved_last = saved[*last_key];
            assert!(
                grown > saved_last + 2.0,
                "{last_key} drew {grown} px, not wider than its saved {saved_last} at {at}"
            );
            // Rendering wrote nothing back: the saved layout is not dirtied by a paint.
            let state = state_slot.borrow().clone().expect("probe state");
            visual.update(|_, app| {
                let now = state.read(app);
                assert_eq!(
                    now.column_widths, saved,
                    "widths changed by rendering at {at}"
                );
                assert_eq!(
                    now.column_order, saved_order,
                    "order changed by rendering at {at}"
                );
            });
        }
    }
}

/// A width change on one column moves only what lies RIGHT of its divider.
///
/// `MoonDataTable` sizes a dragged column as "cursor minus the column's left edge", so that left
/// edge must hold still while the drag changes the width. The ping column is narrowed and then
/// widened by 30 px: its left edge must not move and its right edge must move by exactly those
/// 30 px. Both edges are read off resize strips, which sit flush with a cell's right edge — the
/// titles are centred and move with the width on their own. Two layouts: every column carrying
/// a saved width — what `MoonDataTable` writes on the first drag of any column — and the same
/// with the filler's width removed by
/// [`super::strip_fill_width`], which is what the panel keeps. Breaks when a column LEFT of ping
/// fills the leftover (the first layout then fails): that column gives back or takes the 30 px
/// itself, ping's left edge slides the other way, and every pointer move in a real drag
/// compounds it — the "columns fly the wrong way" report this pins.
#[gpui::test]
fn a_width_change_moves_only_the_columns_right_of_the_divider(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    layout_fixture::install_dark(cx);
    let (rows, lines) = dock_fixture();
    let rows = Rc::new(rows);
    let lines = Rc::new(lines);
    let keys = visible_column_keys(&HashSet::new(), &[]);
    let dragged = "ping";
    let prev = keys[keys.iter().position(|key| *key == dragged).expect("ping") - 1];
    for strip in [false, true] {
        // Ping sits at its full default, so the 30 px narrowing stays above MoonDataTable's
        // 40 px column minimum; everything else at 60%, so the filler has leftover to give.
        let mut seeded = MoonDataTableState::new();
        for key in &keys {
            seeded.set_column_width(*key, (default_column_width(key) * 0.6).round());
        }
        seeded.set_column_width(dragged, default_column_width(dragged));
        if strip {
            let fill = super::fill_target(&keys, &seeded);
            assert!(super::strip_fill_width(&mut seeded.column_widths, fill));
        }
        let start = seeded.column_widths[dragged];
        let state_slot: Rc<std::cell::RefCell<Option<Entity<MoonDataTableState>>>> = Rc::default();
        let mut visual = layout_fixture::open(cx, WIDTHS[0], 420.0, {
            let state_slot = state_slot.clone();
            let rows = rows.clone();
            let lines = lines.clone();
            let keys = keys.clone();
            move |_, cx| {
                let state = cx.new(|_| seeded);
                *state_slot.borrow_mut() = Some(state.clone());
                DockProbe {
                    rows,
                    lines,
                    keys,
                    state,
                    floors: HashMap::new(),
                }
            }
        });
        let state = state_slot.borrow().clone().expect("probe state");
        let lefts = |visual: &mut gpui::VisualTestContext| -> (f32, f32) {
            layout_fixture::draw(visual);
            let mut right_edge = |key: &str| {
                let selector = layout_fixture::leak_selector(format!("cs-dock-table:resize:{key}"));
                f32::from(
                    visual
                        .debug_bounds(selector)
                        .unwrap_or_else(|| panic!("{key} resize strip"))
                        .right(),
                )
            };
            (right_edge(prev), right_edge(dragged))
        };
        let (left_before, right_before) = lefts(&mut visual);
        for delta in [-30.0_f32, 30.0] {
            visual.update(|_, app| {
                state.update(app, |state, cx| {
                    state.set_column_width(dragged, start + delta);
                    cx.notify();
                });
            });
            let (left_after, right_after) = lefts(&mut visual);
            assert!(
                (left_after - left_before).abs() <= 0.5,
                "strip={strip}: ping's left edge moved from {left_before} to {left_after} \
                 for {delta:+} px"
            );
            assert!(
                (right_after - right_before - delta).abs() <= 1.0,
                "strip={strip}: ping's right edge moved by {} instead of {delta:+} px",
                right_after - right_before
            );
        }
    }
}

/// The filler loses its saved width and its resize handle; nothing else does.
///
/// Breaks when the filler keeps a width (the first drag's leftover share would become its
/// minimum: one more pixel on a neighbour overflows the table and fit mode shrinks every
/// column, the ones left of the divider too), when the strip removes another column's width, or
/// when the filler gets a resize handle back.
#[gpui::test]
fn the_filler_keeps_no_width_and_no_resize_handle(cx: &mut gpui::TestAppContext) {
    // `filled_columns` translates the column titles; the first lookup must not run on the
    // 2 MiB test stack (nextest runs this test in a process of its own, with nothing warmed).
    crate::test_locale::warm();
    let keys = visible_column_keys(&HashSet::new(), &[]);
    let mut state = MoonDataTableState::new();
    for key in &keys {
        state.set_column_width(*key, 77.0);
    }
    let fill = super::fill_target(&keys, &state);
    assert_eq!(fill, Some("tz_off"), "the last column in source order");
    assert!(super::strip_fill_width(&mut state.column_widths, fill));
    assert!(!state.column_widths.contains_key("tz_off"));
    assert_eq!(state.column_widths.len(), keys.len() - 1);
    assert!(
        !super::strip_fill_width(&mut state.column_widths, fill),
        "a second pass has nothing to remove"
    );
    assert!(!super::strip_fill_width(&mut state.column_widths, None));

    let columns = cx.update(|app| super::filled_columns(&keys, &state, &HashMap::new(), app));
    for column in &columns {
        let is_fill = column.key.as_ref() == "tz_off";
        assert_eq!(column.fill, is_fill, "{} fill", column.key);
        assert_eq!(column.resizable, !is_fill, "{} resize handle", column.key);
    }
}

/// A saved layout wider than the window narrows its columns instead of hiding a tier.
///
/// The widths are a real reported layout: eleven columns dragged once, summing to about 1270 px
/// before the two API columns and startup join them, in a window about 1190 px wide. Every
/// column must stay, none may be narrower than its own minimum (so no figure is cut), and the
/// last one must end inside the window. Breaks when the drop is decided on the saved widths
/// again — the second tier (free RAM, exchange ping) then leaves at this width — or when the
/// table shrinks a column below the figure it shows.
#[gpui::test]
fn a_saved_layout_wider_than_the_window_shrinks_instead_of_hiding(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    layout_fixture::install_dark(cx);
    let (rows, lines) = dock_fixture();
    let floors = cx.update(|app| super::content_floors(&rows, app));
    let width = 1_190.0;
    let all = visible_column_keys(&HashSet::new(), &[]);
    let keys = projected_column_keys(&HashSet::new(), &[], width, &floors);
    assert_eq!(keys, all, "every column fits at its minimum in {width} px");

    let saved = [
        ("core", 203.3),
        ("server", 113.9),
        ("version", 132.7),
        ("ping", 87.5),
        ("ping_exch", 99.8),
        ("cpu_proc", 124.2),
        ("cpu_sys", 124.2),
        ("cpus", 82.8),
        ("mem_used", 103.5),
        ("free_phys", 113.9),
        ("api_key", 86.6),
    ];
    let mut seeded = MoonDataTableState::new();
    for (key, saved_width) in saved {
        seeded.set_column_width(key, saved_width);
    }
    let rows = Rc::new(rows);
    let lines = Rc::new(lines);
    let mut visual = layout_fixture::open(cx, width, 420.0, {
        let keys = keys.clone();
        let floors = floors.clone();
        move |_, cx| DockProbe {
            rows,
            lines,
            keys,
            state: cx.new(|_| seeded),
            floors,
        }
    });
    layout_fixture::draw(&mut visual);
    let slot = visual.debug_bounds("cs-dock-slot").expect("content slot");
    let mut left = f32::from(slot.left());
    // Every column but the filler (the last one) has a resize strip flush with its right edge.
    for key in &keys[..keys.len() - 1] {
        let strip = visual
            .debug_bounds(layout_fixture::leak_selector(format!(
                "cs-dock-table:resize:{key}"
            )))
            .unwrap_or_else(|| panic!("{key} resize strip"));
        let right = f32::from(strip.right());
        let drawn = right - left;
        let minimum = super::column_minimum(key, &floors);
        assert!(
            drawn + 1.0 >= minimum,
            "{key} drawn {drawn} px, under its minimum {minimum}"
        );
        assert!(
            right <= f32::from(slot.right()) + 0.5,
            "{key} ends at {right}, past the window edge {}",
            f32::from(slot.right())
        );
        left = right;
    }
    let last = keys[keys.len() - 1];
    let room = f32::from(slot.right()) - left;
    assert!(
        room + SCROLLBAR_SLACK + 1.0 >= super::column_minimum(last, &floors),
        "{last} has {room} px left, under its minimum"
    );
}

/// Render the same controlled card at the bottom of a short viewport with overflowing facts.
struct FaultHost(Rc<std::cell::Cell<usize>>);

impl Render for FaultHost {
    /// Count activations without opening a collector or contacting a core.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let calls = self.0.clone();
        let facts = [crate::conn_diag::FaultFact {
            label: rust_i18n::t!("core_status.fault.f.reason").to_string(),
            value: "UNIT_01 ".repeat(200),
        }];
        div()
            .size_full()
            .flex()
            .items_end()
            .child(super::FaultCard {
                uid: 1,
                trigger: div()
                    .id("test-reason")
                    .tab_stop(true)
                    .w(px(100.))
                    .h(px(26.)),
                body: super::fault_body(
                    1,
                    "UNIT_01".into(),
                    rust_i18n::t!("core_status.fault.short.no_response").to_string(),
                    MoonPalette::active(cx).red_text,
                    &facts,
                    cx,
                )
                .into_any_element(),
                report: Box::new(move |_, _| calls.set(calls.get() + 1)),
            })
    }
}

/// Closing on mouse-down removes the target before mouse-up can issue a single report.
#[gpui::test]
fn keyboard_fault_card_survives_a_held_click(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("es");
    cx.update(moon_ui::init);
    for key in ["enter", "space"] {
        let calls = Rc::new(std::cell::Cell::new(0));
        let handle = cx.open_window(gpui::size(px(547.), px(303.)), |_, _| {
            FaultHost(calls.clone())
        });
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
        let draw = |v: &mut gpui::VisualTestContext| {
            v.update(|w, app| {
                let _ = w.draw(app);
            })
        };
        draw(&mut visual);
        visual.update(|w, app| w.focus_next(app));
        draw(&mut visual);
        visual.simulate_keystrokes(key);
        draw(&mut visual);
        draw(&mut visual);
        let popup = visual
            .debug_bounds("core-status-fault-1:popup")
            .expect("open card");
        assert_eq!(popup.size.width, px(430.));
        let action = visual.debug_bounds("fault-report-action").expect("action");
        assert!(
            action.top() >= px(0.) && action.bottom() <= px(303.) && action.right() <= px(547.)
        );
        assert_eq!(action.size.height, px(28.));
        assert!(action.left() - popup.left() <= px(10.));
        let target = gpui::point(action.left() + px(16.), action.center().y);
        visual.simulate_mouse_down(target, gpui::MouseButton::Left, gpui::Modifiers::none());
        draw(&mut visual);
        assert_eq!(calls.get(), 0);
        assert!(visual.debug_bounds("fault-report-action").is_some());
        visual.simulate_mouse_up(target, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(calls.get(), 1);
        visual.update(|w, _| w.remove_window());
    }
}
