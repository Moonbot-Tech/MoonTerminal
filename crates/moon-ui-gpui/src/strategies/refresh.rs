//! «Refresh from core»: replace this terminal's copy of a core's strategies with the core's own
//! complete list, without reconnecting (MoonBot 7.72 L7+).
//!
//! The request itself changes nothing on the core, but it throws local work away: drafts and
//! staged checkboxes held by this window, and edits MoonProto still waits on. [`RefreshLoss`]
//! counts them, and the confirmation names the counts; without any, nothing is asked. The drafts
//! named there go only when the core's list has arrived ([`RefreshDrop`]), so a refresh that failed
//! costs the trader nothing. Selection, expansion and scroll are keyed by strategy and folder and
//! are not touched here at all.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{App, Context, Window};
use moon_core::feed::EngineActionResult;
use moon_core::session::store::StrategiesRefreshBlock;
use moon_core::session::{CoreId, CoreStore};
use moon_ui::{MoonNotification, MoonWindowExt as _};
use rust_i18n::t;

use super::logic::selected_folders;
use super::tree::ui::{TreeNote, TreeOp};
use super::{FieldEditKey, Key, StrategiesView};

/// Locale key of the reason a core's refresh is unavailable.
pub(super) fn block_reason_key(block: StrategiesRefreshBlock) -> &'static str {
    match block {
        StrategiesRefreshBlock::NotConnected => "strat.reason_refresh_offline",
        StrategiesRefreshBlock::OldBuild => "strat.reason_refresh_old",
        StrategiesRefreshBlock::Running => "strat.reason_refresh_running",
    }
}

/// Which of the addressed cores can be asked, and why the others cannot.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RefreshPlan {
    /// Cores the action will ask, in the order addressed.
    pub(super) ready: Vec<CoreId>,
    /// How many addressed cores it leaves out.
    pub(super) skipped: usize,
    /// Why the first of them is left out.
    pub(super) block: Option<StrategiesRefreshBlock>,
}

impl RefreshPlan {
    /// Split `cores` by whether each can be asked now.
    pub(super) fn capture(
        cores: &[CoreId],
        block: impl Fn(CoreId) -> Option<StrategiesRefreshBlock>,
    ) -> Self {
        let mut plan = Self {
            ready: Vec::new(),
            skipped: 0,
            block: None,
        };
        for &core in cores {
            match block(core) {
                None => plan.ready.push(core),
                Some(reason) => {
                    plan.skipped += 1;
                    plan.block.get_or_insert(reason);
                }
            }
        }
        plan
    }

    /// What the menu writes beside the action: why it is off, or how many cores it leaves out.
    pub(super) fn hint(&self) -> Option<String> {
        let block = self.block?;
        Some(if self.ready.is_empty() {
            t!(block_reason_key(block)).to_string()
        } else {
            t!("strat.refresh_skipped", n = self.skipped).to_string()
        })
    }
}

/// Unsaved work a refresh throws away, in strategies per kind of work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefreshLoss {
    /// Strategies with field drafts this window has not sent.
    pub(crate) drafts: usize,
    /// Strategies with a staged checkbox this window has not sent.
    pub(crate) checks: usize,
    /// Strategies with an edit sent to the core and not confirmed by it.
    pub(crate) sent: usize,
}

impl RefreshLoss {
    /// Count what the cores addressed stand to lose.
    ///
    /// Args:
    ///     cores: Cores about to be refreshed.
    ///     drafts: The window's unsent field drafts.
    ///     staged: The window's unsent checkbox changes.
    ///     open_edits: How many strategies of a core have an edit the core has not confirmed.
    pub(super) fn capture(
        cores: &[CoreId],
        drafts: &HashMap<FieldEditKey, String>,
        staged: &HashMap<Key, bool>,
        open_edits: impl Fn(CoreId) -> usize,
    ) -> Self {
        Self {
            drafts: drafts
                .keys()
                .filter(|(core, _, _)| cores.contains(core))
                .map(|(core, id, _)| (*core, *id))
                .collect::<HashSet<Key>>()
                .len(),
            checks: staged
                .keys()
                .filter(|(core, _)| cores.contains(core))
                .count(),
            sent: cores.iter().map(|core| open_edits(*core)).sum(),
        }
    }

