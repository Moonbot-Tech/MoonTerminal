//! Ordered chooser rows retain the venue identity independently of the current group or coin.

use moon_core::config::ServerConfig;
use moon_core::config::layout::{BookCore, BookVenueCaption, BookVenues};
use moon_core::feed::ExchangeId;
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;
use moon_core::venue::caption::WireCaption;
use std::collections::{HashMap, HashSet};

use super::access::CoreAccess;
use super::adapter::venue_key;
use super::columns::{ChartMarket, ColumnSpec, CoreFacts, Exclusion, VenueKey, eligible_market};

/// A menu row can be edited in every state. Only available rows can be shown as columns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Availability {
    Unknown,
    Available,
    Offline,
    /// Connected, but the book has stopped changing.
    Quiet,
    Chart,
    Gone,
    Hidden,
    Unlisted,
    Excluded(Exclusion),
}

/// Keep the raw venue until render so changing language refreshes every caption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VenueRow {
    pub key: VenueKey,
    pub venue: CoreVenue,
    pub names: Vec<String>,
    pub availability: Availability,
}

impl VenueRow {
    /// Keep the directory brand localized, restoring only the parts unique to the wire.
    fn missing(key: &VenueKey, prefs: &BookVenues) -> Self {
        let id = key
            .exchange
            .split_once(':')
            .and_then(|(code, dex)| {
                Some(ExchangeId {
                    code: code.parse().ok()?,
                    dex: dex.parse().ok()?,
                })
            })
            .unwrap_or_else(|| ExchangeId::new(0));
        let venue = prefs
            .captions
            .iter()
            .find(|c| &c.key == key)
            .map_or_else(|| CoreVenue::from_id(id), |entry| entry.caption.restore(id));
        Self {
            key: key.clone(),
            venue,
            names: vec![],
            availability: Availability::Gone,
        }
    }

    /// The chart and missing listings are configurable, but have no column on this coin.
    pub fn available(&self) -> bool {
        matches!(
            self.availability,
            Availability::Available | Availability::Offline | Availability::Quiet
        )
    }
}

/// The saved core choices that still name a configured core. The rest wait in the layout for
/// their core to return.
pub(super) fn picks(saved: &[BookCore], servers: &[ServerConfig]) -> HashMap<VenueKey, CoreId> {
    saved
        .iter()
        .filter_map(|pick| {
            let server = servers.iter().find(|s| s.uid == pick.core_uid)?;
            Some((pick.venue.clone(), server.id))
        })
        .collect()
}

/// Preserve canonical core order before applying the user's independent row permutation.
pub(super) fn roster(
    chart: Option<&ChartMarket>,
    facts: &[CoreFacts],
    specs: &[ColumnSpec],
    at_charts: &HashSet<VenueKey>,
    venues: &HashMap<CoreId, CoreVenue>,
    hidden: impl Fn(CoreId) -> bool,
) -> Vec<VenueRow> {
    let mut rows = Vec::new();
    for fact in facts {
        if rows.iter().any(|r: &VenueRow| r.key == fact.venue) {
            continue;
        }
        let Some(venue) = venues.get(&fact.core) else {
            continue;
        };
        let members = || facts.iter().filter(|f| f.venue == fact.venue);
        let spec = specs.iter().find(|c| c.venue == fact.venue);
        let availability = match (chart, spec) {
            (None, _) => Availability::Unknown,
            (Some(_), _) if at_charts.contains(&fact.venue) => Availability::Chart,
            (_, Some(column)) => {
                if column.market.is_none() && !column.loading {
                    Availability::Unlisted
                } else if members().any(|f| column.cores.contains(&f.core) && f.connected) {
                    Availability::Available
                } else {
                    Availability::Offline
                }
            }
            (_, None) if members().any(|f| hidden(f.core)) => Availability::Hidden,
            (Some(chart), None) => Availability::Excluded(
                members()
                    .filter(|f| f.access != CoreAccess::None)
                    .find_map(|f| eligible_market(chart, f).err())
                    .unwrap_or(Exclusion::Workspace),
            ),
        };
        let names = members()
            .filter(|f| spec.is_none_or(|s| s.cores.contains(&f.core)))
            .map(|f| f.name.clone())
            .collect();
        rows.push(VenueRow {
            key: venue_key(venue),
            venue: venue.clone(),
            names,
            availability,
        });
    }
    rows
}

