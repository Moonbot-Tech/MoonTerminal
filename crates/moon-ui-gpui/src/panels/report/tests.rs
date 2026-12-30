// Explicit imports avoid pulling the parent's `gpui::*`, whose `test` shadows the built-in
// attribute and recursively expands `#[test]`.
use super::controls::selected_auto_core_name;
use super::export::{Format, run as run_export};
use super::state::{ReportFilterSet, applied_filters};
use super::{
    Period, ReportKind, ReportPeriodBucket, ReportScope, SideFilter, apply_period_from_prefs,
    next_prefs_for_period_pick, period_basis_caption_key, period_basis_for,
    period_bucket_for_scope, row_scope_for, side_id, strategy_name_mask_enabled,
};
use crate::workspace::{RetainedCoreScope, resolve_group_scope};
use moon_core::config::{WorkspaceMode, paths};
use moon_core::db::{OffsetSegment, ReportAxis, ReportFilter, RowScope, report_recovery};
use rusqlite::Connection;
use std::path::PathBuf;

impl super::ReportPanel {
    /// Simulate a live archived selection before the editor attempts to store it.
    pub(crate) fn pick_archive_for_editor(&mut self, count: usize) {
        self.sel_cores = (1..=count as u64).collect();
    }

    /// Read the visibility set even when the fixture has no report rows.
    pub(crate) fn painted_keys(&self) -> Vec<&str> {
        self.visible.iter().map(String::as_str).collect()
    }

    /// Change two live controls without setting any block overrides.
    pub(crate) fn pick_for_editor(&mut self) {
        self.sel_cores = [2].into();
        self.show_comment = false;
    }
}

thread_local! {
    /// Count actual timer completions, including a detached timer firing after its owner died.
    static TIMER_WAKES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Observe the executor wake before it tries to upgrade its weak panel handle.
pub(super) fn record_timer_wake() {
    TIMER_WAKES.set(TIMER_WAKES.get() + 1);
}

impl super::ReportPanel {
    /// Inspect publication and timer ownership without starting a query or touching the database.
    pub(crate) fn preview_publication(&self) -> (usize, bool) {
        let data = match &self.data {
            super::LoadState::Ready(data) => data,
            super::LoadState::Failed(e) => panic!("report read failed: {e}"),
            _ => panic!("report did not finish its read"),
        };
        (data.rows.len(), self.preview_timer.is_some())
    }

    /// The count remains readable after the last strong view is dropped.
    pub(crate) fn timer_wakes() -> usize {
        TIMER_WAKES.get()
    }
}

/// Exercise the same transitions that publish a new selection, a first visit and a reset.
#[test]
fn live5_autopilot_keeps_the_open_positions_choice_until_reset() {
    use moon_core::config::WindowLayout;
    use moon_core::config::presets::{MINE_AUTO, PresetId, PresetMode, PresetState, Sections};
    let mut layout = WindowLayout::default();
    let dock = super::filters_ctx_id(false);
    layout
        .report_filters
        .entry(dock.clone())
        .or_default()
        .show_open = Some(false);
    let id = PresetId::builtin("full_auto");
    let mode = PresetMode::Auto;
    let factory = |id: &PresetId| {
        crate::presets::builtin::find(mode, id)
            .map(|preset| preset.sections.clone())
            .unwrap_or_default()
    };
    let mut state = PresetState::default();
    let before = state.clone();
    state.switch_plan("A", mode, &id, Sections::new(), factory);
    let apply = super::ReportPanel::apply_preset_filters;
    assert!(apply(&mut layout, &before, &mut state, None));
    let key = super::AUTOPILOT_FILTERS;
    assert_eq!(layout.report_filters[key].show_open, Some(true));
    layout.report_filters.get_mut(key).expect("Auto").show_open = Some(false);
    // Leaving for another preset and coming back is not a reset, nor is a first application.
    let before = state.clone();
    state.switch_plan("A", mode, &MINE_AUTO.into(), Sections::new(), factory);
    assert!(!apply(&mut layout, &before, &mut state, None));
    let before = state.clone();
    state.switch_plan("A", mode, &id, Sections::new(), factory);
    assert!(apply(&mut layout, &before, &mut state, None));
    assert_eq!(layout.report_filters[key].show_open, Some(false));
    state.pending_auto_apply = true;
    let before = state.clone();
    state.pending_auto_apply = false;
    assert!(apply(&mut layout, &before, &mut state, None));
    assert_eq!(layout.report_filters[key].show_open, Some(false));
    let before = state.clone();
    state.reset("A", &PresetId::builtin("arbitrage"), |_| Sections::new());
    assert!(!apply(&mut layout, &before, &mut state, None));
    assert_eq!(layout.report_filters[key].show_open, Some(false));
    assert!(!state.is_edited("A", &id, factory));
    let before = state.clone();
    state.reset("A", &id, factory);
    assert!(apply(&mut layout, &before, &mut state, None));
    assert_eq!(layout.report_filters[key].show_open, Some(true));
    assert_eq!(layout.report_filters[&dock].show_open, Some(false));
    let before = state.clone();
    let undo_open = state
        .undo
        .as_ref()
        .expect("reset snapshot")
        .autopilot_show_open;
    state
        .undo_reset(state.reset_generation)
        .expect("undo reset");
    assert!(apply(&mut layout, &before, &mut state, undo_open));
    assert_eq!(layout.report_filters[key].show_open, Some(false));
    state.pending_auto_apply = true;
    let before = state.clone();
    state.pending_auto_apply = false;
    layout.report_filters.clear();
    assert!(apply(&mut layout, &before, &mut state, None));
    assert_eq!(layout.report_filters[key].show_open, Some(true));
}

/// UTC Unix seconds of a UTC civil time.
fn utc_secs(year: i16, month: i8, day: i8, hour: i8, minute: i8, second: i8) -> i64 {
    jiff::tz::Offset::UTC
        .to_timestamp(jiff::civil::date(year, month, day).at(hour, minute, second, 0))
        .expect("valid UTC instant")
        .as_second()
}

/// Published report page with a cold/revision control and an instrumented virtual table.
struct BenchReportPage {
    cols: std::rc::Rc<Vec<String>>,
    pages: [std::rc::Rc<Vec<Vec<rusqlite::types::Value>>>; 2],
    width_rows: [Vec<std::sync::Arc<super::widths::RowIdentity>>; 2],
    command: std::rc::Rc<std::cell::Cell<Option<(usize, bool)>>>,
    visited: std::rc::Rc<std::cell::Cell<usize>>,
    scroll: moon_ui::MoonVirtualListScrollHandle,
    active: usize,
    widths: super::widths::NaturalWidthsCache,
    axis: ReportAxis,
}

impl gpui::Render for BenchReportPage {
    /// Publish row identities, measure natural widths and lay out the real virtual table.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        use moon_ui::{
            MoonDataCell, MoonDataRow, MoonDataTable, MoonDataTableWidthPolicy, MoonPalette,
        };

        let cores = vec![1; 500];
        if let Some((next, cold)) = self.command.take() {
            self.active = next;
            if cold {
                self.widths = Default::default();
            }
            let identities = self.width_rows[next].clone();
            assert_eq!(identities.len(), 500);
            self.widths.publish(identities, false);
        }
        let p = MoonPalette::active(cx);
        let rows = self.pages[self.active].clone();
        let cols = self.cols.clone();
        let axis = self.axis.clone();
        let visible: Vec<_> = (0..cols.len()).collect();
        self.widths.refresh(
            &cols,
            &rows,
            &cores,
            &visible,
            p,
            &axis,
            &jiff::tz::TimeZone::UTC,
            cx,
        );
        let columns = super::columns::report_columns(&cols, &visible, &self.widths.widths);
        assert_eq!(columns.len(), cols.len());
        assert_eq!(rows.len(), 500);
        let visited = self.visited.clone();
        let table = MoonDataTable::new("bench-report", rows.len(), move |ix, _, _| {
            visited.set(visited.get().max(ix + 1));
            let row = &rows[ix];
            let quote = super::columns::row_quote(&cols, row);
            MoonDataRow::new(cols.iter().zip(row).map(|(col, value)| {
                let (text, color) =
                    super::columns::cell(col, value, quote, p, &axis, 1, &jiff::tz::TimeZone::UTC);
                MoonDataCell::text(text)
                    .text_color(color.unwrap_or_else(|| super::columns::cell_color(col, p)))
            }))
        })
        .columns(columns)
        .track_scroll(&self.scroll)
        .width_policy(MoonDataTableWidthPolicy::Preserve)
        .style(crate::design::table_style(p));
        moon_ui::v_flex().size_full().child(table)
    }
}

/// Prepare two pages that differ by just one published row.
fn bench_report_page() -> BenchReportPage {
    use crate::test_support::fixtures;
    use rusqlite::types::Value;
    use std::rc::Rc;

    let cols = [
        "coin",
        "core_name",
        "comment",
        "profitpct",
        "profitbtc",
        "buydate",
        "closedate",
        "spentbtc",
        "sellreason",
        "strategyid",
    ]
    .map(str::to_string)
    .to_vec();
    let rows: Vec<_> = fixtures::deals(500)
        .into_iter()
        .rev()
        .map(|deal| {
            vec![
                Value::Text(deal.coin),
                Value::Text(deal.core_name),
                Value::Text(format!("UNIT_01 synthetic trade {}", deal.report_uid)),
                Value::Real(deal.profit.unwrap()),
                Value::Real(deal.fact_pnl),
                Value::Integer(deal.buy_ms / 1000),
                Value::Integer(deal.close_ms / 1000),
                Value::Real(deal.spent),
                Value::Text(deal.sell_reason),
                Value::Integer(deal.strategy_id),
            ]
        })
        .collect();
    let mut changed = rows.clone();
    changed[7][2] = Value::Text("UNIT_02 updated synthetic trade".into());
    // The Report reader prepares row identities before handing a page to the UI.
    let cores = vec![1; rows.len()];
    let width_rows = [&rows, &changed].map(|rows| super::widths::row_identities(rows, &cores));
    BenchReportPage {
        cols: Rc::new(cols),
        pages: [Rc::new(rows), Rc::new(changed)],
        width_rows,
        command: Rc::new(std::cell::Cell::new(Some((0, true)))),
        visited: Rc::new(std::cell::Cell::new(0)),
        scroll: moon_ui::MoonVirtualListScrollHandle::new(),
        active: 0,
        widths: Default::default(),
        axis: ReportAxis::from_measured(Default::default(), jiff::tz::TimeZone::UTC),
    }
}

/// Measure cold and one-row changed Report page publication through the next draw.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_report_first_page_500() {
    use crate::test_support::{bench, fixtures};
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let probe = bench_report_page();
        let command = probe.command.clone();
        let visited = probe.visited.clone();
        let window = app.open_window(
            gpui::size(gpui::px(1280.0), gpui::px(630.0)),
            move |_, _| probe,
        );
        let mut visual = gpui::VisualTestContext::from_window(window.into(), &app);
        let mut draw = |next, cold| {
            command.set(Some((next, cold)));
            visited.set(0);
            visual.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
            assert!(visited.get() > 0 && visited.get() < 500);
        };
        bench::measure("report_first_page_500_cold_publication_draw", 24, || {
            draw(0, true)
        });
        let mut next = 1;
        bench::measure(
            "report_first_page_500_changed_row_publication_draw",
            24,
            || {
                draw(next, false);
                next = 1 - next;
            },
        );
    });
}

/// Measure a warm Report table draw after stepping by the initial viewport range.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_report_scroll_step() {
    use crate::test_support::{bench, fixtures};
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let probe = bench_report_page();
        let scroll = probe.scroll.clone();
        let visited = probe.visited.clone();
        let window = app.open_window(
            gpui::size(gpui::px(1280.0), gpui::px(630.0)),
            move |_, _| probe,
        );
        let mut visual = gpui::VisualTestContext::from_window(window.into(), &app);
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let step = visited.get();
        assert!((2..100).contains(&step));
        let mut target = step;
        bench::measure("report_scroll_step_500_warm_viewport_draw", 24, || {
            visited.set(0);
            scroll.scroll_to_item_strict(target, gpui::ScrollStrategy::Top);
            visual.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
            assert!((target + 1..target + 2 * step).contains(&visited.get()));
            target = step - target;
        });
    });
}

/// Allocate one process-unique data root outside the working tree.
fn export_fixture_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "moonterminal-report-export-core-uid-{}",
        std::process::id()
    ))
}

