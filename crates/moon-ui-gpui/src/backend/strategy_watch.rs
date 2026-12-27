//! Strategy edit watches and shell toast outcomes.

use crate::Backend;
use moon_core::feed::{
    StrategyEditCursor, StrategyEditOutcome, StrategyEditResult, StrategyFieldChange,
};
use moon_core::session::CoreId;

impl Backend {
    /// Coin-menu edits have no persistent view of their own.
    pub fn watch_strategy_edit(&mut self, core: CoreId, id: u64, coin: String) {
        self.watch_edit(core, id, coin, true);
    }

    /// A control that already displays the edit needs only non-clean outcomes.
    pub(crate) fn watch_strategy_edit_quiet(&mut self, core: CoreId, id: u64, label: String) {
        self.watch_edit(core, id, label, false);
    }

    fn watch_edit(&mut self, core: CoreId, id: u64, coin: String, announce: bool) {
        if let Some(data) = self.session.store().core(core) {
            self.strategy_edit_watches.push(PendingStrategyEditWatch {
                core,
                cursor: data.strategy_edit_cursor(id),
                coin,
                announce,
                timed_out_shown: false,
            });
        }
    }

    /// Each coin keeps its own cursor. Multiple coins can share a single strategy echo.
    pub(crate) fn take_strategy_edit_toasts(&mut self) -> Vec<StrategyEditToast> {
        let mut events = Vec::new();
        let store = self.session.store();
        self.strategy_edit_watches.retain_mut(|watch| {
            let Some(data) = store.core(watch.core) else {
                return false;
            };
            if watch.announce {
                watch.announce = false;
                events.push(StrategyEditToast::Sent {
                    coin: watch.coin.clone(),
                });
            }
            match data.resolve_strategy_edit(watch.cursor) {
                StrategyEditOutcome::Interrupted => false,
                StrategyEditOutcome::Resolved(note) => {
                    match note.result {
                        StrategyEditResult::Confirmed => {}
                        StrategyEditResult::Adjusted => events.push(StrategyEditToast::Adjusted {
                            coin: watch.coin.clone(),
                            changes: note.changes.clone(),
                        }),
                        StrategyEditResult::Superseded => {
                            events.push(StrategyEditToast::Superseded {
                                coin: watch.coin.clone(),
                            })
                        }
                    }
                    false
                }
                StrategyEditOutcome::TimedOut => {
                    if !watch.timed_out_shown {
                        watch.timed_out_shown = true;
                        events.push(StrategyEditToast::TimedOut {
                            coin: watch.coin.clone(),
                        });
                    }
                    true
                }
                StrategyEditOutcome::Pending => true,
            }
        });
        events
    }
}

pub(crate) struct PendingStrategyEditWatch {
    core: CoreId,
    cursor: StrategyEditCursor,
    coin: String,
    announce: bool,
    timed_out_shown: bool,
}

/// One coin-menu strategy-edit outcome ready to become a toast. `Backend` never constructs
/// `MoonNotification` or touches a window -- that stays in `Shell::drain_strategy_edit_toasts`,
/// the only place with window access.
pub(crate) enum StrategyEditToast {
    Sent {
        coin: String,
    },
    Adjusted {
        coin: String,
        changes: Vec<StrategyFieldChange>,
    },
    Superseded {
        coin: String,
    },
    TimedOut {
        coin: String,
    },
}
