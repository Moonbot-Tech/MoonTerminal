//! A chart block owns a strip. Every other control addresses one stable tab id.

mod strip;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use gpui::{App, Context, WeakEntity};
use moon_core::config::{
    TradeKind,
    presets::{
        edit::Refusal,
        sections::{
            blocks::{BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
            chart_tabs::TabKind,
            chart_view::{ChartViews, KindView},
        },
    },
};
use rust_i18n::t;

use super::{books, coin, form::Form};
use crate::{
    chart_tabs::{self, CUSTOM_NUM_BASE},
    problem_report::covers::{Alias, Kind},
    shell::editor::{Editor, free_set, preferences},
};
pub(in crate::shell::editor) use strip::{Control, controls};

/// The captured command includes the tab id, even if a preview changes during the press.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::shell::editor) enum Action {
    Open(String),
    Close(String),
    Menu,
    New(TabKind),
}

/// A plain chart without an explicit setting is the permanent Main tab.
fn main() -> ChartTab {
    ChartTab {
        id: "main".into(),
        kind: TabKind::Main,
        set: None,
        coin: CoinRef::Stack,
        core: CoreRef::Active,
        view: None,
        main_detects: None,
    }
}

/// Borrow the expanded strip for painting. Only an edit needs its own copy of every label.
fn block<'a>(e: &'a Editor, name: &str) -> Cow<'a, ChartBlock> {
    if let Some(BlockSettings::Chart(chart)) = e
        .record
        .draft
        .view()
        .blocks
        .entries
        .get(name)
        .and_then(|b| b.settings.as_ref())
        && !chart.tabs.is_empty()
    {
        return Cow::Borrowed(chart);
    }
    Cow::Owned(ChartBlock {
        tabs: vec![main()],
        shown: None,
        strip: None,
    })
}

/// An absent choice opens the first tab, including on an Add-only host.
fn active(chart: &ChartBlock) -> usize {
    chart
        .tabs
        .iter()
        .position(|tab| Some(&tab.id) == chart.shown.as_ref())
        .unwrap_or_default()
}

/// The live strip sorts Adds by detect address and preserves the declaration order of sets.
fn rank(kind: TabKind, number: u32) -> (u8, u32) {
    match kind {
        TabKind::Main => (0, 0),
        TabKind::Add => (1, number),
        TabKind::Custom => (2, 0),
    }
}

/// Merely viewing an older, interleaved file cannot rewrite it or change the initial selection.
fn ordered(chart: &ChartBlock) -> Vec<&ChartTab> {
    let mut tabs = chart_tabs::blocks::numbered(chart).collect::<Vec<_>>();
    tabs.sort_by_key(|(tab, n)| rank(tab.kind, *n));
    tabs.into_iter().map(|(tab, _)| tab).collect()
}

/// Resolve implicit Add addresses before a membership edit can change the ordinal of a survivor.
fn order_members(chart: &mut ChartBlock) {
    if chart.shown.is_none() {
        chart.shown = chart.tabs.first().map(|t| t.id.clone());
    }
    chart_tabs::blocks::pin_add_numbers(chart);
    chart
        .tabs
        .sort_by_key(|tab| rank(tab.kind, tab.set.unwrap_or_default()));
}

/// Keep existing comparisons recognizable even while another strip owns them.
struct SetChoice {
    label: String,
    taken: bool,
}

/// The draft and the live profile can each hold an address independently.
fn sets(e: &Editor, name: &str, id: &str, cx: &App) -> BTreeMap<u32, SetChoice> {
    let mut occupied = BTreeSet::new();
    for (host, entry) in &e.record.draft.view().blocks.entries {
        if let Some(BlockSettings::Chart(chart)) = &entry.settings {
            for (tab, num) in chart_tabs::blocks::numbered(chart) {
                if tab.kind == TabKind::Custom && (host != name || tab.id != id) {
                    occupied.insert(num);
                }
            }
        }
    }
    let mut result = BTreeMap::new();
    for spec in &e.backend.read(cx).chart_specs {
        if spec.group == e.group && spec.num >= CUSTOM_NUM_BASE && spec.custom_coins.is_some() {
            result.entry(spec.num).or_insert_with(|| SetChoice {
                taken: occupied.contains(&spec.num) || !e.set_available(name, spec.num, cx),
                label: spec
                    .custom_label
                    .clone()
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| {
                        t!("chart.tab.custom", n = spec.num - CUSTOM_NUM_BASE + 1).to_string()
                    }),
            });
        }
    }
    result
}

