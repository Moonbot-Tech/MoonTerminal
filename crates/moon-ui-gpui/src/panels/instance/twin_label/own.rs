//! Resolve twin settings through the current library or the editor's draft.

use super::{Backend, SharedString, TableCores, is_copy, kind_of};
use crate::{
    panels::{instance::own::label, own_button_block, tile::labels},
    shell::own_button::action::Description,
};
use moon_core::config::presets::library::{Figure, OwnBlock, TileView};
use rust_i18n::t;

/// Compare displayed settings in inspector order. A private id never becomes a label.
fn fields(block: &OwnBlock, group: &str, b: &Backend) -> Vec<String> {
    match block {
        OwnBlock::Tile(tile) => {
            let mut fields = vec![labels::figure(&tile.figure)];
            match &tile.figure {
                Figure::Report { period, .. } => fields.push(labels::period(*period)),
                Figure::CoinChange { coin, period } => {
                    fields.push(coin.clone());
                    fields.push(labels::interval(*period));
                }
                _ => {}
            }
            fields.push(match &tile.cores {
                TableCores::Active => t!("dock.twin.active_core").to_string(),
                TableCores::All => t!("orders.all_cores").to_string(),
                TableCores::Uids(ids) => ids
                    .iter()
                    .map(|&id| labels::core(b, id))
                    .collect::<Vec<_>>()
                    .join(", "),
            });
            fields.push(
                match tile.view {
                    TileView::Number => t!("editor.number"),
                    TileView::NumberAndLine => t!("editor.line"),
                }
                .to_string(),
            );
            fields
        }
        OwnBlock::Button(button) => {
            let command = button
                .action
                .and_then(|action| Description::effective(action, group, b))
                .map_or_else(|| t!("own_button.choose").to_string(), |info| info.name);
            let mut fields = vec![command];
            fields.extend(
                own_button_block::icon_choices()
                    .into_iter()
                    .filter(|(icon, _)| *icon == button.icon)
                    .map(|(_, label)| label.into_owned()),
            );
            fields.extend(
                own_button_block::color_choices()
                    .into_iter()
                    .filter(|(color, _)| *color == button.color)
                    .map(|(_, label)| label.into_owned()),
            );
            fields
        }
    }
}

/// Keep distinct captions intact. If several copies share a caption, compare to the
/// bare tab and preceding copies, then number indistinguishable ones in strip order.
pub(crate) fn title<'a>(
    name: &str,
    names: &[String],
    group: &str,
    b: &Backend,
    resolve: impl Fn(&str) -> Option<&'a OwnBlock>,
) -> Option<SharedString> {
    let block = resolve(name)?;
    let base = label(block, group, b);
    if !is_copy(name) {
        return Some(base.into());
    }
    let position = names.iter().position(|v| v == name)?;
    let peers = names
        .iter()
        .enumerate()
        .filter(|(i, n)| (*i < position || !is_copy(n)) && kind_of(n) == Some(block.kind()))
        .filter_map(|(_, n)| resolve(n))
        .filter(|other| label(other, group, b) == base)
        .map(|other| fields(other, group, b))
        .collect::<Vec<_>>();
    if peers.is_empty() {
        return Some(base.into());
    }
    let own = fields(block, group, b);
    let suffix = own
        .iter()
        .enumerate()
        .find(|(i, value)| peers.iter().all(|other| other.get(*i) != Some(*value)))
        .map_or_else(|| (peers.len() + 1).to_string(), |(_, text)| text.clone());
    Some(format!("{base} · {suffix}").into())
}
