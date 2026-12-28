//! Keep tree and tuner name reservations together until the saved copy is known.
//! Only the submitting view consumes its results. Closing it cancels all follow-up actions.
use super::tree::ui::{CutFollowUp, TreeNote};
use super::{Backend, CoreId, CoreStore};
use gpui::EntityId;
use moon_core::feed::{CreatedStrategy, NewStrategySpec};
use moon_strategy_ops::{names::STRATEGY_NAME_FIELD, ops::create::CreateOutcome};
use rust_i18n::t;
use std::time::{Duration, Instant};

const ECHO_WINDOW: Duration = Duration::from_secs(45);

pub(super) fn connection(store: &CoreStore, core: CoreId) -> Option<(u64, u64)> {
    let data = store.core(core)?;
    (data.status == moon_core::feed::ConnStatus::Ready)
        .then(|| (data.operation_incarnation(), data.conn_epoch))
}

/// A create accepted by the command queue. The ID and omissions come back from the feed,
/// then the saved result arrives on the ordinary strategy stream.
pub(crate) struct PendingCreate {
    pub(crate) dst: CoreId,
    owner: EntityId,
    connection: (u64, u64),
    pub(crate) group: Option<String>,
    pub(crate) names: Vec<String>,
    pub(crate) select: bool,
    pub(crate) cut: Option<CutFollowUp>,
    pub(crate) checks: Vec<usize>,
    sent: Instant,
    reply: std::sync::mpsc::Receiver<CreateOutcome>,
    batch: Option<CreateOutcome>,
    seen: Option<(u64, u64)>,
}

impl PendingCreate {
    /// The command reply identifies the new rows. Only the subsequent strategy echo verifies them.
    fn poll(&mut self, store: &CoreStore) -> Result<Option<Vec<CreatedStrategy>>, TreeNote> {
        let lost = self.sent.elapsed() >= ECHO_WINDOW
            || connection(store, self.dst) != Some(self.connection);
        if self.batch.is_none() {
            self.batch = match self.reply.try_recv() {
                Ok(batch) => Some(batch),
                Err(std::sync::mpsc::TryRecvError::Empty) if !lost => return Ok(None),
                Err(_) => None,
            };
        }
        let Some(batch) = self.batch.as_ref().filter(|_| !lost) else {
            let size_unit = self.batch.as_ref().is_some_and(|batch| {
                batch
                    .refusals
                    .iter()
                    .flat_map(|r| &r.fields)
                    .any(|f| f.name.eq_ignore_ascii_case("OrderSizePercent"))
            });
            return Err(self.issue(&self.names, size_unit));
        };
        let data = store.core(self.dst).expect("checked connection");
        let rev = (data.strategy_edit_note_rev, data.strategies_rev);
        if self.seen.replace(rev) == Some(rev) {
            return Ok(None);
        }
        Ok(data.created_strategies(batch))
    }

    fn issue(&self, names: &[String], size_unit: bool) -> TreeNote {
        let core = moon_core::feed::core_label(self.dst);
        log::warn!(
            "{core}: {} incomplete or unconfirmed strategies",
            names.len()
        );
        let mut rows = format!(
            "{} — {}",
            core.identity(),
            names[..names.len().min(3)].join(", ")
        );
        if names.len() > 3 {
            rows.push_str(&format!(" +{}", names.len() - 3));
        }
        TreeNote::CopyIncomplete {
            rows,
            size_unit,
            cut: self.cut.is_some(),
        }
    }
}

impl Backend {
    /// Live rows already reserve their names. Include submissions made by either window.
    pub(crate) fn pending_strategy_names(&self, core: CoreId) -> Vec<String> {
        self.pending_creates
            .borrow()
            .iter()
            .filter(|p| p.dst == core)
            .flat_map(|p| p.names.iter().cloned())
            .collect()
    }
    pub(crate) fn submit_creations(
        &self,
        owner: EntityId,
        core: CoreId,
        specs: Vec<NewStrategySpec>,
        select: bool,
        cut: Option<CutFollowUp>,
        checks: Vec<usize>,
    ) -> anyhow::Result<usize> {
        let connection = connection(self.session.store(), core)
            .ok_or_else(|| anyhow::anyhow!(t!("analytics.purge.gate_offline").to_string()))?;
        let names: Vec<_> = specs
            .iter()
            .map(|spec| {
                spec.fields
                    .iter()
                    .find(|(key, _)| key == STRATEGY_NAME_FIELD)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_default()
            })
            .collect();
        let n = names.len();
        let reply = self.session.create_strategies(core, specs)?;

        if select {
            self.cancel_create_selection();
        }
        self.pending_creates.borrow_mut().push(PendingCreate {
            owner,
            dst: core,
            connection,
            group: self.singleton_workspace().map(|w| w.group),
            names,
            select,
            cut,
            checks,
            sent: Instant::now(),
            reply,
            batch: None,
            seen: None,
        });
        Ok(n)
    }

    /// A quiet destination still reaches the deadline on ordinary backend notifications.
    pub(crate) fn take_creations(
        &self,
        owner: EntityId,
        notes: &mut Vec<TreeNote>,
    ) -> Vec<(PendingCreate, Vec<CreatedStrategy>)> {
        let mut pending = self.pending_creates.borrow_mut();
        let mut ready = Vec::new();
        let mut i = 0;
        while i < pending.len() {
            if pending[i].owner != owner {
                i += 1;
                continue;
            }
            let echoes = match pending[i].poll(self.session.store()) {
                Ok(None) => {
                    i += 1;
                    continue;
                }
                Ok(Some(echoes)) => echoes,
                Err(note) => {
                    notes.push(note);
                    pending.remove(i);
                    continue;
                }
            };
            let pending = pending.remove(i);
            let mut incomplete = Vec::new();
            let mut size_unit = false;
            for (name, echo) in pending.names.iter().zip(&echoes) {
                if let CreatedStrategy::Unverified(fields) = echo {
                    size_unit |= fields
                        .iter()
                        .any(|key| key.eq_ignore_ascii_case("OrderSizePercent"));
                    incomplete.push(if fields.is_empty() {
                        name.clone()
                    } else {
                        format!("{name} ({})", fields.join(", "))
                    });
                }
            }
            if !incomplete.is_empty() {
                notes.push(pending.issue(&incomplete, size_unit));
            }

            ready.push((pending, echoes));
        }
        ready
    }
    pub(crate) fn cancel_create_selection(&self) {
        for old in self.pending_creates.borrow_mut().iter_mut() {
            old.select = false;
        }
    }
    pub(crate) fn cancel_creations(&self, owner: EntityId) {
        self.pending_creates
            .borrow_mut()
            .retain(|p| p.owner != owner);
    }
}
