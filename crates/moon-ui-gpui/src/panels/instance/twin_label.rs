//! Labels distinguish copies only within the tab strip the user sees.

use std::collections::HashMap;

use gpui::{App, Entity, Global, SharedString, WeakEntity};
use moon_core::config::presets::{
    ids::{BlockKind, is_copy, kind_of},
    sections::{
        blocks::{BlockEntry, BlockSettings, CoinRef, CoreRef, ReportBlock, TableCores, TableKind},
        chart_tabs::TabKind,
    },
};
use moon_core::config::{BookKind, layout::MiniCoin};
use moon_ui::{DockTopologyByName, DockTopologyNode};
use rust_i18n::t;

use crate::Backend;
use crate::persistence::panel_meta;

/// A panel can be asked for its title while its DockArea is leased. Keep just the strip
/// membership alongside a weak handle to the settings, without retaining any panel views.
#[derive(Default)]
struct Strips(HashMap<String, (WeakEntity<Backend>, Vec<Vec<String>>)>);
impl Global for Strips {}

/// Replace the group's membership after a topology change, including moves between strips.
pub(crate) fn sync(
    group: &str,
    dock: &DockTopologyByName,
    backend: &Entity<Backend>,
    app: &mut App,
) {
    /// Keep the bare panel even in a different split so reports can number the whole window.
    fn collect(node: &DockTopologyNode, strips: &mut Vec<Vec<String>>) {
        match node {
            DockTopologyNode::Empty => {}
            DockTopologyNode::Panel { name } => strips.push(vec![name.clone()]),
            DockTopologyNode::Tiles { names, .. } => {
                strips.extend(names.iter().map(|name| vec![name.clone()]));
            }
            DockTopologyNode::Tabs { names } => {
                strips.push(names.clone());
            }
            DockTopologyNode::Split { items, .. } => {
                for item in items {
                    collect(item, strips);
                }
            }
        }
    }
    let mut strips = Vec::new();
    collect(&dock.center, &mut strips);
    for side in [&dock.left, &dock.right, &dock.bottom]
        .into_iter()
        .flatten()
    {
        collect(&side.item, &mut strips);
    }
    let groups = &mut app.default_global::<Strips>().0;
    if !strips.iter().flatten().any(|name| is_copy(name)) {
        groups.remove(group);
    } else {
        groups.insert(group.into(), (backend.downgrade(), strips));
    }
}

/// Number peers in dock traversal order without exposing their persistence keys.
pub(crate) fn copy_number(group: &str, name: &str, app: &App) -> Option<usize> {
    let (_, strips) = app.try_global::<Strips>()?.0.get(group)?;
    let kind = kind_of(name)?;
    let mut peers = strips.iter().flatten().filter(|n| kind_of(n) == Some(kind));
    if peers.clone().nth(1).is_none() {
        return None;
    }
    peers.position(|n| n == name).map(|i| i + 1)
}

/// MoonUI paints the tab and overflow strings itself. Substitute the public ordinal
/// before either string can enter an armed frame, even for an inactive tab.
pub(crate) fn title(group: &str, name: &str, app: &App) -> Option<SharedString> {
    if crate::problem_report::covers::active() {
        let title = panel_meta::panel_title(name);
        return Some(match copy_number(group, name, app) {
            Some(n) => format!("{title} · {n}").into(),
            None => title,
        });
    }
    let (backend, strips) = app.try_global::<Strips>()?.0.get(group)?;
    let names = strips
        .iter()
        .find(|strip| strip.iter().any(|n| n == name))?;
    let backend = backend.upgrade()?;
    let b = backend.read(app);
    let suffix = distinguish(
        name,
        names,
        |n| b.block(group, n),
        |uid| {
            b.config
                .servers
                .iter()
                .find(|s| s.uid == uid)
                .map(|s| s.name.clone())
        },
    )?;
    Some(format!("{} · {suffix}", panel_meta::panel_title(name)).into())
}

/// Ordered, human-readable differences. None represents the kind's ordinary choice.
#[derive(Default, PartialEq)]
struct Choices {
    label: Option<String>,
    core: Option<String>,
    real: Option<String>,
    coin: Option<String>,
    style: Option<String>,
    tab: Option<String>,
}