/// `panels/report/export.rs::run` must carry the ReportTable parallel core id into `field_text`:
/// resolving through the display schema makes this nonzero core look like core zero and exports
/// the uncorrected replicated timestamp. Treating `last_update_at` as replicated instead would
/// also shift the terminal-written freshness stamp by the core's offset.
/// Hold the shared locale/data-dir guard before installing the fixture root so concurrent
/// failure-copy tests cannot capture a different folder from the one their rendered text names.
#[test]
fn csv_export_uses_parallel_core_uid_without_correcting_terminal_utc_stamps() {
    let _locale = crate::test_locale::force("en");
    const CORE_UID: u64 = 77;
    const CORE_CLOCK_SECONDS: i64 = 1_700_000_000;
    let root = export_fixture_root();
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("remove stale CSV export fixture");
    }
    std::fs::create_dir_all(&root).expect("create CSV export fixture root");
    assert!(
        paths::set_data_dir_override(root.clone()),
        "this test binary must install its isolated data root before resolving report paths"
    );

    // `db_dir`'s migration runs once, on the first data root it sees. Create the
    // directory this override's own path names so a previous latch cannot make the open fail.
    let reports_path = paths::reports_db_path();
    std::fs::create_dir_all(
        reports_path
            .parent()
            .expect("reports database path has a parent"),
    )
    .expect("create the reports database directory");
    let reports = Connection::open(&reports_path).expect("open reports fixture");
    reports
        .execute_batch(&format!(
            "CREATE TABLE app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE core_time_offset (
                 core_uid INTEGER NOT NULL, from_utc INTEGER NOT NULL, offset_secs INTEGER NOT NULL
             );
             CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL, closedate INTEGER, last_update_at INTEGER NOT NULL
             );
             INSERT INTO orders_rep VALUES ({CORE_UID}, {CORE_CLOCK_SECONDS}, {CORE_CLOCK_SECONDS});"
        ))
        .expect("seed one report row with a non-display core id");
    drop(reports);
    let _permit = report_recovery::prepare().expect("authorize the isolated reports fixture");

    let axis = ReportAxis::from_measured(
        std::collections::HashMap::from([(
            CORE_UID,
            vec![OffsetSegment {
                from_utc: 0,
                offset_secs: 14_400,
            }],
        )]),
        jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
    );
    let path = root.join("export.csv");
    assert_eq!(
        run_export(
            &path,
            Format::Csv,
            &["closedate".to_string(), "last_update_at".to_string()],
            &ReportFilter::default(),
            "closedate",
            false,
            &axis,
            &jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
        )
        .expect("export the report row"),
        1
    );

    let rendered = std::fs::read_to_string(&path).expect("the CSV fixture must be readable");
    assert_eq!(
        rendered,
        "\u{FEFF}closedate;last_update_at\r\n2023-11-14 10:13:20;2023-11-14 14:13\r\n"
    );
}

/// `mod.rs::row_scope_for` -- replacing its `closed_only || !show_open` guard with `&&`, dropping
/// the `!`, or swapping its branch arms makes the Report table, totals, and CSV include active
/// positions when a host or user explicitly excluded them, or defer a verdict the host/user
/// predicates had already settled instead of handing it down to `db::append_row_scope`.
///
/// `row_scope_for` no longer resolves the period question at all -- that decision moved to
/// `db::report_read::append_row_scope`, which resolves it per offset group. This test therefore
/// pins only the PRECEDENCE this function still owns: a host's `closed_only` wins outright, then
/// the user's `show_open` switch, and only when neither excluded active positions does the
/// function hand down the still-undecided intent.
#[test]
fn row_scope_precedence_excludes_active_positions_before_deferring_to_the_period() {
    assert_eq!(
        row_scope_for(true, true),
        RowScope::Closed,
        "a host-owned closed-only scope must win even when the user's switch admits open rows"
    );
    assert_eq!(
        row_scope_for(true, false),
        RowScope::Closed,
        "a host-owned closed-only scope must win regardless of the user's switch"
    );
    assert_eq!(
        row_scope_for(false, false),
        RowScope::Closed,
        "turning off active positions must win when the host has not already excluded them"
    );
    assert_eq!(
        row_scope_for(false, true),
        RowScope::ClosedAndOpenIfCurrent,
        "with neither exclusion set, the period question must be deferred to per-offset resolution"
    );
}

/// `controls::selected_auto_core_name` must prefer the live group-session name over historical
/// report metadata, while retaining that metadata as the offline fallback.
///
/// Plausible breakage: searching the DB-derived list first. A renamed core then keeps the old name
/// in Auto Report; accepting an empty live label also hides a usable historical fallback; and a
/// newly connected core with no report rows renders no server name at all.
#[test]
fn auto_core_label_prefers_live_name_and_keeps_history_as_fallback() {
    let live = vec![(7, "LIVE\nCORE".to_string())];
    let reports = vec![
        (7, "STALE CORE".to_string()),
        (8, "OFFLINE CORE".to_string()),
    ];

    assert_eq!(
        selected_auto_core_name(7, &live, &reports).as_deref(),
        Some("LIVE ¶ CORE")
    );
    assert_eq!(
        selected_auto_core_name(8, &live, &reports).as_deref(),
        Some("OFFLINE CORE")
    );
    assert_eq!(
        selected_auto_core_name(8, &[(8, " \n ".to_string())], &reports).as_deref(),
        Some("OFFLINE CORE"),
        "an empty live label must not suppress the historical fallback"
    );
    assert_eq!(selected_auto_core_name(9, &live, &reports), None);
}