    /// Whether nothing would be lost, so nothing has to be asked.
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// One line per kind of work that would be lost.
    pub(super) fn lines(&self) -> Vec<String> {
        [
            ("strat.refresh_lost_drafts", self.drafts),
            ("strat.refresh_lost_checks", self.checks),
            ("strat.refresh_lost_sent", self.sent),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(key, n)| t!(key, n = n).to_string())
        .collect()
    }
}

/// One core's refresh under way, with the window's unsent work as it stood when the request left.
///
/// The work is dropped only once the core's list has been adopted, and only where it is still the
/// same: a value typed while the answer was on its way is newer than the trader's consent.
pub(super) struct RefreshDrop {
    core: CoreId,
    /// When the request left: what was sent to the core after it, the answer may not know of.
    asked: Instant,
    /// `CoreData::strategies_refreshed_rev` when the request left; a later value is the answer.
    refreshed_rev: u64,
    drafts: Vec<(FieldEditKey, String)>,
    checks: Vec<(Key, bool)>,
}

impl RefreshDrop {
    /// Remember the window's work on `core`, none included.
    fn capture(
        core: CoreId,
        refreshed_rev: u64,
        drafts: &HashMap<FieldEditKey, String>,
        staged: &HashMap<Key, bool>,
    ) -> Self {
        let drafts = drafts
            .iter()
            .filter(|(key, _)| key.0 == core)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let checks = staged
            .iter()
            .filter(|(key, _)| key.0 == core)
            .map(|(key, value)| (*key, *value))
            .collect();
        Self {
            core,
            asked: Instant::now(),
            refreshed_rev,
            drafts,
            checks,
        }
    }

    /// Settle every remembered core whose refresh has ended.
    ///
    /// An adopted list drops the remembered work; a failed or lost refresh only forgets about it,
    /// leaving the drafts where they are.
    ///
    /// Returns:
    ///     The cores whose own list has arrived, each with when it was asked for.
    fn settle(
        drops: &mut Vec<Self>,
        store: &CoreStore,
        drafts: &mut HashMap<FieldEditKey, String>,
        staged: &mut HashMap<Key, bool>,
    ) -> Vec<(CoreId, Instant)> {
        let mut adopted = Vec::new();
        drops.retain(|drop| {
            let Some(data) = store.core(drop.core) else {
                return false;
            };
            if data.strategies_refreshed_rev == drop.refreshed_rev {
                return data.strategies_refreshing;
            }
            adopted.push((drop.core, drop.asked));
            for (key, value) in &drop.drafts {
                if drafts.get(key) == Some(value) {
                    drafts.remove(key);
                }
            }
            for (key, value) in &drop.checks {
                if staged.get(key) == Some(value) {
                    staged.remove(key);
                }
            }
            false
        });
        adopted
    }
}

/// The notification for one finished refresh, the same from the shell and from this window.
///
/// Args:
///     core: Display name of the core.
///     result: What the request ended with.
pub(crate) fn refresh_note(core: &str, result: &EngineActionResult) -> MoonNotification {
    let action = t!("shell.engine_action.request_strategies_snapshot").to_string();
    if result.success {
        return MoonNotification::success(action)
            .title(t!("shell.engine_toast.ok", core = core).to_string());
    }
    // MoonProto's own endings of a request nobody answered; the core said nothing to quote.
    let unanswered = ["request expired", "timed out", "closed before response"]
        .iter()
        .any(|ending| result.error_msg.contains(ending));
    if unanswered {
        return MoonNotification::warning(t!("strat.refresh_no_answer").to_string())
            .title(format!("{core}: {action}"));
    }
    let error = crate::shell::engine_error_text(&result.error_msg, result.error_code);
    MoonNotification::error(format!("{action}: {error}"))
        .title(t!("shell.engine_toast.fail", core = core).to_string())
        .autohide(false)
}

impl StrategiesView {
    /// Cores a menu opened on `clicked` addresses: every selected core root when it is one of
    /// them, otherwise the clicked core alone.
    pub(super) fn refresh_targets(&self, clicked: CoreId) -> Vec<CoreId> {
        let roots: Vec<CoreId> = selected_folders(self)
            .into_iter()
            .filter(|(_, path)| path.is_empty())
            .map(|(core, _)| core)
            .collect();
        if roots.contains(&clicked) {
            roots
        } else {
            vec![clicked]
        }
    }

    /// Display name of a connected core; empty for one that has just left.
    fn core_name(&self, core: CoreId, cx: &App) -> String {
        self.backend
            .read(cx)
            .session
            .sessions()
            .iter()
            .find(|session| session.id == core)
            .map(|session| session.name.clone())
            .unwrap_or_default()
    }

