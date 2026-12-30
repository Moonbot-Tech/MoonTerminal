//! Read the current dock values without taking the shell out of a render callback.
use crate::{
    Backend,
    panels::{AlertsPanel, AssetsView, CoreStatusView, OrdersPanel, ReportPanel, instance::live},
    persistence::table_persist,
    shell::{editor::Editor, presets::sections::columns::saved_info},
};
use gpui::{App, Entity, EntityId, Render};
use moon_core::config::presets::{
    PresetMode,
    edit::Draft,
    ids::{BlockKind, kind_of},
    sections::{
        blocks::{BlockSettings, ReportBlock, TableBlock, TableCores},
        columns::{ColumnsSection, TableColumns},
    },
};

/// Both the form and preview look up the exact dock instance in the same window.
pub(in crate::shell::editor) struct Tables<'a> {
    pub draft: &'a Draft,
    pub b: &'a Backend,
    pub group: &'a str,
    pub dock: EntityId,
    pub cx: &'a App,
}

impl<'a> Tables<'a> {
    /// Read the latest live state again when a control is activated.
    pub fn new(editor: &'a Editor, cx: &'a App) -> Self {
        Self {
            draft: &editor.record.draft,
            b: editor.backend.read(cx),
            group: &editor.group,
            dock: editor.dock,
            cx,
        }
    }

    /// The weak registry keeps copies and groups separate, even when their labels match.
    fn panel<P: Render + 'static>(&self, name: &str) -> Option<Entity<P>> {
        live::view(self.dock, name, self.cx)?.downcast::<P>().ok()
    }

    /// Only a Classic dock owns a per-panel selection. Keep the borrowed set intact until
    /// conversion so an oversized pick remains distinguishable from a missing picker.
    fn selection(&self, name: &str) -> Option<&'a std::collections::HashSet<u64>> {
        if self.draft.preset().mode == PresetMode::Auto {
            return None;
        }
        match kind_of(name)? {
            BlockKind::Orders => Some(
                self.panel::<OrdersPanel>(name)?
                    .read(self.cx)
                    .editor_selection(),
            ),
            BlockKind::Report => Some(
                self.panel::<ReportPanel>(name)?
                    .read(self.cx)
                    .editor_selection(),
            ),
            BlockKind::Assets => Some(
                self.panel::<AssetsView>(name)?
                    .read(self.cx)
                    .editor_selection(),
            ),
            BlockKind::CoreStatus => Some(
                self.panel::<CoreStatusView>(name)?
                    .read(self.cx)
                    .editor_selection(),
            ),
            BlockKind::Figures => Some(
                self.panel::<AlertsPanel>(name)?
                    .read(self.cx)
                    .editor_selection(),
            ),
            _ => None,
        }
    }

    /// Read the accepted override without substituting a previous preset's settings.
    fn own(&self, name: &str) -> Option<&BlockSettings> {
        self.draft
            .view()
            .blocks
            .entries
            .get(name)?
            .settings
            .as_ref()
    }

    /// Missing pickers inherit All. An unrepresentable live selection refuses the whole edit.
    pub fn table(&self, name: &str) -> Option<TableBlock> {
        let mut table = match self.own(name) {
            Some(BlockSettings::Table(t)) => t.clone(),
            Some(BlockSettings::Report(r)) => r.table.clone(),
            _ => TableBlock {
                cores: match self.selection(name) {
                    Some(picked) => TableCores::from_selection(picked)?,
                    None => TableCores::All,
                },
                real: None,
                filter_row: None,
                columns: None,
            },
        };
        if kind_of(name) == Some(BlockKind::Orders) && table.real.is_none() {
            table.real = Some(
                self.panel::<OrdersPanel>(name)
                    .map(|p| p.read(self.cx).editor_trade_kind())
                    .unwrap_or_else(|| {
                        OrdersPanel::editor_kind(saved_info(
                            self.b.dock_states.get(self.group),
                            name,
                        ))
                    }),
            );
        }
        Some(table)
    }

    /// Preserve the live toolbar and comment choice only when the picker fits the schema.
    pub fn report(&self, name: &str) -> Option<ReportBlock> {
        let own = match self.own(name) {
            Some(BlockSettings::Report(r)) => Some(r),
            _ => None,
        };
        Some(ReportBlock {
            table: self.table(name)?,
            filters: ReportPanel::editor_preferences(self.b, own),
            show_comment: own.and_then(|r| r.show_comment).or_else(|| {
                self.panel::<ReportPanel>(name)
                    .map(|p| p.read(self.cx).editor_comment())
            }),
        })
    }

    /// Fill only missing lists, first from the preset and then from the same dock as the panel.
    pub fn columns(
        &self,
        name: &str,
        kind: BlockKind,
        old: &ColumnsSection,
        mut cols: TableColumns,
    ) -> TableColumns {
        let base = match kind {
            BlockKind::Orders => {
                inherit(&mut cols, &old.orders);
                "orders-table"
            }
            BlockKind::Report => {
                inherit(&mut cols, &old.report);
                "report-table-v2"
            }
            BlockKind::Assets => "assets-table",
            BlockKind::Coins => "coins-table",
            BlockKind::CoreStatus => "core-status-table",
            BlockKind::Figures => "alerts-table",
            _ => return cols,
        };
        if !cols.order.is_empty() && !cols.visible.is_empty() {
            return cols;
        }
        let id = table_persist::ctx_id(base, false);
        if cols.visible.is_empty() {
            cols.visible = table_persist::visible(self.b, &id).unwrap_or_default();
        }
        let dock = self.b.dock_states.get(self.group);
        match kind {
            BlockKind::Orders => inherit(
                &mut cols,
                &OrdersPanel::preset_columns(saved_info(dock, "Orders")),
            ),
            BlockKind::Figures => inherit(
                &mut cols,
                &AlertsPanel::editor_dock_columns(saved_info(dock, name)),
            ),
            BlockKind::Report if cols.order.is_empty() => {
                cols.order = table_persist::report_order(&self.b.layout, self.group)
            }
            _ if cols.order.is_empty() => cols.order = table_persist::saved_order(self.b, &id),
            _ => {}
        }
        cols
    }
}

/// A portable order can coexist with local visibility and vice versa.
fn inherit(target: &mut TableColumns, source: &TableColumns) {
    if target.order.is_empty() {
        target.order.clone_from(&source.order);
    }
    if target.visible.is_empty() {
        target.visible.clone_from(&source.visible);
    }
}