/// Return one brace-delimited function or method body, including its signature.
///
/// Local mirror of `tests/theme_contract/support.rs::braced_body` — that helper lives in a
/// separate integration-test binary this crate's unit tests cannot import (`moon-ui-gpui` has no
/// `[lib]` target).
fn braced_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("expected to find `{signature}` in the source"));
    let open = source[start..]
        .find('{')
        .map(|offset| start + offset)
        .unwrap_or_else(|| panic!("expected `{signature}` to have a body"));
    let mut depth = 0usize;
    for (offset, byte) in source.as_bytes()[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[start..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("expected `{signature}` to have a matching closing brace");
}

/// Strip `//` line comments before a source-slicing assertion runs, so prose that merely NAMES a
/// call under discussion cannot satisfy an assertion whose actual code was deleted or moved.
///
/// Local mirror of `shell/workspace/tests.rs::code_only`, for the same reason as [`braced_body`].
fn code_only(body: &str) -> String {
    body.lines()
        .map(|line| match line.find("//") {
            Some(at) => &line[..at],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replacing `report::Period::range_at`'s existing-day step with forward-clamping `day_start`
/// makes Apia Yesterday empty on December 31 instead of selecting December 29.
#[test]
fn yesterday_uses_the_previous_existing_day_across_a_dateline_skip() {
    let now = utc_secs(2011, 12, 30, 12, 0, 0);

    assert_eq!(
        Period::Yesterday.range_at(now, &jiff::tz::TimeZone::get("Pacific/Apia").unwrap()),
        (Some(1_325_152_800), Some(1_325_239_199))
    );
}

/// A coin click consumes the event, so the table cannot select the deal for it. Reusing the
/// ordinary row toggle here would clear the highlight on a second click.
#[test]
fn opening_a_chart_from_a_coin_keeps_its_report_row_selected() {
    let columns = code_only(include_str!("columns.rs"));
    let cell = braced_body(&columns, "fn coin_cell(");
    let click = braced_body(cell, ".on_click(");
    let (_, plain) = click.split_once("app.stop_propagation()").unwrap();
    let (guard, navigation) = plain
        .split_once("b.open_report_on_main_if_authorized(")
        .unwrap();
    assert!(guard.contains("event.click_count() > 1"));
    assert!(navigation.contains("target.current_row(data)"));
    assert!(plain.contains("keep_report_row_selected(ri, cx)"));
    assert!(!plain.contains(".select_report_row("));
}

/// Group Report keeps its Core shortcut passive in Auto and scopes delayed coin navigation.
///
/// Mutation: restore the Auto writer in `actions.rs` or replace the authorized Report request in
/// `columns.rs` with unconditional Main navigation. A retained transaction row could then select
/// or reveal its previous core, or lose the exact published trade-history scope.
#[test]
fn report_navigation_cannot_override_current_auto_scope() {
    let actions = include_str!("actions.rs");
    let columns = include_str!("columns.rs");

    assert!(!actions.contains("select_auto_workspace_core"));
    assert!(columns.contains("(!panel.standalone).then(|| panel.group.clone())"));
    assert!(columns.contains("b.open_report_on_main_if_authorized("));
}

/// `Period::CurWeek` is a CALENDAR preset: mid-week it must resolve to that week's own Monday, not
/// to today or to a fixed rolling offset.
///
/// Mutation: swap `today.weekday().to_monday_zero_offset()` for `to_sunday_zero_offset()` (an easy
/// Sunday-week-start slip) — on a Wednesday this shifts the boundary to Sunday instead of Monday.
///
/// Independent oracle: the expected Monday is built from a literal calendar date via
/// UTC civil times, never by calling any `Period` method.
#[test]
fn cur_week_mid_week_resolves_to_that_weeks_monday() {
    // 2024-01-10 is a Wednesday; 2024-01-08 is the Monday of the same week.
    let now = utc_secs(2024, 1, 10, 15, 30, 0);
    let monday_start = utc_secs(2024, 1, 8, 0, 0, 0);

    assert_eq!(
        Period::CurWeek.range_at(now, &jiff::tz::TimeZone::UTC),
        (Some(monday_start), None)
    );
}

/// On a Monday, `Period::CurWeek`'s lower bound is that same day, not the previous week's Monday.
///
/// Mutation: subtracting seven days when the weekday offset is zero moves the boundary to the
/// previous Monday; the literal same-day midnight is an independent oracle for that edge case.
#[test]
fn cur_week_on_a_monday_resolves_to_that_same_day() {
    let now = utc_secs(2024, 1, 8, 9, 0, 0);
    let monday_start = utc_secs(2024, 1, 8, 0, 0, 0);

    assert_eq!(
        Period::CurWeek.range_at(now, &jiff::tz::TimeZone::UTC),
        (Some(monday_start), None)
    );
}

/// `Period::CurYear` is a CALENDAR preset anchored at January 1st, not the 1st of the current
/// month.
///
/// Mutation: the plausible copy-paste from the `CurMonth` arm right above it —
/// `calendar(Some(today.first_of_month()))` in place of `first_of_year()` — resolves to the
/// current month's 1st instead of the year's.
///
/// Independent oracle: the expected January 1st is a literal UTC date.
#[test]
fn cur_year_resolves_to_january_first() {
    let now = utc_secs(2024, 6, 15, 12, 0, 0);
    let jan_first = utc_secs(2024, 1, 1, 0, 0, 0);

    assert_eq!(
        Period::CurYear.range_at(now, &jiff::tz::TimeZone::UTC),
        (Some(jan_first), None)
    );
}

/// `panels/report/mod.rs:Period::range_at` must resolve Last month with inclusive Report bounds;
/// replacing the January carry with the current year makes the Report toolbar silently query the
/// wrong month after New Year.
///
/// Independent oracle: each expected edge is an explicit UTC civil instant, including the final
/// second of the prior month, not an output of `range_at` or `prev_month_start`.
#[test]
fn last_month_resolves_previous_calendar_month_with_inclusive_edges() {
    let utc =
        |year, month, day, hour, minute, second| utc_secs(year, month, day, hour, minute, second);

    for (now, expected, why) in [
        (
            utc(2024, 6, 15, 12, 0, 0),
            (
                Some(utc(2024, 5, 1, 0, 0, 0)),
                Some(utc(2024, 5, 31, 23, 59, 59)),
            ),
            "mid-year month",
        ),
        (
            utc(2024, 1, 15, 12, 0, 0),
            (
                Some(utc(2023, 12, 1, 0, 0, 0)),
                Some(utc(2023, 12, 31, 23, 59, 59)),
            ),
            "January rolls into the prior year",
        ),
        (
            utc(2024, 9, 15, 12, 0, 0),
            (
                Some(utc(2024, 8, 1, 0, 0, 0)),
                Some(utc(2024, 8, 31, 23, 59, 59)),
            ),
            "31-day August precedes a 30-day current month",
        ),
        (
            utc(2024, 3, 15, 12, 0, 0),
            (
                Some(utc(2024, 2, 1, 0, 0, 0)),
                Some(utc(2024, 2, 29, 23, 59, 59)),
            ),
            "leap-year February includes February 29",
        ),
        (
            utc(2023, 3, 15, 12, 0, 0),
            (
                Some(utc(2023, 2, 1, 0, 0, 0)),
                Some(utc(2023, 2, 28, 23, 59, 59)),
            ),
            "ordinary February ends on February 28",
        ),
    ] {
        assert_eq!(
            Period::LastMonth.range_at(now, &jiff::tz::TimeZone::UTC),
            expected,
            "{why}"
        );
    }
}

/// `panels/report/mod.rs:Period::from_menu_key` must restore the Last month Report key; renaming
/// it resets an existing toolbar preference instead of reopening the selected range.
#[test]
fn last_month_menu_key_round_trips_to_its_preset() {
    assert!(Period::from_menu_key("rp-last-month") == Some(Period::LastMonth));
}

/// `Period::GROUPS` is the single declaration of menu membership, grouping, AND the exact display
/// order within each group: every variant must appear exactly once, in the approved sequence, and
/// no two presets may share a menu element id.
///
/// Two independent oracles do different jobs. The exact-sequence compare below pins ORDER: a swap
/// of, say, `Today`/`Yesterday` inside their group changes nothing about membership or uniqueness,
/// so the group/uniqueness checks alone would stay green through it (an earlier version of this
/// test only NAMED "approved order" without pinning it). `expected_group`/`ALL` still does the
/// membership and duplicate-id job, and its EXHAUSTIVE match with no wildcard arm is what fails a
/// `Period` variant added without an arm to COMPILE, rather than silently passing a runtime
/// assertion that never enumerates it.
///
/// Mutations:
/// - Swap two presets within one group (e.g. `Today`/`Yesterday`, or reorder the calendar group):
///   the exact-sequence compare reddens.
/// - Drop one preset from its `GROUPS` entry (e.g. `CurYear` from the calendar group): the variant
///   stays reachable through `range_at`/`label`, so only the completeness check below (flattened
///   `GROUPS` length against `ALL`) notices it went unreachable from the menu.
/// - Give two variants the same `menu_key()` (a copy-paste of an existing arm): the uniqueness
///   check below reddens, now genuinely exercised against `GROUPS`'s own data rather than against
///   a literal list already guaranteed distinct.
#[test]
fn period_groups_home_every_variant_exactly_once_in_the_approved_order() {
    assert!(
        Period::GROUPS
            == [
                &[Period::Today, Period::Yesterday][..],
                &[
                    Period::CurWeek,
                    Period::CurMonth,
                    Period::LastMonth,
                    Period::CurYear,
                ][..],
                &[Period::Days7, Period::Days30, Period::Days365][..],
                &[Period::All][..],
            ],
        "GROUPS must list every preset in exactly this approved order, group by group"
    );

    // Exhaustive: every `Period` variant must own an arm here, or the whole test binary fails to
    // compile. No wildcard arm, on purpose — that absence IS the enforcement.
    fn expected_group(period: Period) -> usize {
        match period {
            Period::Today => 0,
            Period::Yesterday => 0,
            Period::CurWeek => 1,
            Period::CurMonth => 1,
            Period::LastMonth => 1,
            Period::CurYear => 1,
            Period::Days7 => 2,
            Period::Days30 => 2,
            Period::Days365 => 2,
            Period::All => 3,
        }
    }

    // Explicit runtime checklist for completeness and duplicate detection. Keep it synchronized
    // with the exhaustive `expected_group` match whenever a preset is added.
    const ALL: [Period; 10] = [
        Period::Today,
        Period::Yesterday,
        Period::CurWeek,
        Period::CurMonth,
        Period::LastMonth,
        Period::CurYear,
        Period::Days7,
        Period::Days30,
        Period::Days365,
        Period::All,
    ];

    let flat_len: usize = Period::GROUPS.iter().map(|group| group.len()).sum();
    assert_eq!(
        flat_len,
        ALL.len(),
        "GROUPS must home every Period variant exactly once"
    );

    let mut seen_keys: Vec<&str> = Vec::new();
    for (group_ix, group) in Period::GROUPS.iter().enumerate() {
        for &period in group.iter() {
            assert_eq!(
                expected_group(period),
                group_ix,
                "{} sits in the wrong GROUPS entry",
                period.menu_key()
            );
            let key = period.menu_key();
            assert!(
                !seen_keys.contains(&key),
                "menu key {key} is shared by two presets"
            );
            seen_keys.push(key);
        }
    }

    for period in ALL {
        assert!(
            seen_keys.contains(&period.menu_key()),
            "{} is unreachable from the menu",
            period.menu_key()
        );
    }
}

/// `Period::CurWeek`'s lower bound is that week's own Monday on EVERY day of the week, not just
/// the two days already pinned individually above (`cur_week_on_a_monday_resolves_to_that_same_day`,
/// `cur_week_mid_week_resolves_to_that_weeks_monday`).
///
/// The oracle is the exact literal Monday for every iterated day — not a `>=`/`>` comparison
/// against `Period::Days7`. A relative comparison is decorative against the mutation this test
/// names: aliasing `CurWeek` onto the `Days7` rolling formula yields an EQUAL bound on most days
/// of the week (and an exactly equal bound on Sunday by construction), which `>=` silently
/// accepts. The exact-Monday oracle catches the same aliasing on every day it actually differs
/// from the fixed Monday (Tuesday through Sunday), because a rolling window and a fixed calendar
/// boundary only ever coincide once, on Sunday.
///
/// Mutation: swap `today.weekday().to_monday_zero_offset()` for `to_sunday_zero_offset()`, or alias
/// the whole arm onto `Days7`'s formula.
#[test]
fn cur_week_lower_bound_is_that_weeks_monday_on_every_day_of_the_week() {
    let monday_start = utc_secs(2024, 1, 8, 0, 0, 0);
    for day in 8..=14 {
        let now = utc_secs(2024, 1, day, 12, 0, 0);
        let (cur_week_from, _) = Period::CurWeek.range_at(now, &jiff::tz::TimeZone::UTC);
        assert_eq!(
            cur_week_from,
            Some(monday_start),
            "day {day}: CurWeek must bound at that week's own Monday, not a rolling window"
        );
    }
}

/// `side_id`, `ReportKind::id` and `Period::menu_key` are an external storage contract: every
/// filter value already written to a user's `layout.toml` must keep decoding to the same enum
/// variant forever, so the id each one emits is pinned as a LITERAL, independent of the encoder's
/// own source — not a round trip, which stays green when an encoder and its decoder are renamed
/// together in the same pass and would leave every value already on disk silently orphaned.
///
/// Every match below is EXHAUSTIVE with no wildcard arm, so a variant added to `SideFilter`,
/// `ReportKind` or `Period` without an arm here fails this file to COMPILE — that compile failure,
/// not a runtime assertion, is what enforces the id contract for a brand new variant.
///
/// Mutations:
/// - Renaming one stored id inside `side_id`/`ReportKind::id`/`Period::menu_key` (e.g. `"short"` to
///   `"sell"`) reddens the matching literal comparison below.
/// - Adding a new variant to any of the three enums without extending the matching `expected_*`
///   function here fails the BUILD.
#[test]
fn filter_ids_are_pinned_exact_strings() {
    fn expected_side_id(side: SideFilter) -> &'static str {
        match side {
            SideFilter::All => "all",
            SideFilter::Long => "long",
            SideFilter::Short => "short",
        }
    }
    for side in [SideFilter::All, SideFilter::Long, SideFilter::Short] {
        assert_eq!(side_id(side), expected_side_id(side));
    }

    fn expected_kind_id(kind: ReportKind) -> &'static str {
        match kind {
            ReportKind::All => "all",
            ReportKind::Real => "real",
            ReportKind::Emu => "emu",
        }
    }
    for kind in [ReportKind::All, ReportKind::Real, ReportKind::Emu] {
        assert_eq!(kind.id(), expected_kind_id(kind));
    }

    fn expected_period_key(period: Period) -> &'static str {
        match period {
            Period::All => "rp-all",
            Period::Today => "rp-today",
            Period::Yesterday => "rp-yesterday",
            Period::CurWeek => "rp-cur-week",
            Period::CurMonth => "rp-cur-month",
            Period::LastMonth => "rp-last-month",
            Period::CurYear => "rp-cur-year",
            Period::Days7 => "rp-days-7",
            Period::Days30 => "rp-days-30",
            Period::Days365 => "rp-days-365",
        }
    }
    for period in [
        Period::All,
        Period::Today,
        Period::Yesterday,
        Period::CurWeek,
        Period::CurMonth,
        Period::LastMonth,
        Period::CurYear,
        Period::Days7,
        Period::Days30,
        Period::Days365,
    ] {
        assert_eq!(period.menu_key(), expected_period_key(period));
    }
}

/// `state.rs::applied_filters` decides, per field, whether a stored id wins or the panel's
/// CURRENT value survives — the exact fallback rule `restore_persisted_filters` depends on. Calls
/// the REAL function (not a hand-written stand-in for it), so a broken fallback inside it actually
/// reddens this test.
///
/// `ReportPanel` cannot be built in a unit test: every field needs a live GPUI window, which this
/// binary crate's tests have no way to open (see `braced_body`/`code_only` above) — but
/// `applied_filters` was deliberately factored out as a free, pure function precisely so this
/// decision does not need one.
///
/// Pins: each stored field winning when present and valid; each field falling back to CURRENT
/// when its stored counterpart is absent, when the id is unknown to this build, and when the
/// entry supplies only SOME of the six fields (the rest must still resolve independently, not as
/// an all-or-nothing unit).
///
/// Mutations:
/// - Swapping `.unwrap_or(side)` for a hard-coded `SideFilter::All` inside `applied_filters`.
/// - Cross-wiring which stored field feeds one of the first four typed outputs, or omitting the
///   string mask from the returned tuple.
///
/// `current` is deliberately built from NON-default, mutually distinct values for every field
/// (never `SideFilter::All`/`ReportKind::All`/`Period::All`, the type each field's "natural"
/// hard-coded fallback would plausibly pick) — a fallback mutation that happens to coincide with
/// `current` would otherwise pass unnoticed.
#[test]
fn applied_filters_prefers_stored_values_and_falls_back_to_current_per_field() {
    let current = ReportFilterSet {
        side: SideFilter::Long,
        kind: ReportKind::Real,
        deleted_only: false,
        // The panel default is ON, so this is both the upgrade fallback and a value a hard-coded
        // false fallback cannot silently match.
        show_open: true,
        period_basis: moon_core::db::PeriodBasis::CloseDate,
        period: Period::Today,
        strategy_name_mask: "CURRENT".to_string(),
        enabled_strategies_only: false,
    };

    // Every field stored, valid, and DIFFERENT from `current` on every position: every one must
    // win, and a fallback-to-current or cross-wired mutation both produce a visibly wrong value.
    let full = moon_core::config::ReportFilterPrefs {
        side: Some("short".to_string()),
        kind: Some("emu".to_string()),
        deleted_only: Some(true),
        show_open: Some(false),
        period_basis: Some("close".to_string()),
        period: Some("rp-cur-week".to_string()),
        period_overview: Some("rp-today".to_string()),
        strategy_name_mask: Some("EMA_".to_string()),
        enabled_strategies_only: Some(true),
        overview_cores: None,
    };
    let ReportFilterSet {
        side,
        kind,
        deleted_only,
        show_open,
        period,
        strategy_name_mask,
        enabled_strategies_only,
        ..
    } = applied_filters(&full, ReportPeriodBucket::Single, current.clone());
    assert!(
        enabled_strategies_only,
        "a stored ON enabled-only switch must win over the panel default"
    );
    assert_eq!(
        side,
        SideFilter::Short,
        "a valid stored side must win over current"
    );
    assert!(
        kind == ReportKind::Emu,
        "a valid stored kind must win over current"
    );
    assert!(
        deleted_only,
        "a valid stored deleted_only must win over current"
    );
    assert!(
        !show_open,
        "a stored OFF value must win over the panel default of showing open positions"
    );
    assert!(
        period == Period::CurWeek,
        "a valid stored period must win over current"
    );
    let overview_applied = applied_filters(&full, ReportPeriodBucket::Overview, current.clone());
    assert!(
        overview_applied.period == Period::Today,
        "applied_filters must forward the live Overview bucket to the period decoder"
    );
    assert_eq!(strategy_name_mask, "EMA_", "a valid stored mask must win");
    // The leaf assembly a query actually reads, fed by the values applied_filters just resolved —
    // ReportKind::to_filter is exhaustive over all three variants so a swapped mapping reddens.
    assert_eq!(ReportKind::All.to_filter(), None);
    assert_eq!(ReportKind::Real.to_filter(), Some(false));
    assert_eq!(
        kind.to_filter(),
        Some(true),
        "Emu must query only emulator orders"
    );

    // Nothing stored at all: every field must fall back to current — asserted per field, so a
    // swapped pair in the returned tuple cannot hide behind one combined comparison.
    let empty = moon_core::config::ReportFilterPrefs::default();
    let ReportFilterSet {
        side,
        kind,
        deleted_only,
        show_open,
        period,
        strategy_name_mask,
        enabled_strategies_only,
        ..
    } = applied_filters(&empty, ReportPeriodBucket::Single, current.clone());
    assert!(
        !enabled_strategies_only,
        "an old layout without the key must show every trade (#1628)"
    );
    assert_eq!(
        side, current.side,
        "an absent side must keep the current value"
    );
    assert!(
        kind == current.kind,
        "an absent kind must keep the current value"
    );
    assert_eq!(
        deleted_only, current.deleted_only,
        "an absent deleted_only must keep the current value"
    );
    assert_eq!(
        show_open, current.show_open,
        "an absent open-positions setting must keep the panel default"
    );
    assert!(
        period == current.period,
        "an absent period must keep the current value"
    );
    assert_eq!(
        strategy_name_mask, current.strategy_name_mask,
        "an absent mask must keep current"
    );

    // Every id present but unknown to this build: the same fallback as absent.
    let unknown = moon_core::config::ReportFilterPrefs {
        side: Some("diagonal".to_string()),
        kind: Some("bogus".to_string()),
        deleted_only: None,
        show_open: None,
        period_basis: None,
        period: Some("rp-nonexistent".to_string()),
        period_overview: Some("rp-overview-nonexistent".to_string()),
        strategy_name_mask: None,
        enabled_strategies_only: None,
        overview_cores: None,
    };
    let ReportFilterSet {
        side,
        kind,
        deleted_only,
        show_open,
        period,
        strategy_name_mask,
        ..
    } = applied_filters(&unknown, ReportPeriodBucket::Overview, current.clone());
    assert_eq!(
        side, current.side,
        "an unknown side id must keep the current value"
    );
    assert!(
        kind == current.kind,
        "an unknown kind id must keep the current value"
    );
    assert_eq!(deleted_only, current.deleted_only);
    assert_eq!(show_open, current.show_open);
    assert!(
        period == current.period,
        "an unknown period id must keep the current value"
    );
    assert_eq!(strategy_name_mask, current.strategy_name_mask);

    // A PARTIAL entry — only side and deleted_only stored, both DIFFERENT from current — must
    // resolve each field on its own: the fields that DID win must not drag the absent ones along.
    let partial = moon_core::config::ReportFilterPrefs {
        side: Some("all".to_string()),
        kind: None,
        deleted_only: Some(true),
        show_open: None,
        period_basis: None,
        period: None,
        period_overview: None,
        strategy_name_mask: Some(String::new()),
        enabled_strategies_only: None,
        overview_cores: None,
    };
    let ReportFilterSet {
        side,
        kind,
        deleted_only,
        show_open,
        period,
        strategy_name_mask,
        ..
    } = applied_filters(&partial, ReportPeriodBucket::Overview, current.clone());
    assert_eq!(side, SideFilter::All, "the stored side must win");
    assert!(
        kind == current.kind,
        "an absent kind must keep the current value even though side won"
    );
    assert!(deleted_only, "the stored deleted_only must win");
    assert_eq!(
        show_open, current.show_open,
        "an absent open-positions setting must keep the current value even though side won"
    );
    assert!(
        period == current.period,
        "an absent period must keep the current value even though side won"
    );
    assert_eq!(
        strategy_name_mask, "",
        "an explicitly cleared mask must beat the current value"
    );
}

/// `apply_period_from_prefs` must keep Overview independent while preserving the legacy fallback.
///
/// Mutation: reading only `period`, stopping after an unknown `period_overview`, or consulting the
/// Overview field for a single-server scope returns a different value in at least one assertion.
#[test]
fn period_bucket_decode_uses_overview_then_legacy_then_current() {
    let both = moon_core::config::ReportFilterPrefs {
        period: Some("rp-cur-year".to_string()),
        period_overview: Some("rp-today".to_string()),
        ..Default::default()
    };
    assert!(
        apply_period_from_prefs(&both, ReportPeriodBucket::Overview, Period::Yesterday)
            == Period::Today
    );
    assert!(
        apply_period_from_prefs(&both, ReportPeriodBucket::Single, Period::Yesterday)
            == Period::CurYear,
        "a single-server scope must ignore period_overview"
    );

    let missing_overview = moon_core::config::ReportFilterPrefs {
        period: Some("rp-cur-year".to_string()),
        ..Default::default()
    };
    assert!(
        apply_period_from_prefs(
            &missing_overview,
            ReportPeriodBucket::Overview,
            Period::Yesterday,
        ) == Period::CurYear,
        "an absent Overview value must fall back to the legacy period"
    );

    let unknown_overview = moon_core::config::ReportFilterPrefs {
        period: Some("rp-cur-year".to_string()),
        period_overview: Some("rp-unknown".to_string()),
        ..Default::default()
    };
    assert!(
        apply_period_from_prefs(
            &unknown_overview,
            ReportPeriodBucket::Overview,
            Period::Yesterday,
        ) == Period::CurYear,
        "an unknown Overview id must still try the valid legacy period"
    );

    let unknown_both = moon_core::config::ReportFilterPrefs {
        period: Some("rp-legacy-unknown".to_string()),
        period_overview: Some("rp-overview-unknown".to_string()),
        ..Default::default()
    };
    assert!(
        apply_period_from_prefs(
            &unknown_both,
            ReportPeriodBucket::Overview,
            Period::Yesterday,
        ) == Period::Yesterday,
        "unknown ids in both slots must preserve the panel's current period"
    );
}

/// `next_prefs_for_period_pick` must update only the period slot owned by the live scope.
///
/// Mutation: rebuilding from defaults or assigning both period fields loses or overwrites the
/// inactive bucket and reddens the exact before/after assertions below.
#[test]
fn period_bucket_pick_writes_only_the_live_bucket() {
    let existing = moon_core::config::ReportFilterPrefs {
        period: Some("rp-cur-year".to_string()),
        period_overview: Some("rp-yesterday".to_string()),
        ..Default::default()
    };
    let overview = next_prefs_for_period_pick(
        Some(&existing),
        ReportPeriodBucket::Overview,
        Some(Period::Today),
        &ReportFilterSet {
            side: SideFilter::Long,
            kind: ReportKind::Real,
            deleted_only: false,
            show_open: true,
            period_basis: moon_core::db::PeriodBasis::CloseDate,
            period: Period::Today,
            strategy_name_mask: "EMA_".to_string(),
            enabled_strategies_only: false,
        },
    );
    assert_eq!(overview.period.as_deref(), Some("rp-cur-year"));
    assert_eq!(overview.period_overview.as_deref(), Some("rp-today"));

    let before_single = moon_core::config::ReportFilterPrefs {
        period: Some("rp-cur-month".to_string()),
        period_overview: overview.period_overview.clone(),
        ..overview
    };
    let single = next_prefs_for_period_pick(
        Some(&before_single),
        ReportPeriodBucket::Single,
        Some(Period::CurYear),
        &ReportFilterSet {
            side: SideFilter::Short,
            kind: ReportKind::Emu,
            deleted_only: true,
            show_open: false,
            period_basis: moon_core::db::PeriodBasis::CloseDate,
            period: Period::CurYear,
            strategy_name_mask: "SINGLE".to_string(),
            enabled_strategies_only: true,
        },
    );
    assert_eq!(single.period.as_deref(), Some("rp-cur-year"));
    assert_eq!(single.period_overview.as_deref(), Some("rp-today"));
    assert_eq!(single.side.as_deref(), Some("short"));
    assert_eq!(single.kind.as_deref(), Some("emu"));
    assert_eq!(single.deleted_only, Some(true));
    assert_eq!(single.show_open, Some(false));
    assert_eq!(single.strategy_name_mask.as_deref(), Some("SINGLE"));
    assert_eq!(single.enabled_strategies_only, Some(true));

    let shared_only = next_prefs_for_period_pick(
        Some(&single),
        ReportPeriodBucket::Overview,
        None,
        &ReportFilterSet {
            side: SideFilter::All,
            kind: ReportKind::Real,
            deleted_only: false,
            show_open: true,
            period_basis: moon_core::db::PeriodBasis::CloseDate,
            period: Period::All,
            strategy_name_mask: "SHARED".to_string(),
            enabled_strategies_only: false,
        },
    );
    assert_eq!(shared_only.period, single.period);
    assert_eq!(shared_only.period_overview, single.period_overview);
    assert_eq!(shared_only.side.as_deref(), Some("all"));
    assert_eq!(shared_only.strategy_name_mask.as_deref(), Some("SHARED"));
    assert_eq!(shared_only.enabled_strategies_only, Some(false));
}

/// Workspace scope changes cross the period boundary only when entering or leaving Auto Overview.
///
/// Mutation: classifying by core identity or workspace ownership alone makes AutoCore A/B differ,
/// or incorrectly gives Classic a separate bucket.
#[test]
fn period_bucket_changes_only_across_auto_overview() {
    let cores = [11, 22];
    let overview = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        None,
        &cores,
        RetainedCoreScope::All,
    );
    let auto_a = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        Some(11),
        &cores,
        RetainedCoreScope::All,
    );
    let auto_b = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        Some(22),
        &cores,
        RetainedCoreScope::All,
    );
    let classic_all =
        resolve_group_scope(WorkspaceMode::Classic, None, &cores, RetainedCoreScope::All);
    let classic_selection = resolve_group_scope(
        WorkspaceMode::Classic,
        None,
        &cores,
        RetainedCoreScope::Explicit(&[11]),
    );

    assert_eq!(
        period_bucket_for_scope(Some(&overview)),
        ReportPeriodBucket::Overview
    );
    for scope in [&auto_a, &auto_b, &classic_all, &classic_selection] {
        assert_eq!(
            period_bucket_for_scope(Some(scope)),
            ReportPeriodBucket::Single
        );
    }
    assert_eq!(period_bucket_for_scope(None), ReportPeriodBucket::Single);
    assert_eq!(
        period_bucket_for_scope(Some(&auto_a)),
        period_bucket_for_scope(Some(&auto_b)),
        "switching single servers must stay in one bucket"
    );
    assert_ne!(
        period_bucket_for_scope(Some(&overview)),
        period_bucket_for_scope(Some(&auto_a)),
        "Overview to a server must cross buckets"
    );
}