impl Choices {
    /// Resolve symbolic choices only when the corresponding setting exists.
    fn read(
        kind: BlockKind,
        entry: Option<&BlockEntry>,
        resolve: &impl Fn(u64) -> Option<String>,
    ) -> Self {
        let mut out = Self::default();
        if entry.is_none_or(|e| e.settings.is_none())
            && matches!(
                kind,
                BlockKind::Orders
                    | BlockKind::Assets
                    | BlockKind::Figures
                    | BlockKind::Report
                    | BlockKind::CoreStatus
                    | BlockKind::Log
                    | BlockKind::Coins
                    | BlockKind::News
            )
        {
            out.core = Some(t!("orders.all_cores").to_string());
        }
        let Some(entry) = entry else { return out };
        out.label = entry.label.clone().filter(|s| !s.trim().is_empty());
        let resolved = |uid| resolve(uid).unwrap_or_else(|| t!("tables.no_core").to_string());
        let core = |value: &CoreRef| match value {
            CoreRef::Active => None,
            CoreRef::All => Some(t!("orders.all_cores").to_string()),
            CoreRef::Uid(uid) => Some(resolved(*uid)),
        };
        let coin = |value: &CoinRef| match value {
            CoinRef::Fixed(symbol) => Some(symbol.clone()),
            CoinRef::Shared => Some(t!("dock.twin.shared_coin").to_string()),
            _ => None,
        };
        match &entry.settings {
            Some(BlockSettings::Table(table))
            | Some(BlockSettings::Report(ReportBlock { table, .. })) => {
                out.core = match &table.cores {
                    TableCores::Active => None,
                    TableCores::All => Some(t!("orders.all_cores").to_string()),
                    TableCores::Uids(ids) => {
                        let names: Vec<_> = ids.iter().map(|id| resolved(*id)).collect();
                        (!names.is_empty()).then(|| names.join(", "))
                    }
                };
                out.real = table.real.map(|kind| match kind {
                    TableKind::Real => t!("orders.kind.real").to_string(),
                    TableKind::Emu => t!("orders.kind.emu").to_string(),
                    TableKind::All => t!("orders.kind.all").to_string(),
                });
            }
            Some(BlockSettings::Chart(chart)) => {
                let shown = chart
                    .tabs
                    .iter()
                    .find(|tab| chart.shown.as_ref() == Some(&tab.id))
                    .or_else(|| chart.tabs.first());
                if let Some(tab) = shown {
                    out.core = core(&tab.core);
                    out.coin = coin(&tab.coin);
                    out.tab = match tab.kind {
                        TabKind::Main => None,
                        TabKind::Add => Some(t!("chart.defaults.kind.addto").to_string()),
                        TabKind::Custom => Some(t!("dock.twin.set").to_string()),
                    };
                }
            }
            Some(BlockSettings::Books(book)) => {
                out.core = book
                    .venues
                    .iter()
                    .flatten()
                    .filter(|v| v.on)
                    .find_map(|v| core(&v.core));
                out.coin = coin(&book.coin);
                if book.style == Some(BookKind::Ladder) {
                    out.style = Some(t!("exchange_books.ladder").to_string());
                }
            }
            Some(BlockSettings::BtcMini(mini)) if mini.coin != MiniCoin::default() => {
                out.coin = Some(mini.coin.symbol().into());
            }
            _ => {}
        }
        out
    }

    /// Keep the priority independent of the serialized order of settings fields.
    fn fields(&self) -> [Option<&str>; 6] {
        [
            self.label.as_deref(),
            self.core.as_deref(),
            self.real.as_deref(),
            self.coin.as_deref(),
            self.style.as_deref(),
            self.tab.as_deref(),
        ]
    }
}

/// Return a distinguishing suffix for one tab. A bare instance always draws its own
/// title, even when it comes after a copy. Identical suffixes are numbered in strip order.
fn distinguish<'a>(
    name: &str,
    names: &[String],
    entry: impl Fn(&str) -> Option<&'a BlockEntry>,
    resolve: impl Fn(u64) -> Option<String>,
) -> Option<String> {
    if !is_copy(name) {
        return None;
    }
    let kind = kind_of(name)?;
    let twins: Vec<_> = names.iter().filter(|n| kind_of(n) == Some(kind)).collect();
    if twins.len() < 2 {
        return None;
    }
    let choices: Vec<_> = twins
        .iter()
        .map(|n| Choices::read(kind, entry(n), &resolve))
        .collect();
    let index = twins.iter().position(|n| n.as_str() == name)?;
    let choice = &choices[index];
    let earlier = twins
        .iter()
        .zip(&choices)
        .enumerate()
        .filter(|(i, (n, _))| *i < index || !is_copy(n))
        .map(|(_, (_, c))| c)
        .collect::<Vec<_>>();
    let equal = earlier.iter().filter(|c| **c == choice).count();
    if equal > 0 {
        return Some((equal + 1).to_string());
    }
    // Prefer a difference from the bare panel, then disambiguate further twins
    // sharing that value by the first lower-priority setting that separates them.
    let mut peers = if earlier.is_empty() {
        choices.iter().skip(1).collect()
    } else {
        earlier
    };
    for (i, value) in choice.fields().into_iter().enumerate() {
        if peers.iter().all(|c| c.fields()[i] == value) {
            continue;
        }
        peers.retain(|c| c.fields()[i] == value);
        if !peers.is_empty() {
            continue;
        }
        return Some(match value {
            Some(text) => text.into(),
            None => match i {
                0 => t!("dock.twin.default").to_string(),
                1 => t!("dock.twin.active_core").to_string(),
                2 => t!("orders.kind.all").to_string(),
                3 if kind == BlockKind::BtcMini => MiniCoin::default().symbol().into(),
                3 => t!("dock.twin.stack_coin").to_string(),
                4 => t!("exchange_books.depth").to_string(),
                _ => t!("chart.defaults.kind.main").to_string(),
            },
        });
    }
    None
}

#[cfg(test)]
mod tests;