/// A new set can be chosen without changing a chart spec or advancing the live counter.
fn allocate(e: &Editor, name: &str, id: &str, cx: &App) -> Option<u32> {
    sets(e, name, id, cx)
        .iter()
        .find(|(_, option)| !option.taken)
        .map(|(&n, _)| n)
        .or_else(|| free_set(e.backend.read(cx), &e.record.draft.declared_sets()))
}

/// Leave missing sets recognizable without creating a stack in the live profile.
fn label(e: &Editor, host: &str, chart: &ChartBlock, t: &ChartTab, cx: &App) -> String {
    match t.kind {
        TabKind::Main => t!("editor.main").to_string(),
        TabKind::Add => chart_tabs::chart_pane_label(
            &e.backend,
            &e.group,
            host,
            address(chart, t),
            &chart_tabs::blocks::bucket_for(t),
            cx,
        ),
        TabKind::Custom => {
            let n = address(chart, t);
            sets(e, host, &t.id, cx)
                .remove(&n)
                .map(|choice| choice.label)
                .unwrap_or_else(|| {
                    t!("chart.tab.missing_set", n = n - CUSTOM_NUM_BASE + 1).to_string()
                })
        }
    }
}

/// Preserve any independent dock title override when writing the chart.
fn save(e: &mut Editor, n: &str, chart: ChartBlock, cx: &mut Context<Editor>) {
    e.configure(n, |b| b.settings = Some(BlockSettings::Chart(chart)), cx);
}

/// The gate owns these controls. Only membership edits need to clone the chart.
pub(in crate::shell::editor) fn edit(
    e: &mut Editor,
    name: &str,
    action: Action,
    cx: &mut Context<Editor>,
) {
    if e.saving {
        return;
    }
    if e.selected.as_deref() != Some(name) {
        e.select(Some(name.into()), cx);
    }
    match action {
        Action::Menu => {}
        Action::Open(id) => {
            if e.record.draft.show_chart(name, &id) {
                e.changed(cx);
            }
        }
        Action::Close(id) => {
            let mut chart = block(e, name).into_owned();
            order_members(&mut chart);
            let Some(i) = chart.tabs.iter().position(|t| t.id == id) else {
                return;
            };
            if i == 0 {
                return;
            }
            let current = active(&chart);
            chart.tabs.remove(i);
            if current == i {
                chart.shown = chart
                    .tabs
                    .get(i)
                    .or_else(|| chart.tabs.last())
                    .map(|t| t.id.clone());
            }
            save(e, name, chart, cx);
        }
        Action::New(kind) => {
            let chart = block(e, name);
            let prefix = match kind {
                TabKind::Add => "add",
                TabKind::Custom => "set",
                TabKind::Main => return,
            };
            let Some(id) = (1..=16)
                .map(|i| format!("{prefix}{i}"))
                .find(|id| !chart.tabs.iter().any(|t| t.id == *id))
            else {
                return e.refuse(Refusal::Limit, cx);
            };
            let number = if kind == TabKind::Custom {
                allocate(e, name, &id, cx)
            } else {
                chart_tabs::blocks::free_add(e.backend.read(cx), &e.group, name, &chart, cx)
            };
            let Some(number) = number else {
                return e.refuse(Refusal::Limit, cx);
            };
            let mut chart = chart.into_owned();
            chart.shown = Some(id.clone());
            chart.tabs.push(ChartTab {
                id,
                kind,
                set: Some(number),
                ..main()
            });
            order_members(&mut chart);
            save(e, name, chart, cx);
        }
    }
}

/// Copy the last accepted settings at the time of this mutation.
fn tab_edit(e: &mut Editor, n: &str, change: impl FnOnce(&mut ChartTab), cx: &mut Context<Editor>) {
    let mut chart = block(e, n).into_owned();
    let i = active(&chart);
    let Some(tab) = chart.tabs.get_mut(i) else {
        return;
    };
    change(tab);
    save(e, n, chart, cx);
}