/// The strategy-name mask belongs to the complete Auto workspace, not only a selected core.
///
/// Mutation: restoring the former `is_auto_core` gate hides and clears the mask in Full summary;
/// accepting Classic or `None` applies a retained invisible filter outside Auto.
#[test]
fn strategy_name_mask_is_enabled_for_both_auto_scopes_only() {
    let cores = [11, 22];
    let overview = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        None,
        &cores,
        RetainedCoreScope::All,
    );
    let auto_core = resolve_group_scope(
        WorkspaceMode::AutoTrading,
        Some(11),
        &cores,
        RetainedCoreScope::All,
    );
    let classic_all =
        resolve_group_scope(WorkspaceMode::Classic, None, &cores, RetainedCoreScope::All);
    let classic_selection = resolve_group_scope(
        WorkspaceMode::Classic,
        None,
        &cores,
        RetainedCoreScope::Explicit(&[11]),
    );

    assert!(strategy_name_mask_enabled(Some(&overview)));
    assert!(strategy_name_mask_enabled(Some(&auto_core)));
    assert!(!strategy_name_mask_enabled(Some(&classic_all)));
    assert!(!strategy_name_mask_enabled(Some(&classic_selection)));
    assert!(!strategy_name_mask_enabled(None));
}

/// `ReportPanel::new_with_scope` must restore this host's stored filters BEFORE
/// `load_initial_metadata` runs, or a freshly opened Report always shows the panel's hard-coded
/// defaults no matter what was saved for that host context — restoration is synchronous and must
/// land before the panel's first active-render query goes out, while metadata loading is
/// backgrounded and returns later.
///
/// Pinned at the source level for the same reason as the tests above (`ReportPanel` cannot be
/// built in a unit test), using the same `find`-offset ordering technique as
/// `set_period_persists_before_the_changed_value_guard`: asserting mere PRESENCE of the call, as
/// an earlier version of this test did, still passes if the call is moved to the end of the
/// constructor.
///
/// Mutation: moving `this.restore_persisted_filters(cx);` to the end of the constructor, after
/// `this.load_initial_metadata(...)`.
#[test]
fn the_constructor_restores_persisted_filters_before_loading_metadata() {
    let state = code_only(include_str!("state.rs"));
    let body = braced_body(&state, "pub(crate) fn new_with_scope(");
    let restore_at = body
        .find("this.restore_persisted_filters(cx);")
        .expect("new_with_scope must restore this host's stored filters");
    let load_at = body
        .find("this.load_initial_metadata(")
        .expect("new_with_scope must still load background metadata");
    assert!(
        restore_at < load_at,
        "restore_persisted_filters must run before load_initial_metadata, not after"
    );
}

/// The strategy action supplies its own all-time scope, independent of the main Report.
#[test]
fn strategy_trades_preset_uses_all_time_and_the_default_kind() {
    let strategy = moon_core::db::ReportStrategyKey {
        core_uid: 42,
        strategy_id: 7,
    };
    let scope = ReportScope::for_strategy(strategy, "Momentum".to_string());
    assert_eq!(scope.strategy(), Some(strategy));
    assert_eq!(scope.emulator, ReportFilter::default().emulator);
    assert_eq!(scope.core_uid(), 42);
    assert_eq!(scope.title_subject(), "Momentum");
    assert_eq!(
        scope.coin_field_text(),
        "",
        "a strategy window opens on an empty coin field"
    );
    assert_eq!((scope.date_from, scope.date_to), (None, None));
    assert_eq!(scope.side, SideFilter::All);
}

/// The coin item opens every strategy of one exact ticker on one core, over all time.
///
/// Mutation: dropping the trailing space from `exact_coin_field_text` turns `SOL` into a
/// substring that keeps `SOLV`; giving the coin scope a strategy key narrows it to one strategy;
/// keeping the caller's padding puts `" PAID "` into the title.
#[test]
fn coin_scope_is_one_exact_ticker_on_one_core_across_strategies() {
    let scope = ReportScope::for_coin(7, "  PAID ");

    assert_eq!(scope.strategy(), None, "every strategy of the coin");
    assert_eq!(scope.core_uid(), 7);
    assert_eq!(scope.title_subject(), "PAID");
    assert_eq!(scope.coin_field_text(), "PAID ");
    assert!(
        moon_core::db::report_coin_is_exact(&scope.coin_field_text()),
        "the seeded field must switch the Report into exact-ticker matching"
    );
    assert_eq!((scope.date_from, scope.date_to), (None, None));
    assert_eq!(scope.side, SideFilter::All);
    // CJK tickers pass through untouched: the field text is the coin as printed.
    assert_eq!(ReportScope::for_coin(7, "龙虾").coin_field_text(), "龙虾 ");
    assert_eq!(super::exact_coin_field_text("   "), "");
}

