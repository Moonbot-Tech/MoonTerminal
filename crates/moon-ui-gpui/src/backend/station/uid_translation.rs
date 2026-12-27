//! Translate payload memberships only through uniquely address-matched core identities.

use std::collections::{BTreeMap, BTreeSet};

use moon_core::config::CoreGroup;
use moon_core::station_api::{Access, ListedCore};
use moon_core::telegram::notify::CoreScope;
use moon_remote::error::StationError;
use moon_remote::station::bot::ChatRules;

use super::cores_sync::{LocalCore, station_uid_for};

/// A payload's proven identity pairs and distinct source cores omitted from its memberships.
pub(crate) struct UidTranslation {
    pairs: Vec<(u64, u64)>,
    missing: BTreeSet<u64>,
}

/// An explicit restriction must survive intact. Omitting its last core would
/// either disable the rule silently or remove the restriction.
pub(super) fn check_rules<'a>(
    chats: impl IntoIterator<Item = (i64, &'a CoreScope)>,
    mut available: impl FnMut(u64) -> bool,
) -> Result<(), StationError> {
    for (chat, scope) in chats {
        if let CoreScope::Only(ids) = scope
            && (ids.is_empty() || ids.iter().any(|&id| !available(id)))
        {
            return Err(StationError::NotifyScope(chat));
        }
    }
    Ok(())
}

impl UidTranslation {
    /// Derive the same unique address matches used by station history requests.
    /// An absent or unsupported listing is an empty mapping, never a numeric fallback.
    pub(crate) fn new(here: &[LocalCore], listing: &[ListedCore]) -> Self {
        Self {
            pairs: here
                .iter()
                .filter_map(|core| {
                    station_uid_for(core.uid, here, listing).map(|uid| (core.uid, uid))
                })
                .collect(),
            missing: BTreeSet::new(),
        }
    }

    /// Replace terminal memberships with station identities, preserving group names and order.
    pub(crate) fn groups_to_station(&mut self, groups: &mut [CoreGroup]) {
        for group in groups {
            group.cores = self.uids(&group.cores, false);
        }
    }

    /// Preserve paired chats and roles while translating every explicit viewer grant.
    /// Empty translated lists continue to grant no data; they never become owner access.
    pub(crate) fn access(&mut self, access: &mut Access, to_terminal: bool) {
        for chat in &mut access.chat_access {
            chat.core_uids = self.uids(&chat.core_uids, to_terminal);
        }
    }

    pub(super) fn matches_local(&self, id: u64) -> bool {
        self.pairs.iter().any(|&(local, _)| id == local)
    }

    pub(super) fn check_return(
        &mut self,
        rows: &BTreeMap<i64, moon_core::station_api::ChatNotifyRow>,
    ) -> Result<(), StationError> {
        check_rules(
            rows.iter()
                .map(|(&chat, row)| (chat, &row.settings.trades.cores)),
            |id| self.uid(id, true).is_some(),
        )
    }

    /// Move each core's delivery history with it. Record IDs alone are not unique.
    pub(super) fn notifications(
        &mut self,
        chats: &mut ChatRules,
        reverse: bool,
    ) -> Result<(), StationError> {
        check_rules(
            chats
                .iter()
                .map(|(&chat, row)| (chat, &row.settings.trades.cores)),
            |id| self.uid(id, reverse).is_some(),
        )?;
        for row in chats.values_mut() {
            if let CoreScope::Only(ids) = &mut row.settings.trades.cores {
                *ids = self.uids(ids, reverse);
            }
            let ledger = &mut row.ledger;
            self.rekey(&mut ledger.seen, reverse);
            self.rekey(&mut ledger.held, reverse);
            self.rekey(&mut ledger.cards, reverse);
            self.rekey(&mut ledger.charts.seen, reverse);
            self.rekey(&mut ledger.charts.held, reverse);
            ledger.down_announced = ledger
                .down_announced
                .iter()
                .filter_map(|&id| self.uid(id, reverse))
                .collect();
        }
        Ok(())
    }

    fn rekey<T>(&mut self, rows: &mut BTreeMap<u64, T>, reverse: bool) {
        *rows = std::mem::take(rows)
            .into_iter()
            .filter_map(|(id, value)| Some((self.uid(id, reverse)?, value)))
            .collect();
    }

    fn uids(&mut self, uids: &[u64], reverse: bool) -> Vec<u64> {
        uids.iter()
            .filter_map(|&id| self.uid(id, reverse))
            .collect()
    }

    /// Drop unknown or ambiguous identities and count each distinct omission once.
    fn uid(&mut self, id: u64, reverse: bool) -> Option<u64> {
        let found = self.pairs.iter().find_map(|&(local, remote)| {
            let (src, dst) = if reverse {
                (remote, local)
            } else {
                (local, remote)
            };
            (src == id).then_some(dst)
        });
        if found.is_none() {
            self.missing.insert(id);
        }
        found
    }

    /// Count distinct omitted source identities across every translated list in the payload.
    pub(crate) fn unmapped(&self) -> usize {
        self.missing.len()
    }
}

#[cfg(test)]
mod tests;