/// A pending comparison has no record at its reserved address. Its preview knows whether
/// the source's anchor was actually restored, including the orientation check.
#[derive(Clone)]
struct ViewSource {
    legacy: Rc<ChartViews>,
    comparison: Option<WeakEntity<chart_tabs::ChartTabs>>,
}

/// The journal resolves explicit and automatically numbered tabs together.
fn address(chart: &ChartBlock, tab: &ChartTab) -> u32 {
    chart_tabs::blocks::numbered(chart)
        .find(|(t, _)| t.id == tab.id)
        .map_or(0, |(_, n)| n)
}

/// Only the implicit first strip inherits the legacy section. A copy uses the same
/// defaults as its preview, whose active stack is listed before the other numbered tabs.
fn inherited(
    e: &Editor,
    name: &str,
    chart: &ChartBlock,
    tab: &ChartTab,
    views: &ViewSource,
    cx: &App,
) -> KindView {
    #[cfg(test)]
    crate::shell::editor::tests::CHART_VIEWS.with(|n| n.set(n.get() + 1));
    let draft = &e.record.draft;
    let own = tab.view.as_ref().or_else(|| {
        views
            .legacy
            .main
            .as_ref()
            .filter(|_| preferences::inherits_chart_section(draft, name))
    });
    if let Some(view) = own
        && view.orderbook_enabled.is_some()
        && view.show_zone.is_some()
    {
        return view.clone();
    }
    let num = address(chart, tab);
    let b = e.backend.read(cx);
    let bucket = chart_tabs::blocks::bucket_for(tab);
    if tab.kind == TabKind::Custom
        && preferences::comparison_source(draft, num).is_some()
        && let Some(chart) = views.comparison.as_ref().and_then(WeakEntity::upgrade)
        && let Some(active) = chart.read(cx).tab_views(cx).into_iter().find(|v| !v.main)
    {
        return active.view;
    }
    let (fallback, _) = chart_tabs::blocks::inherited_view(b, &e.group, name, num, &bucket, None);
    if let Some(view) = own {
        let mut projected = view.clone();
        projected.orderbook_enabled = projected.orderbook_enabled.or(fallback.orderbook_enabled);
        projected.show_zone = projected.show_zone.or(fallback.show_zone);
        projected
    } else {
        fallback
    }
}

/// Resolve the latest accepted tab at click time independently of the display cache.
fn view_edit<T: 'static>(
    views: ViewSource,
    change: impl Fn(&mut KindView, T) + 'static,
) -> impl Fn(&mut Editor, &str, T, &mut Context<Editor>) {
    move |e, n, value, cx| {
        let mut chart = block(e, n).into_owned();
        let i = active(&chart);
        let Some(tab) = chart.tabs.get(i) else {
            return;
        };
        let mut view = inherited(e, n, &chart, tab, &views, cx);
        change(&mut view, value);
        if let Some(tab) = chart.tabs.get_mut(i) {
            tab.view = Some(view);
            save(e, n, chart, cx);
        }
    }
}

/// Reuse the promoted Add's address for the former Main. A genuinely new Add
/// needs the same live collision check as the strip's plus button.
fn kind(e: &mut Editor, n: &str, value: TabKind, cx: &mut Context<Editor>) {
    let chart = block(e, n);
    let Some(tab) = chart.tabs.get(active(&chart)) else {
        return;
    };
    if tab.kind == value {
        return;
    }
    let needs_number = value != TabKind::Main || chart.tabs.iter().any(|t| t.kind == TabKind::Main);
    let number = match value {
        TabKind::Custom => allocate(e, n, &tab.id, cx),
        TabKind::Main if !needs_number => None,
        TabKind::Main if tab.kind == TabKind::Add => Some(address(&chart, tab)),
        TabKind::Add | TabKind::Main => {
            chart_tabs::blocks::free_add(e.backend.read(cx), &e.group, n, &chart, cx)
        }
    };
    if needs_number && number.is_none() {
        return e.refuse(Refusal::Limit, cx);
    }
    let mut chart = chart.into_owned();
    order_members(&mut chart);
    let selected = active(&chart);
    for (i, tab) in chart.tabs.iter_mut().enumerate() {
        if i == selected {
            tab.kind = value;
            tab.set = if value == TabKind::Main { None } else { number };
        } else if value == TabKind::Main && tab.kind == TabKind::Main {
            tab.kind = TabKind::Add;
            tab.set = number;
        }
    }
    order_members(&mut chart);
    save(e, n, chart, cx);
}