/// Selecting another strategy, or removing its core, must retitle the native standalone window as
/// well as the visible header. Dropping either callback or the deferred registry update leaves the
/// OS naming the old strategy after the query has moved on.
#[test]
fn standalone_strategy_changes_retarget_the_native_title() {
    let actions = code_only(include_str!("actions.rs"));
    for signature in [
        "pub(super) fn set_strategy_choices(",
        "pub(super) fn reconcile_strategy_core(",
    ] {
        let body = braced_body(&actions, signature);
        assert!(
            body.contains("self.sync_standalone_window_title(cx);"),
            "{signature} must synchronize the native title"
        );
    }

    let window = code_only(include_str!("window.rs"));
    let sync = braced_body(&window, "pub(super) fn sync_standalone_window_title(");
    for anchor in [
        "cx.defer(",
        "window.set_window_title(&title);",
        "crate::window::titles::retitle(",
    ] {
        assert!(
            sync.contains(anchor),
            "standalone title synchronization is missing {anchor}"
        );
    }
}

/// A strategy- or coin-scoped standalone panel must neither restore stored filters nor write its own —
/// two independent guards, because either can be dropped without breaking the other.
///
/// Mutation: deleting the `if self.scoped { return false; }` guard from
/// `state.rs::restore_persisted_filters` applies stored values over the strategy the caller asked
/// for; deleting the `if self.scoped { return; }` guard from `actions.rs::persist_filters` writes
/// that transient scope into the shared per-context store and corrupts the next ordinary Report
/// opened in that same context.
#[test]
fn a_scoped_panel_neither_restores_nor_persists_stored_filters() {
    let state = code_only(include_str!("state.rs"));
    let restore_body = braced_body(
        &state,
        "pub(super) fn restore_persisted_filters(&mut self, cx: &mut Context<Self>) -> bool {",
    );
    // `restore_persisted_filters` has a SECOND `return false;` (no stored entry for this host), so
    // the guard itself is isolated by brace-matching rather than a loose substring search.
    let scoped_guard = braced_body(restore_body, "if self.scoped {");
    assert!(
        scoped_guard.contains("return false;"),
        "restore_persisted_filters must refuse a scoped panel before reading anything from storage"
    );

    let actions = code_only(include_str!("actions.rs"));
    let persist_body = braced_body(&actions, "pub(super) fn persist_filters(");
    let scoped_guard = braced_body(persist_body, "if self.scoped {");
    assert!(
        scoped_guard.contains("return;"),
        "persist_filters must refuse to write anything for a scoped panel"
    );
}

/// Both stored-filter call sites must key their storage lookup off the panel's OWN live
/// `detached` flag, never a literal — a hard-coded `false` would make a detached window read and
/// write the docked tab's stored filters instead of its own, so a preference set in one context
/// would leak into (or be invisible from) the other.
///
/// Existence is checked per file rather than an exact total count: a legitimately added third
/// call site that still keys off `self.detached` must not redden this test — only a LITERAL
/// boolean argument is the invariant that matters.
///
/// Mutation: hard-coding `false` for `detached` in either `filters_ctx_id` caller.
#[test]
fn filters_ctx_id_call_sites_never_pass_a_literal_host_flag() {
    // The two contexts must differ — the storage contract both callers below depend on.
    assert_eq!(super::filters_ctx_id(false), "report-filters:dock");
    assert_eq!(super::filters_ctx_id(true), "report-filters:win");
    assert_ne!(super::filters_ctx_id(false), super::filters_ctx_id(true));

    let state = code_only(include_str!("state.rs"));
    let actions = code_only(include_str!("actions.rs"));
    assert!(
        state.contains("filters_ctx_id(self.detached)"),
        "restore_persisted_filters must key its lookup off self.detached"
    );
    assert!(
        actions.contains("filters_ctx_id(self.detached)"),
        "persist_filters must key its write off self.detached"
    );
    for (label, source) in [("state.rs", &state), ("actions.rs", &actions)] {
        assert!(
            !source.contains("filters_ctx_id(true)") && !source.contains("filters_ctx_id(false)"),
            "{label}: no Report filter storage call may pass a hard-coded literal instead of the \
             live host-context flag"
        );
    }
}

/// The stored period must be derived from the picked-period PARAMETER, never read off the live
/// `self.period` field: `self.period` also shows the implicit "all" that typing a manual date
/// produces, which is not a preset anybody chose from the menu and must not silently replace the
/// last real menu pick that is already stored.
///
/// This is the exact defect three reviewers found and fixed in `persist_filters`; the regression
/// it protects: type a manual date (forces `Period::All`), then change direction or order kind —
/// the stored period must stay the last real menu choice, not flip to "all".
///
/// Mutation: `persist_filters` reading `self.period` instead of `picked_period`.
#[test]
fn persist_filters_stores_the_picked_period_not_the_live_field() {
    let actions = code_only(include_str!("actions.rs"));
    let body = braced_body(&actions, "pub(super) fn persist_filters(");
    assert!(
        body.contains("period_bucket_for_scope(")
            && body.contains("next_prefs_for_period_pick(")
            && body.contains("period_bucket,")
            && body.contains("picked_period,"),
        "the live bucket and picked_period parameter must reach the persistence composer"
    );
    assert!(
        !body.contains("self.period.menu_key()"),
        "persist_filters must never read the live self.period field when computing the stored id"
    );
}

/// The workspace observer must apply a changed bucket before clearing and requerying its rows.
///
/// Mutation: deleting the conditional restore leaves the existing clear + requery path green at
/// runtime source shape while the toolbar and query retain the previous bucket's period.
#[test]
fn workspace_observer_applies_period_bucket_before_requery() {
    let state = code_only(include_str!("state.rs"));
    let observer = braced_body(&state, "cx.observe(&workspace_revision,");
    let bucket_at = observer
        .find("period_bucket_for_scope(")
        .expect("workspace observer must resolve the live period bucket");
    let restore_at = observer
        .find("apply_period_from_prefs(")
        .expect("workspace observer must restore a changed period bucket");
    let clear_at = observer
        .find("this.data = LoadState::default();")
        .expect("workspace observer must still clear rows from the previous scope");
    let requery_at = observer
        .find("this.request_requery(cx);")
        .expect("workspace observer must still requery every scope change");
    assert!(bucket_at < restore_at && restore_at < clear_at && clear_at < requery_at);
    let changed = braced_body(observer, "if period_bucket != this.last_period_bucket {");
    assert!(
        changed.contains("apply_period_from_prefs(stored, period_bucket, this.period)"),
        "period restore must conditionally apply the resolved live bucket"
    );
}

/// `restore_persisted_filters`'s `changed` result must be exactly `applied != current` — a full
/// six-field named-struct compare, not a narrowed one and not a literal — because `changed` is what
/// `mark_table_detached` gates its requery on: a caller that always sees `true` requeries on every
/// host-context switch even when nothing restored actually differs, and a caller narrowed to only
/// `side` silently skips the requery when a restored kind, deleted_only, open-positions switch,
/// period, or mask is the
/// only thing that changed, showing rows for a filter the toolbar no longer displays.
///
/// `ReportPanel` cannot be built in a unit test (needs a live GPUI window), and the comparison
/// itself is a single trivial tuple `!=` with no decision left to re-derive dynamically without
/// simply restating it — so this is pinned at the source level, the only reachable route, the same
/// technique the neighbouring tests in this file already use for un-runnable wiring.
///
/// Mutations:
/// - Replacing the comparison with a literal `true`.
/// - Narrowing it to compare only one field (e.g. `applied.0 != current.side`).
#[test]
fn restore_persisted_filters_changed_is_exactly_the_full_tuple_compare() {
    let state = code_only(include_str!("state.rs"));
    let body = braced_body(
        &state,
        "pub(super) fn restore_persisted_filters(&mut self, cx: &mut Context<Self>) -> bool {",
    );
    assert!(
        body.contains("let changed = applied != current;"),
        "changed must be the full applied-vs-current tuple compare, not a narrowed or hard-coded \
         one"
    );
    let tail = body.trim_end();
    let tail = tail.strip_suffix('}').unwrap_or(tail).trim_end();
    assert!(
        tail.ends_with("changed"),
        "the function must return the computed changed value itself, not a different expression"
    );
}

/// #1687: the coin field suggests the markets of the cores this Report reads, so one selected
/// Auto core lists only its own coins, named once above the rows.
///
/// Mutations: searching the window group again (`coin_search::search(b, &self.group, ...)` for
/// every scope), dropping the `query_core_uids` lookup, or passing `None` instead of the sole
/// core's server context to the popup.
#[test]
fn report_coin_suggestions_follow_the_report_cores() {
    let render = code_only(include_str!("render.rs"));
    let body = braced_body(&render, "fn render(");
    let popup_at = body
        .find("let coin_popup = self.coin_popup_open.then(")
        .expect("the Report keeps its coin popup");
    let popup = &body[popup_at..];
    let popup = &popup[..popup
        .find("let coin_exact")
        .expect("the field follows the coin popup")];
    let cores_at = popup
        .find("self.query_core_uids(b)")
        .expect("suggestions must read the cores the Report query reads");
    assert!(
        popup[cores_at..].contains("coin_search::search_in_cores("),
        "a scoped Report must search only its own cores"
    );
    assert!(
        popup.contains("coin_search::single_server_context("),
        "a sole core must be named above the rows"
    );
    assert!(
        popup.contains("server_context,"),
        "the popup must receive the resolved server context"
    );
}

/// Reverting `ReportPanel::query_core_uids` or `ReportPanel::scope_marker` to `workspace_scope`
/// would let Report rows and their footer describe different scopes and misleadingly pair zero-of-zero with rows.
#[test]
fn report_rows_and_marker_read_one_report_scope() {
    let report = code_only(include_str!("mod.rs"));
    let query = braced_body(&report, "pub(super) fn query_core_uids(");
    let marker = braced_body(&report, "pub(super) fn scope_marker(");

    assert!(
        query.contains("self.report_scope("),
        "query rows must use the Report-specific scope"
    );
    assert!(
        marker.contains("self.report_scope("),
        "the marker must use the Report-specific scope"
    );
    assert!(
        !marker.contains("self.workspace_scope("),
        "the marker must not diverge to the session-only action scope"
    );
}

/// Widening `ReportPanel::effective_core_ids` to `report_scope`, or removing `report_scope`'s
/// configured fallback, would hand coin-menu actions and export identity cores wider than live sessions.
#[test]
fn report_actions_stay_session_derived_while_rows_fall_back_to_configured_cores() {
    let report = code_only(include_str!("mod.rs"));
    let action = braced_body(&report, "pub(super) fn effective_core_ids(");
    let scoped_rows = braced_body(&report, "pub(super) fn report_scope(");

    assert!(
        action.contains("self.workspace_scope("),
        "action paths must preserve their session-derived scope"
    );
    assert!(
        !action.contains("report_scope"),
        "action paths must not inherit the wider configured row scope"
    );
    assert!(
        scoped_rows.contains(".or_configured(")
            && scoped_rows.contains("configured_workspace_scope("),
        "row scope must add the configured fallback only at the Report read boundary"
    );
}

/// Replacing `ReportPanel::query_core_uids`'s membership-total flag with literal `true` would
/// make a group during startup return no Report rows for the wrong reason.
#[test]
fn report_query_keeps_the_membership_total_sentinel_flag() {
    let report = code_only(include_str!("mod.rs"));
    let query = braced_body(&report, "pub(super) fn query_core_uids(");

    assert!(
        query.contains("scope.membership_total() > 0"),
        "the sentinel decision must use the scope membership total"
    );
    assert!(
        !query.contains("query_core_ids(scope.ids().to_vec(), true)"),
        "the query must not force the sentinel for a starting empty group"
    );
}

/// The totals row must take the full-summary flag from the snapshot the query captured, not from
/// a live scope read and not from the query's id list.
///
/// Mutation: reading `omits_average_order` again in `render`, or dropping `full_summary` from the
/// snapshot `run_report_query` publishes. Auto Overview's full summary lists its cores, and a
/// selection change keeps the previous totals on screen, so either mistake puts the average-order
/// percent under numbers that belong to a different scope.
#[test]
fn the_totals_row_takes_the_full_summary_from_the_panel() {
    let query = code_only(include_str!("query.rs"));
    let schedule = braced_body(&query, "fn schedule_requery(");
    assert!(
        schedule.contains("self.omits_average_order(") && schedule.contains("run_report_query("),
        "the query must capture the panel's full-summary decision with the filter"
    );
    let run = braced_body(&query, "fn run_report_query(");
    assert!(
        run.contains("full_summary,"),
        "the published snapshot must store the captured full-summary flag"
    );

    let render = code_only(include_str!("render.rs"));
    let body = braced_body(&render, "fn render(");
    assert!(
        !body.contains("omits_average_order("),
        "render must not re-read the live scope while the previous snapshot is still showing"
    );
    assert!(
        body.contains("totals::footer_facts("),
        "render must still assemble the row through footer_facts"
    );

    let totals = code_only(include_str!("totals.rs"));
    assert!(
        totals.contains("data.full_summary"),
        "the footer must read the snapshot's full-summary flag"
    );
}

