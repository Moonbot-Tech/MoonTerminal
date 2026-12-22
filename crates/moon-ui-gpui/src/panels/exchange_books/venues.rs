//! Ordered chooser rows retain the venue identity independently of the current group or coin.

use moon_core::config::layout::{BookVenueCaption, BookVenues};
use moon_core::feed::ExchangeId;
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;
use std::collections::HashMap;

use super::adapter::venue_key;
use super::columns::{ChartMarket, ColumnSpec, CoreFacts, Exclusion, VenueKey, eligible_market};

/// A menu row can be edited in every state. Only available rows contribute to the counter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Availability {
    Unknown,
    Available,
    Offline,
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
        let mut venue = CoreVenue::from_id(id);
        if let Some(caption) = prefs.captions.iter().find(|c| &c.key == key) {
            venue.dex.clone_from(&caption.dex);
            venue.reported.clone_from(&caption.reported);
        }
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
            Availability::Available | Availability::Offline
        )
    }
}

/// Preserve canonical core order before applying the user's independent row permutation.
pub(super) fn roster(
    chart: Option<&ChartMarket>,
    facts: &[CoreFacts],
    specs: &[ColumnSpec],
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
            (Some(chart), _) if fact.venue == chart.venue => Availability::Chart,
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
                    .filter(|f| f.workspace_allowed)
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
            let venue = &row.venue;
            if venue.dex.is_empty() && venue.reported.is_empty() {
                continue;
            }
            if let Some(caption) = prefs.captions.iter_mut().find(|c| c.key == row.key) {
                if !venue.dex.is_empty() {
                    caption.dex.clone_from(&venue.dex);
                }
                if !venue.reported.is_empty() {
                    caption.reported.clone_from(&venue.reported);
                }
            } else {
                prefs.captions.push(BookVenueCaption {
                    key: row.key.clone(),
                    dex: venue.dex.clone(),
                    reported: venue.reported.clone(),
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

    /// Count only venues that can show a column on this instrument.
    pub fn count(&self) -> Option<(usize, usize)> {
        let mut shown = 0;
        let mut total = 0;
        for row in self.rows.iter().filter(|r| r.available()) {
            total += 1;
            shown += usize::from(!self.prefs.off.contains(&row.key));
        }
        (total != 0).then_some((shown, total))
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
