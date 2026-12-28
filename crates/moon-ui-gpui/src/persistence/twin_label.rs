//! Labels distinguish copies only within the tab strip the user sees.

use std::collections::HashMap;

use gpui::{App, Entity, Global, SharedString, WeakEntity};
use moon_core::config::presets::{
    ids::{is_copy, kind_of},
    sections::{
        blocks::{BlockEntry, BlockSettings, CoinRef, CoreRef, ReportBlock, TableCores, TableKind},
        chart_tabs::TabKind,
    },
};
use moon_core::config::{BookKind, layout::MiniCoin};
use moon_ui::{DockTopologyByName, DockTopologyNode};
use rust_i18n::t;

use super::panel_meta;
use crate::Backend;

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
    /// Only strips with copies need additional labels.
    fn collect(node: &DockTopologyNode, strips: &mut Vec<Vec<String>>) {
        match node {
            DockTopologyNode::Tabs { names } if names.iter().any(|n| is_copy(n)) => {
                strips.push(names.clone());
            }
            DockTopologyNode::Split { items, .. } => {
                for item in items {
                    collect(item, strips);
                }
            }
            _ => {}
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
    if strips.is_empty() {
        groups.remove(group);
    } else {
        groups.insert(group.into(), (backend.downgrade(), strips));
    }
}

/// A missing suffix keeps the inner panel's usual title, including custom chrome.
pub(crate) fn title(group: &str, name: &str, app: &App) -> Option<SharedString> {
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
    fn read(entry: Option<&BlockEntry>, resolve: &impl Fn(u64) -> Option<String>) -> Self {
        let mut out = Self::default();
        let Some(entry) = entry else { return out };
        out.label = entry.label.clone().filter(|s| !s.trim().is_empty());
        let core = |value: &CoreRef| match value {
            CoreRef::Active => None,
            CoreRef::All => Some(t!("orders.all_cores").to_string()),
            CoreRef::Uid(uid) => resolve(*uid),
        };
        let coin = |value: &CoinRef| match value {
            CoinRef::Fixed(symbol) => Some(symbol.clone()),
            _ => None,
        };
        match &entry.settings {
            Some(BlockSettings::Table(table))
            | Some(BlockSettings::Report(ReportBlock { table, .. })) => {
                out.core = match &table.cores {
                    TableCores::Active => None,
                    TableCores::All => Some(t!("orders.all_cores").to_string()),
                    TableCores::Uids(ids) => {
                        let names: Vec<_> = ids.iter().filter_map(|id| resolve(*id)).collect();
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
                        TabKind::Custom => Some(t!("backtest_download.set").to_string()),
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
        .map(|n| Choices::read(entry(n), &resolve))
        .collect();
    let mut bare = twins.iter().any(|n| !is_copy(n));
    let mut used = Vec::new();
    let mut number = 1;
    for (n, choice) in twins.iter().zip(&choices) {
        if !is_copy(n) {
            continue;
        }
        let fields = choice.fields();
        let suffix = fields.iter().enumerate().find_map(|(i, value)| {
            let text = (*value)?;
            (choices.iter().any(|c| c.fields()[i] != Some(text)) && !used.contains(&text))
                .then_some(text)
        });
        let result = if let Some(text) = suffix {
            used.push(text);
            Some(text.to_owned())
        } else if bare {
            number += 1;
            Some(number.to_string())
        } else {
            bare = true;
            None
        };
        if n.as_str() == name {
            return result;
        }
    }
    None
}

#[cfg(test)]
mod tests;