/// `set_period` must persist the picked preset even when it does not change the value displayed —
/// a menu pick that merely re-confirms an already-shown implicit "all" (from a typed manual date)
/// is still the user replacing the last stored real pick with this one.
///
/// Mutation: moving the `self.persist_filters(Some(p), cx);` call inside the
/// `if self.period != p` guard.
#[test]
fn set_period_persists_before_the_changed_value_guard() {
    let actions = code_only(include_str!("actions.rs"));
    let body = braced_body(
        &actions,
        "pub(super) fn set_period(&mut self, p: Period, cx: &mut Context<Self>) {",
    );
    let persist_at = body
        .find("self.persist_filters(Some(p), cx);")
        .expect("set_period must persist the picked preset");
    let guard_at = body
        .find("if self.period != p {")
        .expect("set_period must still guard the visible change");
    assert!(
        persist_at < guard_at,
        "persist_filters must run before the changed-value guard, not inside it"
    );
}

/// The period basis survives the panel's own encode (`next_prefs_for_period_pick` writing
/// `period_basis_id`) and decode (`applied_filters` reading `period_basis_from_id`) for both
/// values, and an id this build does not know keeps the panel's current basis.
///
/// Mutations: swapping the `"close"`/`"open"` ids in either direction, or dropping the stored
/// value in `applied_filters` for `current.period_basis`, lands the opposite basis below —
/// `current` is always the OTHER basis, so a fallback cannot pass as a round trip.
#[test]
fn period_basis_round_trips_through_the_panel_encoder_and_decoder() {
    use moon_core::db::PeriodBasis;
    let live = |period_basis| ReportFilterSet {
        side: SideFilter::All,
        kind: ReportKind::All,
        deleted_only: false,
        show_open: true,
        period_basis,
        period: Period::Today,
        strategy_name_mask: String::new(),
        enabled_strategies_only: false,
    };
    for (basis, other, id) in [
        (PeriodBasis::CloseDate, PeriodBasis::OpenDate, "close"),
        (PeriodBasis::OpenDate, PeriodBasis::CloseDate, "open"),
    ] {
        let prefs =
            next_prefs_for_period_pick(None, ReportPeriodBucket::Single, None, &live(basis));
        assert_eq!(
            prefs.period_basis.as_deref(),
            Some(id),
            "stored id for {basis:?}"
        );
        let restored = applied_filters(&prefs, ReportPeriodBucket::Single, live(other));
        assert_eq!(restored.period_basis, basis, "decoded basis for id {id}");
    }
    let unknown = moon_core::config::ReportFilterPrefs {
        period_basis: Some("settle".to_string()),
        ..Default::default()
    };
    assert_eq!(
        applied_filters(
            &unknown,
            ReportPeriodBucket::Single,
            live(PeriodBasis::OpenDate)
        )
        .period_basis,
        PeriodBasis::OpenDate,
        "an unknown stored id must keep the panel's current basis"
    );
}

/// `mod.rs::period_basis_for` -- a strategy- or coin-scoped (`closed_only`) panel is handed close-date
/// bounds, so it must query on the close date whatever the dormant toolbar value says; an
/// unscoped panel carries the user's pick. Dropping the `closed_only` arm, or ignoring the user's
/// pick, reddens one of the four rows.
#[test]
fn analytics_scope_forces_the_close_date_basis() {
    use moon_core::db::PeriodBasis;
    assert_eq!(
        period_basis_for(true, PeriodBasis::OpenDate),
        PeriodBasis::CloseDate
    );
    assert_eq!(
        period_basis_for(true, PeriodBasis::CloseDate),
        PeriodBasis::CloseDate
    );
    assert_eq!(
        period_basis_for(false, PeriodBasis::OpenDate),
        PeriodBasis::OpenDate
    );
    assert_eq!(
        period_basis_for(false, PeriodBasis::CloseDate),
        PeriodBasis::CloseDate
    );
}

/// `mod.rs::period_basis_caption_key` -- the basis choice lives inside the closed scope menu, so
/// only a non-default (open-date) basis marks the trigger caption, and a strategy- or coin-scoped panel,
/// which queries on the close date regardless, never does. Marking the default, or honouring the
/// dormant open-date pick under `closed_only`, reddens one of the four rows.
#[test]
fn only_the_effective_open_date_basis_marks_the_scope_caption() {
    use moon_core::db::PeriodBasis;
    assert_eq!(
        period_basis_caption_key(false, PeriodBasis::OpenDate),
        Some("report.period_basis.open_short")
    );
    assert_eq!(
        period_basis_caption_key(false, PeriodBasis::CloseDate),
        None
    );
    assert_eq!(period_basis_caption_key(true, PeriodBasis::OpenDate), None);
    assert_eq!(period_basis_caption_key(true, PeriodBasis::CloseDate), None);
}

/// Probe of the Report layout around the coin field: a filter row whose suggestion list hangs
/// below it over a later, non-occluding table. `lifted` picks the production layer or the
/// pre-#949 inline child.
struct CoinPopupProbe {
    lifted: bool,
    popup_hits: std::rc::Rc<std::cell::Cell<u32>>,
    table_hits: std::rc::Rc<std::cell::Cell<u32>>,
}

impl gpui::Render for CoinPopupProbe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _, div, px};
        let popup_hits = self.popup_hits.clone();
        let popup = div()
            .id("probe-popup")
            .absolute()
            .top_full()
            .left_0()
            .w(px(100.0))
            .h(px(100.0))
            .bg(gpui::black())
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, app| {
                popup_hits.set(popup_hits.get() + 1);
                app.stop_propagation();
            })
            .occlude();
        let field = div().relative().h(px(20.0)).w(px(100.0));
        let field = if self.lifted {
            field.child(super::render::coin_popup_layer(popup))
        } else {
            field.child(popup)
        };
        let table_hits = self.table_hits.clone();
        div().size_full().flex().flex_col().child(field).child(
            div()
                .id("probe-table")
                .h(px(300.0))
                .w_full()
                .bg(gpui::white())
                .on_mouse_down(gpui::MouseButton::Left, move |_, _, _| {
                    table_hits.set(table_hits.get() + 1);
                }),
        )
    }
}

/// Click inside the suggestion list's rectangle over the table and count who took it.
fn coin_popup_click(lifted: bool, cx: &mut gpui::TestAppContext) -> (u32, u32) {
    let popup_hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let table_hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let window = cx.open_window(gpui::size(gpui::px(400.0), gpui::px(400.0)), {
        let (popup_hits, table_hits) = (popup_hits.clone(), table_hits.clone());
        move |_, _| CoinPopupProbe {
            lifted,
            popup_hits,
            table_hits,
        }
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, cx| {
        let _ = window.draw(cx);
    });
    visual.simulate_mouse_down(
        gpui::point(gpui::px(10.0), gpui::px(60.0)),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    (popup_hits.get(), table_hits.get())
}

/// #949: inline in the filter row, the suggestion list paints under the table and still takes
/// the click through the table's non-occluding hitbox — a pick of a coin the user cannot see.
/// Lifted by `coin_popup_layer`, it paints over the table and is the only thing the click reaches.
#[gpui::test]
fn coin_suggestions_paint_over_the_table_and_alone_take_its_clicks(cx: &mut gpui::TestAppContext) {
    assert_eq!(
        coin_popup_click(false, cx),
        (1, 1),
        "control: the inline list must reproduce the hidden pick under a table that also hears it"
    );
    assert_eq!(
        coin_popup_click(true, cx),
        (1, 0),
        "the lifted list must sit above the table and occlude it"
    );
}

/// Rows in the double-click probe: enough to scroll, so the bottom one sits at the scroll limit.
const PROBE_ROWS: usize = 40;

/// What the double-click probe did: its selection, the rows it opened, and the panel's tracker.
#[derive(Default)]
struct DoubleClickLog {
    selection: super::selection::ReportSelection,
    tracker: super::double_click::RowDoubleClick,
    opened: Vec<usize>,
}

/// The table above a strip that exists only while a row is selected, like the comment pane, with a
/// COPY of `ReportPanel`'s double-click wiring (the panel cannot be built in a unit test): the root
/// feeds the tracker its presses (capture inside, `on_mouse_down_out` outside), row clicks pass
/// through `row_clicked`, and the table's double-click callback stands down for a series the
/// tracker resolved. The panel's own copy is pinned by
/// `the_panel_feeds_its_presses_and_row_clicks_to_the_double_click_tracker`.
struct DoubleClickProbe {
    state: gpui::Entity<moon_ui::MoonDataTableState>,
    scroll: moon_ui::MoonVirtualListScrollHandle,
    keys: std::rc::Rc<Vec<Option<super::selection::ReportRowKey>>>,
    log: std::rc::Rc<std::cell::RefCell<DoubleClickLog>>,
}

impl gpui::Render for DoubleClickProbe {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _, div, px};
        use moon_ui::{MoonDataCell, MoonDataRow, MoonDataTable, MoonDataTableColumn};
        let strip = self.log.borrow().selection.current().is_some();
        let (select_log, select_keys) = (self.log.clone(), self.keys.clone());
        let (double_log, double_keys) = (self.log.clone(), self.keys.clone());
        let table = MoonDataTable::new("probe-table", PROBE_ROWS, move |ix, _, _| {
            let cell = div().child(format!("{ix}"));
            let cell = if ix + 1 == PROBE_ROWS {
                cell.debug_selector(|| "probe-last-row".into())
            } else {
                cell
            };
            MoonDataRow::new([MoonDataCell::element(cell)])
        })
        .state(&self.state)
        .columns([MoonDataTableColumn::new("c", "c", 100.0)])
        .track_scroll(&self.scroll)
        .row_height(20.0)
        .controlled_row_selection(true)
        .on_select_row(move |row, window, _| {
            let key = select_keys.get(row).copied().flatten();
            let mut log = select_log.borrow_mut();
            if log.tracker.row_clicked(key) {
                log.selection.click(key, &select_keys, false, false);
            }
            window.refresh();
        })
        .on_double_click_row(move |row, window, _| {
            let mut log = double_log.borrow_mut();
            if log.tracker.resolved() {
                return;
            }
            log.selection
                .select_only(double_keys.get(row).copied().flatten());
            log.opened.push(row);
            window.refresh();
        });
        let (press_log, press_keys) = (self.log.clone(), self.keys.clone());
        let out_log = self.log.clone();
        div()
            .capture_any_mouse_down(move |event, window, _| {
                let mut log = press_log.borrow_mut();
                let Some(key) = log
                    .tracker
                    .press(event.button, event.click_count, event.modifiers)
                else {
                    return;
                };
                if let Some(row) = press_keys.iter().position(|row_key| *row_key == Some(key)) {
                    log.selection.select_only(Some(key));
                    log.opened.push(row);
                    window.refresh();
                }
            })
            .on_mouse_down_out(move |_, _, _| out_log.borrow_mut().tracker.press_elsewhere())
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(table))
            .children(strip.then(|| {
                div()
                    .flex_none()
                    .h(px(50.0))
                    .w_full()
                    .debug_selector(|| "probe-strip".into())
            }))
    }
}