/// One set of choices and its live projection for this panel. The order also includes absent rows.
#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Chooser {
    pub rows: Vec<VenueRow>,
    pub prefs: BookVenues,
}

impl Chooser {
    /// Start with the saved order and append newly discovered keys in directory order.
    pub fn project(live: &[VenueRow], saved: Option<&BookVenues>) -> Self {
        let mut prefs = saved.cloned().unwrap_or_default();
        prefs.discover(live.iter().map(|r| r.key.clone()));
        for row in live {
            let Some(caption) = WireCaption::capture(&row.venue) else {
                continue;
            };
            if let Some(entry) = prefs.captions.iter_mut().find(|c| c.key == row.key) {
                entry.caption = caption;
            } else {
                prefs.captions.push(BookVenueCaption {
                    key: row.key.clone(),
                    caption,
                });
            }
        }
        let rows = prefs
            .order
            .iter()
            .map(|key| {
                live.iter()
                    .find(|r| &r.key == key)
                    .cloned()
                    .unwrap_or_else(|| VenueRow::missing(key, &prefs))
            })
            .collect();
        Self { rows, prefs }
    }

    /// Only extend an explicit preference. Identities arrive independently at startup,
    /// so writing a default order here would freeze the network's arrival order.
    pub fn remember_new(&self, saved: &mut Option<BookVenues>) -> bool {
        if let Some(prefs) = saved
            && *prefs != self.prefs
        {
            prefs.clone_from(&self.prefs);
            return true;
        }
        false
    }

    /// Count displayed columns against every venue the user sees in the chooser.
    pub fn count(&self) -> Option<(usize, usize)> {
        let shown = self
            .rows
            .iter()
            .filter(|row| row.available() && !self.prefs.off.contains(&row.key))
            .count();
        (!self.rows.is_empty()).then_some((shown, self.rows.len()))
    }
}

/// Stable keys make actions safe if another panel reordered the menu between press and release.
#[derive(Clone, Debug)]
pub(super) enum Edit {
    Toggle(VenueKey),
    Step(VenueKey, isize),
    Drop(VenueKey, VenueKey, bool),
    Reset,
}

/// Compare in window coordinates so a scrolled row still splits at its own midpoint.
pub(super) fn after_midpoint(top: f32, height: f32, y: f32) -> bool {
    y >= top + height * 0.5
}

/// Apply one change against the latest global preference. Reset does not forget missing venues.
pub(super) fn edit(prefs: &mut BookVenues, action: Edit, live: &[VenueRow]) {
    let keys = &mut prefs.order;
    let index = |key: &VenueKey| keys.iter().position(|k| k == key);
    match action {
        Edit::Toggle(key) => {
            if let Some(i) = prefs.off.iter().position(|k| k == &key) {
                prefs.off.remove(i);
            } else if keys.contains(&key) {
                prefs.off.push(key);
            }
        }
        Edit::Step(key, delta) => {
            if let Some(i) = index(&key)
                && let Some(j) = i.checked_add_signed(delta)
                && j < keys.len()
            {
                keys.swap(i, j);
            }
        }
        Edit::Drop(key, target, after) => {
            if key != target
                && let (Some(i), Some(j)) = (index(&key), index(&target))
            {
                let key = keys.remove(i);
                keys.insert(j - usize::from(i < j) + usize::from(after), key);
            }
        }
        Edit::Reset => {
            // Use the same directory ranking as the core menu, including currently absent rows.
            let all = Chooser::project(live, Some(prefs));
            let sections = moon_core::session::core_order::exchange_sections(
                all.rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| (i, Some(&row.venue))),
            );
            prefs.order = sections
                .into_iter()
                .flat_map(|(_, indices)| indices)
                .map(|i| all.rows[i].key.clone())
                .collect();
            prefs.off.clear();
        }
    }
}

#[cfg(test)]
mod tests;