/// Keep every tab reachable even if the strip is switched off or too narrow to show them all.
fn membership(form: &mut Form<'_>, chart: &ChartBlock, tab: &ChartTab) {
    let controls = form
        .screen
        .read(form.cx)
        .layout
        .leaves
        .iter()
        .find(|leaf| leaf.name == form.name)
        .map(|leaf| leaf.chart.as_slice())
        .unwrap_or_default();
    let visible = controls
        .iter()
        .filter(|c| matches!(c.action, Action::Open(_)))
        .count();
    if chart.tabs.len() > 1 && visible < chart.tabs.len() {
        let tabs = ordered(chart)
            .into_iter()
            .map(|t| {
                (
                    t.id.clone(),
                    label(form.editor, form.name, chart, t, form.cx),
                    false,
                )
            })
            .collect();
        form.choice_with_availability(
            "tab",
            t!("dock.tab.charts").to_string(),
            tab.id.clone(),
            tabs,
            |_| Some(Kind::Whole),
            |e, n, id, cx| edit(e, n, Action::Open(id), cx),
        );
    }
    if controls.is_empty() {
        form.chart_buttons(
            (ordered(chart)
                .first()
                .is_some_and(|first| first.id != tab.id))
            .then(|| tab.id.clone()),
        );
    }
    let kinds = vec![
        (TabKind::Main, t!("editor.main").to_string()),
        (TabKind::Add, t!("editor.add").to_string()),
        (TabKind::Custom, t!("dock.twin.set").to_string()),
    ];
    form.choice(
        "tab-kind",
        t!("editor.tab").to_string(),
        tab.kind,
        kinds,
        kind,
    );
    if tab.kind == TabKind::Custom {
        let num = address(chart, tab);
        let mut options = sets(form.editor, form.name, &tab.id, form.cx);
        options.entry(num).or_insert_with(|| SetChoice {
            taken: false,
            label: label(form.editor, form.name, chart, tab, form.cx),
        });
        form.choice_with_availability(
            "set",
            t!("dock.twin.set").to_string(),
            num,
            options
                .into_iter()
                .map(|(num, choice)| {
                    let label = if choice.taken {
                        t!("editor.set_taken", name = choice.label).to_string()
                    } else {
                        choice.label
                    };
                    (num, label, choice.taken)
                })
                .collect(),
            |_| Some(Kind::Whole),
            |e, n, v, cx| tab_edit(e, n, |t| t.set = Some(v), cx),
        );
    }
}

/// Keep missing account references until the user intentionally replaces them.
fn source(form: &mut Form<'_>, tab: &ChartTab) {
    coin::field(form, tab.coin.clone(), |e, n, v, cx| {
        tab_edit(e, n, |t| t.coin = v, cx)
    });
    let mut choices = vec![
        (CoreRef::Active, t!("dock.twin.active_core").to_string()),
        (CoreRef::All, t!("orders.all_cores").to_string()),
    ];
    let b = form.editor.backend.read(form.cx);
    choices.extend(
        b.config
            .servers
            .iter()
            .filter(|s| s.group == form.editor.group)
            .map(|s| (CoreRef::Uid(s.uid), s.name.clone())),
    );
    if !choices.iter().any(|(key, _)| key == &tab.core) {
        choices.push((tab.core.clone(), t!("tables.no_core").to_string()));
    }
    form.choice_with_availability(
        "core",
        t!("orders.col.core").to_string(),
        tab.core.clone(),
        choices
            .into_iter()
            .map(|(key, label)| (key, label, false))
            .collect(),
        |key| match key {
            CoreRef::Uid(uid) => Some(Kind::Name(Alias::Core(*uid))),
            _ => None,
        },
        |e, n, v, cx| tab_edit(e, n, |t| t.core = v, cx),
    );
}