/// Open the probe scrolled to its bottom row, with `selected` as the starting selection.
fn double_click_probe(
    selected: Option<usize>,
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::VisualTestContext,
    std::rc::Rc<std::cell::RefCell<DoubleClickLog>>,
    Vec<Option<super::selection::ReportRowKey>>,
) {
    use gpui::{AppContext as _, ScrollStrategy, px, size};
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Dark,
                1.0,
            ),
            cx,
        );
    });
    let keys: Vec<_> = (0..PROBE_ROWS as i64)
        .map(|db_id| Some(super::selection::ReportRowKey::Legacy { core_uid: 1, db_id }))
        .collect();
    let mut log = DoubleClickLog::default();
    if let Some(row) = selected {
        log.selection.select_only(keys[row]);
    }
    let log = std::rc::Rc::new(std::cell::RefCell::new(log));
    let scroll = moon_ui::MoonVirtualListScrollHandle::new();
    let window = cx.open_window(size(px(300.0), px(300.0)), {
        let (log, scroll, keys) = (log.clone(), scroll.clone(), keys.clone());
        move |_, cx| DoubleClickProbe {
            state: cx.new(|_| moon_ui::MoonDataTableState::new()),
            scroll,
            keys: std::rc::Rc::new(keys),
            log,
        }
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    probe_draw(&mut visual);
    scroll.scroll_to_item(PROBE_ROWS - 1, ScrollStrategy::Bottom);
    probe_draw(&mut visual);
    probe_draw(&mut visual);
    (visual, log, keys)
}

/// Draw one frame, as the app does between two presses that are not instantaneous.
fn probe_draw(visual: &mut gpui::VisualTestContext) {
    visual.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

/// One press and release of the left button at `at`, as the platform numbers it.
fn probe_click(visual: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>, count: usize) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    let modifiers = Modifiers::default();
    visual.simulate_event(MouseDownEvent {
        position: at,
        modifiers,
        button: MouseButton::Left,
        click_count: count,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        position: at,
        modifiers,
        button: MouseButton::Left,
        click_count: count,
    });
}

/// #1598, the pane disappears: the bottom row is the sole selection, the first press clears it,
/// the frame drawn before the second press drops the comment pane and the table re-clamps its
/// scroll, so the second press lands on another row. The trade under the FIRST press must open
/// and stay highlighted.
#[gpui::test]
fn a_double_click_on_the_bottom_row_opens_that_row(cx: &mut gpui::TestAppContext) {
    let (mut visual, log, keys) = double_click_probe(Some(PROBE_ROWS - 1), cx);
    let at = visual
        .debug_bounds("probe-last-row")
        .expect("last row on screen")
        .center();
    probe_click(&mut visual, at, 1);
    probe_draw(&mut visual);
    probe_click(&mut visual, at, 2);
    probe_draw(&mut visual);
    let log = log.borrow();
    assert_eq!(log.opened, vec![PROBE_ROWS - 1]);
    assert_eq!(log.selection.current(), keys[PROBE_ROWS - 1]);
    assert_eq!(log.selection.len(), 1);
}

/// #1598, the pane appears: nothing is selected, the first press selects the bottom row and the
/// frame before the second press puts the comment pane over the spot it was clicked at. The
/// second press lands on the pane, and the trade must still open.
#[gpui::test]
fn a_double_click_whose_second_press_lands_on_the_new_pane_opens_the_row(
    cx: &mut gpui::TestAppContext,
) {
    let (mut visual, log, keys) = double_click_probe(None, cx);
    let at = visual
        .debug_bounds("probe-last-row")
        .expect("last row on screen")
        .center();
    probe_click(&mut visual, at, 1);
    probe_draw(&mut visual);
    assert!(
        visual
            .debug_bounds("probe-strip")
            .is_some_and(|strip| strip.contains(&at)),
        "control: the pane must now cover the point of the first press"
    );
    probe_click(&mut visual, at, 2);
    probe_draw(&mut visual);
    let log = log.borrow();
    assert_eq!(log.opened, vec![PROBE_ROWS - 1]);
    assert_eq!(log.selection.current(), keys[PROBE_ROWS - 1]);
}

/// #1598: the probe above proves the tracker against real GPUI dispatch, but only through its own
/// copy of the wiring; `ReportPanel` cannot be built in a unit test, so the panel's copy is pinned
/// here at the source level, as the other wiring tests in this file are.
///
/// Mutations: dropping the root's `capture_any_mouse_down` or `on_mouse_down_out`, moving either off
/// the panel root, dropping the `row_clicked` gate in `select_report_row` or moving it after the
/// selection click, or dropping the `resolved()` stand-down in the table's double-click callback.
#[test]
fn the_panel_feeds_its_presses_and_row_clicks_to_the_double_click_tracker() {
    let render = code_only(include_str!("render.rs"));
    let body = braced_body(&render, "fn render(");
    let root_at = body
        .find(".id(self.block.element_id(\"report-panel\"))")
        .expect("the panel root keeps its id");
    let root_end = root_at
        + body[root_at..]
            .find(".on_key_down(cx.listener(Self::on_report_key))")
            .expect("the panel root keeps its key handler");
    let root = &body[root_at..root_end];
    let capture_at = root
        .find(".capture_any_mouse_down(")
        .expect("the panel root must feed its presses to the tracker before any child");
    assert!(root[capture_at..].contains("this.on_report_press(event, cx)"));
    let out_at = root
        .find(".on_mouse_down_out(")
        .expect("the panel root must tell the tracker about presses outside it");
    assert!(root[out_at..].contains("this.double_click.press_elsewhere()"));

    let table = braced_body(&render, "pub(super) fn table_el(");
    let double_at = table
        .find(".on_double_click_row(")
        .expect("the table keeps its double-click callback");
    let stand_down_at = double_at
        + table[double_at..]
            .find("this.double_click.resolved()")
            .expect("the table callback must stand down for a resolved double-click");
    let open_at = double_at
        + table[double_at..]
            .find("this.open_trade_detail(row, cx)")
            .expect("the table callback still opens the fallback double-click");
    assert!(stand_down_at < open_at);

    let actions = code_only(include_str!("actions.rs"));
    let select = braced_body(&actions, "pub(super) fn select_report_row(");
    let gate_at = select
        .find("self.double_click.row_clicked(key)")
        .expect("a row click must pass through the tracker");
    let click_at = select
        .find(".click(")
        .expect("a row click still reaches the selection");
    assert!(gate_at < click_at);
}

/// A rename and a language switch reach an open Report only through these calls, and the panel
/// cannot be built without a whole backend, so the wiring is pinned as text: every store of the
/// database's core list goes through the renaming setter, and the title is written again.
#[test]
fn an_open_report_keeps_configured_names_and_language() {
    let state = code_only(include_str!("state.rs"));
    let query = code_only(include_str!("query.rs"));
    let adopted = &state[state
        .find("if adopt_core_names(&mut this.last_core_names")
        .expect("the report observer adopts renames")..];
    let adopted = &adopted[..adopted.find('}').unwrap()];
    for call in [
        "this.queue_strategy_select_sync(true, cx);",
        "this.sync_standalone_window_title(cx);",
        "this.request_requery(cx);",
    ] {
        assert!(adopted.contains(call), "a rename must call {call}");
    }
    for source in [&state, &query] {
        assert!(source.contains("this.set_stored_cores(cores);"));
        assert!(!source.contains("this.cores = cores;"));
    }
    assert!(
        braced_body(&state, "fn flush_strategy_select_sync(")
            .contains("|= locale_moved(&mut self.strategy_select_locale);")
    );
}

/// An empty filter reads the full archive only for a starting Report. A copy
/// with an unavailable core must never broaden its query to the same archive.
#[test]
fn starting_report_and_unmatched_copy_have_distinct_queries() {
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::starting_report_and_unmatched_copy_have_distinct_queries"
        ),
        || {
            fixtures::on_visual_stack(|| {
                crate::test_locale::warm();
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let group = "UNIT_01";
                backend.update(&mut app, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::Classic);
                    let entry = serde_json::from_value(serde_json::json!({"settings":{
                        "kind":"report", "table":{"cores":{"uids":[77]}}
                    }}))
                    .unwrap();
                    b.presets
                        .group_mut(group)
                        .live_manual
                        .blocks
                        .entries
                        .insert("Report~ab12".into(), entry);
                });
                app.open_window(size(px(1000.), px(480.)), |window, cx| {
                    let first = cx
                        .new(|c| super::ReportPanel::new(backend.clone(), group.into(), window, c));
                    let copy = cx.new(|c| {
                        let mut panel =
                            super::ReportPanel::new(backend.clone(), group.into(), window, c);
                        panel.set_block(crate::panels::common::tests::instance("Report~ab12"), c);
                        panel
                    });
                    let b = backend.read(cx);
                    assert!(first.read(cx).query_core_uids(b).is_empty());
                    assert_eq!(
                        copy.read(cx).query_core_uids(b),
                        [moon_core::config::NO_MATCH_CORE_UID]
                    );
                    moon_ui::Root::new(first, window, cx)
                });
            });
        },
    );
}

/// A ready AUTO preset may update the shared switch without rewriting either entry.
#[test]
fn auto_reports_keep_opposite_open_position_choices() {
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    use moon_core::config::presets::PresetId;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::auto_reports_keep_opposite_open_position_choices"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert("A".into(), WorkspaceMode::AutoTrading);
                    for (name, show) in [("Report", true), ("Report~ab12", false)] {
                        let entry = serde_json::from_value(serde_json::json!({"settings":{
                            "kind":"report", "table":{"cores":"all"}, "filters":{"show_open":show}
                        }}))
                        .expect("report block");
                        b.presets
                            .live_auto
                            .blocks
                            .entries
                            .insert(name.into(), entry);
                    }
                });
                app.open_window(size(px(1000.), px(480.)), |window, cx| {
                    let a = cx
                        .new(|cx| super::ReportPanel::new(backend.clone(), "A".into(), window, cx));
                    let b = cx.new(|cx| {
                        let mut view =
                            super::ReportPanel::new(backend.clone(), "A".into(), window, cx);
                        view.set_block(
                            super::BlockCx {
                                preview: None,
                                group: "A".into(),
                                name: "Report~ab12".into(),
                            },
                            cx,
                        );
                        view
                    });
                    backend.update(cx, |backend, _| {
                        let previous = backend.presets.clone();
                        backend.presets.active_auto = PresetId::builtin("full_auto");
                        assert!(!super::ReportPanel::apply_preset_filters(
                            &mut backend.layout,
                            &previous,
                            &mut backend.presets,
                            None
                        ));
                    });
                    for (panel, show) in [(&a, true), (&b, false)] {
                        panel.update(cx, |panel, cx| {
                            assert!(!panel.sync_open_positions(cx));
                            assert_eq!(panel.show_open, show);
                        });
                    }
                    moon_ui::Root::new(a, window, cx)
                });
            });
        },
    );
}

/// A startup Report without a configured universe reads history unfiltered. A copy with
/// an empty intersection must never broaden its query, even before any core connects.
#[test]
fn starting_report_and_unmatched_copy_have_different_queries() {
    use crate::panels::common::tests::{instance, with_panel};
    use crate::test_support::fixtures;
    use gpui::AppContext as _;
    use moon_core::config::NO_MATCH_CORE_UID;
    with_panel(
        concat!(
            module_path!(),
            "::starting_report_and_unmatched_copy_have_different_queries"
        ),
        |t| {
            let empty = t.app.update(|cx| fixtures::backend_with_cores(0, cx));
            let first = t.step(|_, w, cx| {
                cx.new(|cx| super::ReportPanel::new(empty.clone(), "UNIT_01".into(), w, cx))
            });
            first.read_with(&t.app, |panel, cx| {
                let b = panel.backend.read(cx);
                assert!(b.config.servers.is_empty());
                assert!(panel.filter(cx).core_uids.is_empty());
            });
            let missing =
                serde_json::json!({"settings":{"kind":"report","table":{"cores":{"uids":[97]}}}});
            empty.update(&mut t.app, |b, c| {
                b.presets_writable = true;
                b.edit_block(
                    "UNIT_01",
                    "Report~copy",
                    |entry| *entry = serde_json::from_value(missing.clone()).unwrap(),
                    c,
                );
            });
            let startup_copy = t.step(|_, w, cx| {
                cx.new(|cx| super::ReportPanel::new(empty.clone(), "UNIT_01".into(), w, cx))
            });
            startup_copy.update(&mut t.app, |p, c| {
                p.set_block(instance("Report~copy"), c);
                assert_eq!(
                    p.report_scope(p.backend.read(c))
                        .unwrap()
                        .membership_total(),
                    0
                );
                assert_eq!(p.filter(c).core_uids, [NO_MATCH_CORE_UID]);
            });
            let copy = retained_report(t);
            copy.update(&mut t.app, |p, c| p.set_block(instance("Report~copy"), c));
            t.publish("Report~copy", missing);
            copy.read_with(&t.app, |panel, cx| {
                assert_eq!(panel.filter(cx).core_uids, [NO_MATCH_CORE_UID]);
                assert!(panel.effective_core_ids(panel.backend.read(cx)).is_empty());
            });
            t.publish(
                "Report~copy",
                serde_json::json!({"settings":{"kind":"report","table":{"cores":{"uids":[2,97]}}}}),
            );
            copy.read_with(&t.app, |panel, cx| {
                assert_eq!(panel.filter(cx).core_uids, [2])
            });
        },
    );
}

/// Make a retained Report without drawing a frame that could consume an extra query.
fn retained_report(
    t: &mut crate::panels::common::tests::PanelTest,
) -> gpui::Entity<super::ReportPanel> {
    use gpui::AppContext as _;
    t.step(|b, w, cx| cx.new(|cx| super::ReportPanel::new(b.clone(), "UNIT_01".into(), w, cx)))
}

impl super::ReportPanel {
    /// A wide published result forces the horizontal track in the real report viewport.
    pub(in crate::panels) fn publish_wide_rows(
        &mut self,
        count: usize,
        cx: &mut gpui::Context<Self>,
    ) {
        use rusqlite::types::Value;
        self.cols = std::rc::Rc::new(vec!["coin".into(), "buydate".into()]);
        self.visible = self.cols.iter().cloned().collect();
        self.table_state
            .update(cx, |s, _| s.set_column_width("coin", 960.));
        self.data.apply(Ok(super::ReportData {
            filter: std::sync::Arc::new(self.filter(cx)),
            rows: (0..count)
                .map(|ix| vec![Value::Text(format!("XALPHA{ix}")), Value::Null])
                .collect(),
            core_uids: vec![1; count],
            epochs: Default::default(),
            row_keys: vec![None; count],
            totals: moon_core::db::QuoteBreakdown::default(),
            open: Default::default(),
            valuation: moon_core::db::valuation::ValuationMode::Historical,
            full_summary: false,
            enabled_filter_bypassed: false,
        }));
        self.needs_query = false;
        cx.notify();
    }