    /// Split the addressed cores by whether each can be refreshed now.
    pub(super) fn refresh_plan(&self, cores: &[CoreId], cx: &App) -> RefreshPlan {
        let store = self.backend.read(cx).session.store();
        RefreshPlan::capture(cores, |core| match store.core(core) {
            Some(data) => data.strategies_refresh_block(),
            None => Some(StrategiesRefreshBlock::NotConnected),
        })
    }

    /// Refresh `cores`, asking first only when that would throw unsaved work away.
    ///
    /// Args:
    ///     cores: Cores the menu offered.
    ///     window: Window used to present the confirmation or a refusal.
    ///     cx: View context used to read the store and dispatch.
    pub(super) fn request_refresh(
        &mut self,
        cores: Vec<CoreId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loss = {
            let store = self.backend.read(cx).session.store();
            RefreshLoss::capture(&cores, &self.field_edits, &self.staged, |core| {
                store.core(core).map_or(0, |data| data.strategy_edits.len())
            })
        };
        if loss.is_empty() {
            self.send_refresh(&cores, window, cx);
            return;
        }
        let label = match cores.as_slice() {
            [core] => self.core_name(*core, cx),
            many => t!("strat.refresh_cores", n = many.len()).to_string(),
        };
        self.op = Some(TreeOp::ConfirmRefresh {
            cores,
            label,
            loss,
            workspace_generation: self.action_workspace_generation(cx),
        });
        self.open_op_dialog(window, cx);
        cx.notify();
    }

    /// Ask every core in `cores` for its list, each by its own request.
    pub(super) fn send_refresh(
        &mut self,
        cores: &[CoreId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for &core in cores {
            let rev = self
                .backend
                .read(cx)
                .session
                .store()
                .core(core)
                .map_or(0, |data| data.strategies_refreshed_rev);
            let sent = self
                .backend
                .update(cx, |backend, _| backend.session.refresh_strategies(core));
            match sent {
                Ok(()) => self.refresh_drops.push(RefreshDrop::capture(
                    core,
                    rev,
                    &self.field_edits,
                    &self.staged,
                )),
                // The menu offered only cores that could be asked, so this is a link or an
                // earlier request that moved since.
                Err(error) => {
                    log::warn!("refresh strategies from the core failed: {error}");
                    let reason = self
                        .refresh_plan(&[core], cx)
                        .hint()
                        .unwrap_or_else(|| error.to_string());
                    let name = self.core_name(core, cx);
                    window.push_notification(MoonNotification::warning(reason).title(name), cx);
                }
            }
        }
        cx.notify();
    }

    /// Give way to the lists that have arrived: drop the work named in their confirmations (see
    /// [`RefreshDrop`]) and the order this window still draws over the core's own.
    ///
    /// That overlay waits 45 s for a core that dropped a reorder without a word, which is one of
    /// the drifts a refresh is pressed for.
    ///
    /// Returns:
    ///     Whether a list has arrived, so the window has to repaint.
    pub(super) fn settle_refresh_drops(&mut self, store: &CoreStore) -> bool {
        if self.refresh_drops.is_empty() {
            return false;
        }
        let drafts = self.field_edits.len();
        let adopted = RefreshDrop::settle(
            &mut self.refresh_drops,
            store,
            &mut self.field_edits,
            &mut self.staged,
        );
        for (core, asked) in &adopted {
            if self
                .pending_order
                .get(core)
                .is_some_and(|order| order.sent_before(*asked))
            {
                self.pending_order.remove(core);
            }
        }
        if self.field_edits.len() != drafts {
            self.clear_field_editor_cache();
        }
        !adopted.is_empty()
    }

    /// Show the refresh answers here while this window is the active one.
    ///
    /// The shell shows Engine action results only in an active group window, so a refresh pressed
    /// here would answer after the trader had left this window.
    pub(super) fn show_refresh_results(&mut self, cx: &mut Context<Self>) {
        if cx.active_window() != Some(self.window_handle) {
            return;
        }
        let results = self.backend.update(cx, |backend, _| {
            backend.session.take_strategies_refresh_results()
        });
        if results.is_empty() {
            return;
        }
        self.pending_notes.extend(
            results
                .into_iter()
                .map(|(core, result)| TreeNote::Refreshed { core, result }),
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
