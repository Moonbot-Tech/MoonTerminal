//! Project legacy section values into a scene-only block without migrating the draft or profile.

use super::super::preferences::{self, Tables};
use std::{borrow::Cow, cell::OnceCell};

use moon_core::config::presets::{
    ids::BlockKind,
    sections::{
        blocks::{
            BlockEntry, BlockSettings, BooksBlock, ChartBlock, ChartTab, CoinRef, CoreRef,
            DetectsBlock, TableBlock,
        },
        chart_tabs::TabKind,
        chart_view::ChartViews,
        columns::ColumnsSection,
    },
};
use serde::Deserialize;

/// A standalone book can have its own inherited style, even while the main dock is focused.
fn book_style(
    draft: &moon_core::config::presets::edit::Draft,
    name: &str,
) -> Option<moon_core::config::BookKind> {
    let view = draft.view();
    moon_core::config::presets::sections::windows::docks(Some(&view.dock), view.windows.as_ref())
        .find(|d| d.tree.panel_names().iter().any(|panel| panel == name))
        .map_or(view.dock.exchange_books, |d| d.tree.exchange_books)
}

/// Project the same draft sources as the inspector, without changing the saved set address.
pub(super) fn resolve<'a>(
    tables: &Tables<'a>,
    columns: &OnceCell<ColumnsSection>,
    name: &str,
    kind: BlockKind,
) -> Cow<'a, BlockEntry> {
    let draft = tables.draft;
    let entry = draft.view().blocks.entries.get(name);
    if matches!(
        kind,
        BlockKind::Orders
            | BlockKind::Report
            | BlockKind::Assets
            | BlockKind::CoreStatus
            | BlockKind::Figures
            | BlockKind::Coins
    ) {
        let old = columns.get_or_init(|| {
            draft
                .section("columns")
                .and_then(|v| ColumnsSection::deserialize(v).ok())
                .unwrap_or_default()
        });
        let project = |table: &mut TableBlock| {
            table.columns =
                Some(tables.columns(name, kind, old, table.columns.take().unwrap_or_default()));
        };
        let settings = if kind == BlockKind::Report {
            let Some(mut r) = tables.report(name) else {
                return Cow::Owned(entry.cloned().unwrap_or_default());
            };
            project(&mut r.table);
            BlockSettings::Report(r)
        } else {
            let Some(mut t) = tables.table(name) else {
                return Cow::Owned(entry.cloned().unwrap_or_default());
            };
            project(&mut t);
            BlockSettings::Table(t)
        };
        return Cow::Owned(BlockEntry {
            settings: Some(settings),
            ..entry.cloned().unwrap_or_default()
        });
    }
    if let Some(entry) = entry.filter(|e| e.settings.is_some()) {
        if name == BlockKind::Books.panel_name()
            && let Some(BlockSettings::Books(books)) = entry.settings.as_ref()
            && books.style.is_none()
            && let Some(style) = book_style(draft, name)
        {
            return Cow::Owned(BlockEntry {
                settings: Some(BlockSettings::Books(BooksBlock {
                    style: Some(style),
                    ..books.clone()
                })),
                ..entry.clone()
            });
        }
        // A duplicated comparison acquires its new address on save. Read the original set
        // until then, keeping both addresses unchanged in the draft and in the profile.
        if !draft.copy_sets().is_empty()
            && let Some(BlockSettings::Chart(chart)) = entry.settings.as_ref()
        {
            let mut projected = Cow::Borrowed(entry);
            for (index, (tab, num)) in crate::chart_tabs::blocks::numbered(chart).enumerate() {
                if tab.kind == TabKind::Custom
                    && let Some(source) = preferences::comparison_source(draft, num)
                    && let Some(BlockSettings::Chart(copy)) = &mut projected.to_mut().settings
                    && let Some(target) = copy.tabs.get_mut(index)
                {
                    target.set = Some(source);
                }
            }
            return projected;
        }
        return Cow::Borrowed(entry);
    }
    let mut result = entry.cloned().unwrap_or_default();
    result.settings = fallback(tables, name, kind);
    Cow::Owned(result)
}

/// Copies inherit the preset's table columns and detect settings. Only the original
/// book and an implicit first chart inherit the dock style and legacy chart view.
fn fallback(tables: &Tables<'_>, name: &str, kind: BlockKind) -> Option<BlockSettings> {
    let draft = tables.draft;
    match kind {
        BlockKind::Detects | BlockKind::DetectsStrip => {
            Some(BlockSettings::Detects(DetectsBlock {
                view: Box::new(preferences::detects(
                    tables.b,
                    tables.group,
                    draft
                        .section("detects")
                        .and_then(|v| Deserialize::deserialize(v).ok()),
                )),
            }))
        }
        _ if name != kind.panel_name() => None,
        BlockKind::Books => Some(BlockSettings::Books(BooksBlock {
            style: book_style(draft, name),
            coin: CoinRef::Shared,
            venues: None,
        })),
        BlockKind::Chart if preferences::inherits_chart_section(draft, name) => {
            // EditView already supplies typed tabs for a legacy strip. A view-only preset has Main.
            let view = ChartViews::deserialize(draft.section("chart_view")?).ok()?;
            Some(BlockSettings::Chart(ChartBlock {
                tabs: vec![ChartTab {
                    id: "main".into(),
                    kind: TabKind::Main,
                    set: None,
                    coin: CoinRef::Stack,
                    core: CoreRef::Active,
                    view: view.main,
                    main_detects: view.main_detects,
                }],
                shown: None,
                strip: None,
            }))
        }
        _ => None,
    }
}
