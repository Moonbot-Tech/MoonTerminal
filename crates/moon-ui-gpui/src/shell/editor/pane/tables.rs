//! Settings for the table family, the mini chart and the two detect feeds.

use std::{collections::HashSet, rc::Rc};

use gpui::{Context, InteractiveElement, ParentElement, Styled, div};
use moon_core::config::{
    DETECT_SIZE_LARGE, DETECT_SIZE_MEDIUM, DETECT_SIZE_MINI, DetectChart, DetectViewCfg,
    layout::MiniCoin,
    presets::{
        PresetMode, Refusal,
        ids::{BlockKind, kind_of},
        sections::blocks::{
            BlockSettings, BtcBlock, DetectsBlock, ReportBlock, TableBlock, TableCores, TableKind,
        },
    },
};
use moon_ui::MoonButton;
use rust_i18n::t;

use super::{
    columns,
    form::{self, Form},
};
use crate::{
    panels::ReportPanel,
    problem_report::covers::{Alias, Kind},
    shell::editor::{Editor, preferences::Tables},
};

/// Keep the report's nested table in the report variant and reject unrepresentable picks.
pub(super) fn edit(
    e: &mut Editor,
    n: &str,
    change: impl FnOnce(&mut TableBlock),
    cx: &mut Context<Editor>,
) {
    if kind_of(n) == Some(BlockKind::Report) {
        return edit_report(e, n, |r| change(&mut r.table), cx);
    }
    let Some(mut next) = Tables::new(e, cx).table(n) else {
        return e.refuse(Refusal::Limit, cx);
    };
    change(&mut next);
    e.configure(
        n,
        |entry| entry.settings = Some(BlockSettings::Table(next)),
        cx,
    );
}

/// Reject a lossy edit before overwriting either period bucket or the current toolbar.
pub(in crate::shell::editor) fn edit_report(
    e: &mut Editor,
    n: &str,
    change: impl FnOnce(&mut ReportBlock),
    cx: &mut Context<Editor>,
) {
    let Some(mut next) = Tables::new(e, cx).report(n) else {
        return e.refuse(Refusal::Limit, cx);
    };
    change(&mut next);
    e.configure(
        n,
        |entry| entry.settings = Some(BlockSettings::Report(next)),
        cx,
    );
}

/// A selection containing several names cannot be represented by one core alias.
fn core_cover(pick: &TableCores) -> Option<Kind> {
    match pick {
        TableCores::Uids(ids) => Some(match ids.as_slice() {
            [uid] => Kind::Name(Alias::Core(*uid)),
            _ => Kind::Whole,
        }),
        _ => None,
    }
}