    /// Supply the same published query to each of two mounted report tables.
    pub(crate) fn publish_lock_report(&mut self, cx: &mut gpui::Context<Self>) {
        self.cols = std::rc::Rc::new(vec!["coin".into()]);
        self.visible = self.cols.iter().cloned().collect();
        publish_row(self, cx);
        cx.notify();
    }
}

/// Publish an identifiable row so a lost query result cannot pass as a valid empty result.
pub(super) fn publish_row(p: &mut super::ReportPanel, cx: &gpui::App) {
    let key = super::selection::ReportRowKey::Replicated {
        core_uid: 1,
        rec_id: 11,
    };
    p.data.apply(Ok(super::ReportData {
        filter: std::sync::Arc::new(p.filter(cx)),
        rows: vec![vec![rusqlite::types::Value::Text("XALPHA".into())]],
        core_uids: vec![1],
        epochs: Default::default(),
        row_keys: vec![Some(key)],
        totals: moon_core::db::QuoteBreakdown::from_groups(vec![(None, 2., 1)]),
        open: Default::default(),
        valuation: moon_core::db::valuation::ValuationMode::Historical,
        full_summary: false,
        enabled_filter_bypassed: false,
    }));
    p.selection.select_all(&[Some(key)]);
    p.needs_query = false;
}

/// Column edits keep both typed bounds, the published row and the cursor in a mid-mask edit.
#[test]
fn tablefix_report_edits_do_not_reload() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_report_edits_do_not_reload"),
        |t| {
            t.rail(1);
            t.publish(
                "Report",
                serde_json::json!({"settings":{"kind":"report","table":{"cores":"all"}}}),
            );
            let panel = retained_report(t);
            let dates = panel.update(&mut t.app, |p, cx| {
                p.cols = std::rc::Rc::new(vec!["coin".into(), "buydate".into()]);
                p.visible = p.cols.iter().cloned().collect();
                p.apply_bound_change(
                    super::Bound::From,
                    Some("2025-01-03T08:30:00".parse().expect("from")),
                    p.from.clone(),
                    cx,
                );
                p.apply_bound_change(
                    super::Bound::To,
                    Some("2025-01-04T08:30:00".parse().expect("to")),
                    p.to.clone(),
                    cx,
                );
                publish_row(p, cx);
                p.toggle_column("coin".into(), cx);
                (p.from_query, p.to_query)
            });
            t.step(|_, w, cx| {
                let p = panel.read(cx);
                assert!(!p.needs_query && !p.visible.contains("coin"));
                assert_eq!(p.data.data().expect("published row").core_uids, [1]);
                assert_eq!((p.filter(cx).date_from, p.to_query), dates);
                assert!(p.period == Period::All);
                let input = p.strategy_name_mask_input.clone();
                input.update(cx, |input, cx| {
                    input.sync_value("AC", cx);
                    input.set_cursor_offset(1, w, cx);
                    input.insert("B", w, cx);
                    cx.emit(moon_ui::MoonInputEvent::Change);
                });
            });
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(p.strategy_name_mask, "ABC");
                assert_eq!(p.strategy_name_mask_input.read(cx).cursor_offset(), 2);
            });
            t.backend.update(&mut t.app, |b, cx| {
                b.layout.auto_workspace_core_by_group.remove("UNIT_01");
                b.workspace_revision().update(cx, |_, cx| cx.notify());
            });
            panel.read_with(&t.app, |p, _| {
                assert!(p.last_period_bucket == ReportPeriodBucket::Overview);
                assert!(p.period == Period::All);
            });
            t.publish("Report", serde_json::json!({"settings":{"kind":"report","table":{"cores":"active"},"filters":{"period":"today"}}}));
            panel.read_with(&t.app, |p, cx| {
                assert!(p.period == Period::All);
                assert_eq!(p.filter(cx).date_from, dates.0);
            });
        },
    );
}

/// Incoming settings invalidate stale rows and selected targets. Reconciliation is not a drag.
#[test]
fn tablefix_report_scope_order_and_recipients() {
    crate::panels::common::tests::with_panel(
        concat!(
            module_path!(),
            "::tablefix_report_scope_order_and_recipients"
        ),
        |t| {
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                p.toggle_core(Some(1), cx);
                assert_eq!(p.effective_core_ids(p.backend.read(cx)), [1]);
                p.cols = std::rc::Rc::new(vec!["coin".into(), "buydate".into()]);
                publish_row(p, cx);
            });
            let entry = serde_json::json!({"settings":{"kind":"report","table":{"cores":"all","columns":{"order":["buydate"],"visible":["coin"]}}}});
            t.publish("Report", entry.clone());
            panel.update(&mut t.app, |p, cx| {
                assert!(p.data.data().is_none() && p.selection.len() == 0);
                let saved = serde_json::json!(p.backend.read(cx).block("UNIT_01", "Report"));
                assert_eq!(
                    saved.pointer("/settings/table/columns/order"),
                    entry.pointer("/settings/table/columns/order")
                );
                p.toggle_core(Some(3), cx);
                p.set_kind(ReportKind::All, cx);
                assert_eq!(p.effective_core_ids(p.backend.read(cx)), [3]);
            });
            t.rail(2);
            t.publish(
                "Report",
                serde_json::json!({"settings":{"kind":"report","table":{"cores":{"uids":[1,3]}}}}),
            );
            panel.read_with(&t.app, |p, cx| {
                assert!(p.effective_core_ids(p.backend.read(cx)).is_empty())
            });
            t.rail(3);
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(p.effective_core_ids(p.backend.read(cx)), [3])
            });
        },
    );
}

/// Check real report figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::ReportPanel::new(b.clone(), "UNIT_01".into(), w, cx))
            });
            t.publish(
                "Report",
                serde_json::json!({"settings":{"kind":"report","table":{"cores":"all"}}}),
            );
            panel.update(&mut t.app, |p, cx| {
                publish_row(p, cx);
                if let super::LoadState::Ready(snapshot) = &mut p.data {
                    let data = std::sync::Arc::get_mut(snapshot).expect("sole owner");
                    data.rows.clear();
                    data.row_keys.clear();
                    data.core_uids.clear();
                    data.totals = moon_core::db::QuoteBreakdown::from_groups(Vec::new());
                }
                p.selection.clear();
                p.query_inflight = true;
            });
            t.check_figures(panel, Some("report-total-count"), 2);
        },
    );
}

/// A dormant monitor pick must never become an AUTO copy's permanent scope.
#[test]
fn table_copy_auto_first_edit_ignores_monitor() {
    use crate::panels::common::tests::{instance, with_panel};
    with_panel(
        concat!(
            module_path!(),
            "::table_copy_auto_first_edit_ignores_monitor"
        ),
        |t| {
            t.rail(1);
            t.backend
                .update(&mut t.app, |b, cx| b.set_core_filter([2].into(), cx));
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_block(instance("Report~ab12"), cx);
                p.set_kind(ReportKind::Emu, cx);
            });
            t.rail(999);
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(p.query_core_uids(p.backend.read(cx)), [1, 2, 3])
            });
        },
    );
}

/// Recomputing a Classic pick from live cores silently discards archived Report sources.
#[test]
fn table_copy_classic_first_edit_keeps_database_pick() {
    use crate::panels::common::tests::{instance, with_panel};
    with_panel(
        concat!(
            module_path!(),
            "::table_copy_classic_first_edit_keeps_database_pick"
        ),
        |t| {
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_block(instance("Report~ab12"), cx);
                p.set_stored_cores(vec![(77, "CORE_ARCHIVE".into())]);
            });
            t.backend
                .update(&mut t.app, |b, cx| b.set_core_filter([2, 77].into(), cx));
            panel.update(&mut t.app, |p, cx| {
                assert_eq!(p.sel_cores, [2, 77].into());
                p.set_kind(ReportKind::Emu, cx);
                p.set_block(instance("Report~ab12"), cx);
                assert_eq!(p.sel_cores, [2, 77].into());
            });
        },
    );
}

/// A preset subset is never a full Summary, even before a local Overview narrowing.
#[test]
fn table_copy_overview_subset_keeps_average() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_copy_overview_subset_keeps_average"),
        |t| {
            t.rail(999);
            t.publish(
                "Report",
                serde_json::json!({"settings":{"kind":"report","table":{"cores":{"uids":[1,3]}}}}),
            );
            let panel = retained_report(t);
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(p.query_core_uids(p.backend.read(cx)), [1, 3]);
                assert!(!p.omits_average_order(p.backend.read(cx)));
            });
        },
    );
}

/// An ordinary picker change keeps the published snapshot and selection until the next result.
#[test]
fn table_copy_ordinary_requery_keeps_selection() {
    crate::panels::common::tests::with_panel(
        concat!(
            module_path!(),
            "::table_copy_ordinary_requery_keeps_selection"
        ),
        |t| {
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                publish_row(p, cx);
                p.toggle_core(Some(2), cx);
                assert!(p.needs_query);
                assert_eq!(p.selection.len(), 1);
                assert_eq!(p.data.data().expect("previous snapshot").core_uids, [1]);
            });
        },
    );
}

/// A typed lower bound is dormant once a menu period supplies its own dates.
#[test]
fn table_copy_period_after_typed_date() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_copy_period_after_typed_date"),
        |t| {
            t.rail(1);
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                p.apply_bound_change(
                    super::Bound::From,
                    Some("2025-01-03T08:30:00".parse().expect("date")),
                    p.from.clone(),
                    cx,
                );
                p.set_period(Period::Yesterday, cx);
                let range = p.filter(cx);
                p.restore_persisted_filters(cx);
                assert!(p.period == Period::Yesterday);
                assert_eq!(p.filter(cx).date_from, range.date_from);
                assert_eq!(p.filter(cx).date_to, range.date_to);
            });
        },
    );
}

/// Unconfigured copies track shared visibility on a preset event without acquiring settings.
#[test]
fn table_copy_report_visibility_follows_preset() {
    use crate::panels::common::tests::{instance, with_panel};
    with_panel(
        concat!(
            module_path!(),
            "::table_copy_report_visibility_follows_preset"
        ),
        |t| {
            let panel = retained_report(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_block(instance("Report~ab12"), cx);
                p.visible = ["coin".to_string()].into();
            });
            t.publish_visibility();
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(p.visible, ["buydate".to_string()].into());
                assert!(p.block.entry(p.backend.read(cx)).is_none());
            });
        },
    );
}

/// Changing the first Report through its menu must reach a retained unconfigured copy.
#[test]
fn table_regression_report_menu() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::IntoElement as _;
    with_panel(
        concat!(module_path!(), "::table_regression_report_menu"),
        |t| {
            let first = retained_report(t);
            let copy = retained_report(t);
            copy.update(&mut t.app, |p, cx| p.set_block(instance("Report~ab12"), cx));
            for panel in [&first, &copy] {
                panel.update(&mut t.app, |p, _| {
                    p.cols = std::rc::Rc::new(vec!["coin".into(), "buydate".into()]);
                    p.visible = p.cols.iter().cloned().collect();
                });
            }
            let trigger = first.clone();
            t.choose(
                move |app| trigger.update(app, |p, cx| p.columns_menu(cx).into_any_element()),
                "rep-cols:menu:item:1",
            );
            for panel in [first, copy] {
                panel.read_with(&t.app, |p, _| {
                    assert_eq!(p.visible, ["buydate".to_string()].into());
                    assert!(!p.block.owns_display());
                });
            }
        },
    );
}

/// Exercise the actual revision observer, both with a typed range and after a menu replaces it.
#[test]
fn table_regression_report_rail_period() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_report_rail_period"),
        |t| {
            t.rail(1);
            t.backend.update(&mut t.app, |b, _| {
                let prefs = b
                    .layout
                    .report_filters
                    .entry(super::filters_ctx_id(false))
                    .or_default();
                prefs.period_overview = Some("rp-today".into());
                prefs.period = Some("rp-yesterday".into());
            });
            let panel = retained_report(t);
            for pick in [true, false] {
                panel.update(&mut t.app, |p, cx| {
                    let date = if pick {
                        "2025-01-03T08:30:00"
                    } else {
                        "2025-01-04T08:30:00"
                    };
                    p.apply_bound_change(
                        super::Bound::From,
                        Some(date.parse().expect("date")),
                        p.from.clone(),
                        cx,
                    );
                    assert!(p.period == Period::All);
                    if pick {
                        p.set_period(Period::Yesterday, cx);
                    }
                });
                for (core, expected) in [(None, Period::Today), (Some(1), Period::Yesterday)] {
                    t.backend.update(&mut t.app, |b, cx| {
                        assert!(b.select_auto_workspace_core("UNIT_01", core, cx))
                    });
                    panel.read_with(&t.app, |p, _| {
                        assert!(p.from_query.is_some());
                        assert!(p.period == expected, "rail {core:?}, menu pick {pick}");
                    });
                }
            }
        },
    );
}