/// Repaint the current choice without rebuilding the inherited view on every frame.
fn display(form: &mut Form<'_>, chart: &ChartBlock, tab: &ChartTab) {
    let state = form.screen.read(form.cx);
    let preferences = &state.preferences;
    let views = ViewSource {
        legacy: preferences.charts(),
        comparison: if tab.kind == TabKind::Custom
            && !form.editor.record.draft.copy_sets().is_empty()
        {
            state
                .previews
                .as_ref()
                .and_then(|p| p.view(form.name))
                .and_then(|v| v.downcast::<chart_tabs::ChartTabs>().ok())
                .map(|host| host.downgrade())
        } else {
            None
        },
    };
    let b = form.editor.backend.read(form.cx);
    let num = address(chart, tab);
    let bucket = chart_tabs::blocks::bucket_for(tab);
    let spec = if let Some(source) = preferences::comparison_source(&form.editor.record.draft, num)
    {
        chart_tabs::blocks::comparison_spec(b, &form.editor.group, source, &bucket)
    } else {
        chart_tabs::blocks::view_spec(b, &form.editor.group, form.name, num, &bucket)
    };
    let view = preferences.chart_display(form.name, &tab.id, b.chart_defaults_rev, spec, || {
        inherited(form.editor, form.name, chart, tab, &views, form.cx)
    });
    let tf = view.candle_view.tf_min.max(1);
    let mut choices = vec![
        (1, t!("chart_labels.tf.m1").to_string()),
        (5, t!("chart_labels.tf.m5").to_string()),
        (15, t!("chart_labels.tf.m15").to_string()),
        (60, t!("chart_labels.tf.h1").to_string()),
    ];
    if !choices.iter().any(|item| item.0 == tf) {
        choices.push((tf, t!("chart_labels.span.minutes", n = tf).to_string()));
    }
    form.choice(
        "tf",
        t!("iface.grp.candles").to_string(),
        tf,
        choices,
        view_edit(views.clone(), |view, tf| {
            view.candle_view.tf_min = tf;
            if view.candle_view.mode == 3 {
                view.candle_view.mode = 0;
            }
        }),
    );
    form.choice(
        "marks",
        t!("chart.graphics.trade_kind").to_string(),
        view.chart_graphics.trade_kind,
        vec![
            (
                TradeKind::Crosses,
                t!("chart.graphics.trade_kind_crosses").to_string(),
            ),
            (
                TradeKind::Bubbles,
                t!("chart.graphics.trade_kind_bubbles").to_string(),
            ),
        ],
        view_edit(views.clone(), |view, kind| {
            view.chart_graphics.trade_kind = kind
        }),
    );
    let book = view.orderbook_enabled.unwrap_or(true);
    form.toggle(
        "book",
        t!("chart.graphics.book_show").to_string(),
        book,
        view_edit(views.clone(), |view, on| view.orderbook_enabled = Some(on)),
    );
    if book {
        form.choice(
            "book-kind",
            t!("chart.graphics.book_kind").to_string(),
            view.chart_graphics.book_kind,
            books::styles(),
            view_edit(views, |view, kind| view.chart_graphics.book_kind = kind),
        );
    }
    if tab.kind == TabKind::Main {
        form.toggle(
            "main-detects",
            t!("chart.layout.main_detects").to_string(),
            tab.main_detects
                .or_else(|| {
                    preferences.charts().main_detects.filter(|_| {
                        preferences::inherits_chart_section(&form.editor.record.draft, form.name)
                    })
                })
                .or_else(|| spec.and_then(|s| s.main_detects))
                .unwrap_or(false),
            |e, n, v, cx| tab_edit(e, n, |t| t.main_detects = Some(v), cx),
        );
    }
}

/// A hidden strip remains editable and is cloned only when its visibility changes.
pub(super) fn fields(form: &mut Form<'_>) {
    let chart = block(form.editor, form.name);
    let Some(tab) = chart.tabs.get(active(&chart)) else {
        return;
    };
    membership(form, &chart, tab);
    source(form, tab);
    display(form, &chart, tab);
    form.toggle(
        "strip",
        t!("lite.section.chart_strip").to_string(),
        chart.strip.unwrap_or(true),
        |e, n, value, cx| {
            let mut chart = block(e, n).into_owned();
            chart.strip = Some(value);
            save(e, n, chart, cx);
        },
    );
}