/// Include unavailable saved picks until explicitly cleared. UIDs, not display order, name cores.
pub(super) fn cores(form: &mut Form<'_>, current: TableCores) {
    let b = form.editor.backend.read(form.cx);
    let mut servers: Vec<_> = b
        .config
        .servers
        .iter()
        .filter(|s| s.group == form.editor.group)
        .map(|s| (s.uid, s.name.clone()))
        .collect();
    let mut options = vec![
        (TableCores::All, t!("orders.all_cores").to_string()),
        (TableCores::Active, t!("dock.twin.active_core").to_string()),
    ];
    let saved = match &current {
        TableCores::Uids(uids) => uids.as_slice(),
        _ => &[],
    };
    let ids: HashSet<_> = saved.iter().copied().collect();
    for &uid in saved {
        if !servers.iter().any(|(id, _)| *id == uid) {
            servers.push((uid, format!("{} · {uid}", t!("tables.no_core"))));
        }
    }
    let label = options
        .iter()
        .find(|(k, _)| k == &current)
        .map(|(_, word)| word.clone())
        .unwrap_or_else(|| {
            servers
                .iter()
                .filter(|(id, _)| ids.contains(id))
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
    if !form.disclosure(
        "cores",
        t!("station.over.cores").to_string(),
        label,
        core_cover(&current),
        form.editor.saving,
    ) {
        return;
    }
    options.extend(
        servers
            .into_iter()
            .map(|(id, name)| (TableCores::Uids(vec![id]), name)),
    );
    for (i, (key, label)) in options.into_iter().enumerate() {
        let selected = match &key {
            TableCores::Uids(picks) => picks.iter().any(|id| ids.contains(id)),
            _ => key == current,
        };
        let editor = form.screen.read(form.cx).editor.clone();
        let name = form.name.to_owned();
        form.add(
            div()
                .w_full()
                .h(crate::design::ui_px(form.cx, 28.))
                .flex_none()
                .debug_selector(|| format!("editor-core-{i}"))
                .child(form::covered(
                    core_cover(&key),
                    MoonButton::new(("editor-core", i))
                        .full_width()
                        .small()
                        .ghost()
                        .label(form.button_text(&label, false))
                        .tooltip(label)
                        .selected(selected)
                        .disabled(form.editor.saving)
                        .on_click(move |_, w, cx| {
                            w.blur();
                            form::update(&editor, &name, cx, |e, n, cx| {
                                if kind_of(n) == Some(BlockKind::Tile) {
                                    super::own_form::edit_tile(
                                        e,
                                        n,
                                        |t| choose_core(&mut t.cores, &key),
                                        cx,
                                    )
                                } else {
                                    edit(e, n, |t| choose_core(&mut t.cores, &key), cx)
                                }
                            });
                        }),
                )),
        );
    }
}

/// A second press deselects a single core. Clearing the last pick restores All.
fn choose_core(cores: &mut TableCores, key: &TableCores) {
    let TableCores::Uids(picks) = key else {
        *cores = key.clone();
        return;
    };
    let mut ids = match cores {
        TableCores::Uids(v) => v.iter().copied().collect(),
        _ => HashSet::new(),
    };
    for &uid in picks {
        if !ids.insert(uid) {
            ids.remove(&uid);
        }
    }
    if let Some(selected) = TableCores::from_selection(&ids) {
        *cores = selected;
    }
}

/// Explicit All overrides an inherited real-only view, exactly like the live picker.
fn trade_kind(form: &mut Form<'_>, selected: TableKind) {
    form.choice(
        "real",
        t!("chart.graphics.trade_style").to_string(),
        selected,
        vec![
            (TableKind::All, t!("orders.kind.all").to_string()),
            (TableKind::Real, t!("orders.kind.real").to_string()),
            (TableKind::Emu, t!("orders.kind.emu").to_string()),
        ],
        |e, n, value, cx| edit(e, n, |t| t.real = Some(value), cx),
    );
}

/// Respect the independently remembered period of the AUTO overview.
fn report_fields(form: &mut Form<'_>, r: ReportBlock) {
    let prefs = r.filters.unwrap_or_default();
    let overview = form.editor.mode == PresetMode::Auto
        && form
            .editor
            .backend
            .read(form.cx)
            .is_auto_overview_scope(&form.editor.group);
    let (active, kind) = ReportPanel::editor_filters(&prefs, overview);
    trade_kind(form, kind);
    form.choice(
        "period",
        t!("chart_labels.menu.period").to_string(),
        active,
        ReportPanel::editor_periods(),
        move |e, n, key, cx| {
            edit_report(
                e,
                n,
                |r| {
                    let filters = r.filters.get_or_insert_default();
                    if overview {
                        filters.period_overview = Some(key.into());
                    } else {
                        filters.period = Some(key.into());
                    }
                },
                cx,
            )
        },
    );
    form.toggle(
        "open",
        t!("report.filter.open_rows").to_string(),
        prefs.show_open.unwrap_or(true),
        |e, n, on, cx| {
            edit_report(
                e,
                n,
                |r| r.filters.get_or_insert_default().show_open = Some(on),
                cx,
            )
        },
    );
    form.toggle(
        "comment",
        t!("report.col.comment").to_string(),
        r.show_comment.unwrap_or(true),
        |e, n, on, cx| edit_report(e, n, |r| r.show_comment = Some(on), cx),
    );
}

/// An oversized selection can still be inspected without offering a false All choice.
pub(super) fn fields(form: &mut Form<'_>) {
    let tables = Tables::new(form.editor, form.cx);
    let report = (form.kind == BlockKind::Report)
        .then(|| tables.report(form.name))
        .flatten();
    let Some(values) = report
        .as_ref()
        .map(|r| r.table.clone())
        .or_else(|| tables.table(form.name))
    else {
        form.disclosure(
            "cores",
            t!("station.over.cores").to_string(),
            t!("editor.limit").to_string(),
            None,
            true,
        );
        form.header();
        return;
    };
    cores(form, values.cores);
    if let Some(report) = report {
        report_fields(form, report);
    } else if form.kind == BlockKind::Orders
        && let Some(kind) = values.real
    {
        trade_kind(form, kind);
    }
    form.toggle(
        "filters",
        t!("editor.filters").to_string(),
        values.filter_row.unwrap_or(true),
        |e, n, on, cx| edit(e, n, |t| t.filter_row = Some(on), cx),
    );
    form.header();
    columns::fields(form, values.columns);
}

/// The two symbols are the mini chart's own closed catalogue.
pub(super) fn mini(form: &mut Form<'_>) {
    let coin = match form.settings() {
        Some(BlockSettings::BtcMini(b)) => b.coin,
        _ => MiniCoin::default(),
    };
    form.choice(
        "coin",
        t!("dock.coins.coin").to_string(),
        coin,
        [MiniCoin::Btc, MiniCoin::Eth]
            .map(|c| (c, c.symbol().to_string()))
            .to_vec(),
        |e, n, coin, cx| {
            e.configure(
                n,
                |entry| entry.settings = Some(BlockSettings::BtcMini(BtcBlock { coin })),
                cx,
            )
        },
    );
    form.header();
}

/// Read the instance's accepted state over the preset's cached legacy configuration.
fn detect_view<'a>(e: &'a Editor, name: &str, legacy: &'a DetectViewCfg) -> &'a DetectViewCfg {
    if let Some(BlockSettings::Detects(d)) = e
        .record
        .draft
        .view()
        .blocks
        .entries
        .get(name)
        .and_then(|b| b.settings.as_ref())
    {
        &d.view
    } else {
        legacy
    }
}

/// Materialize the legacy view only at the first successful user change.
fn edit_detect<T: 'static>(
    legacy: Rc<DetectViewCfg>,
    change: impl Fn(&mut DetectViewCfg, T) + 'static,
) -> impl Fn(&mut Editor, &str, T, &mut Context<Editor>) {
    move |e, n, value, cx| {
        let mut view = Box::new(*detect_view(e, n, &legacy));
        change(&mut view, value);
        e.configure(
            n,
            |entry| entry.settings = Some(BlockSettings::Detects(DetectsBlock { view })),
            cx,
        );
    }
}

/// A mini card never displays a chart, so it has no chart selector.
pub(super) fn detects(form: &mut Form<'_>) {
    let legacy = form
        .screen
        .read(form.cx)
        .preferences
        .detects(form.editor.backend.read(form.cx), &form.editor.group);
    let cfg = detect_view(form.editor, form.name, &legacy);
    let size = cfg.size_clamped();
    form.choice(
        "size",
        t!("detects.cfg.frame_size").to_string(),
        size,
        vec![
            (DETECT_SIZE_MINI, t!("detects.view.size_mini").to_string()),
            (
                DETECT_SIZE_MEDIUM,
                t!("detects.view.size_medium").to_string(),
            ),
            (DETECT_SIZE_LARGE, t!("detects.view.size_large").to_string()),
        ],
        edit_detect(legacy.clone(), |v, value| v.size = value),
    );
    if size != DETECT_SIZE_MINI {
        form.choice(
            "detect-chart",
            t!("detects.cfg.chart").to_string(),
            cfg.size_cfg(size).chart,
            vec![
                (DetectChart::None, t!("detects.cfg.chart_none").to_string()),
                (
                    DetectChart::Candles,
                    t!("detects.cfg.chart_candles").to_string(),
                ),
                (DetectChart::Line, t!("detects.cfg.chart_line").to_string()),
            ],
            edit_detect(legacy.clone(), move |v, value| {
                v.size_cfg_mut(size).chart = value
            }),
        );
    }
    form.choice(
        "decimals",
        t!("detects.cfg.decimals").to_string(),
        cfg.delta_decimals,
        (0..=2).map(|i| (i, i.to_string())).collect(),
        edit_detect(legacy.clone(), |v, value| v.delta_decimals = value),
    );
    form.toggle(
        "detect-add",
        t!("detects.cfg.show_add_to_chart").to_string(),
        cfg.show_add_to_chart,
        edit_detect(legacy, |v, on| v.show_add_to_chart = on),
    );
    if form.kind != BlockKind::DetectsStrip {
        form.header();
    }
}
