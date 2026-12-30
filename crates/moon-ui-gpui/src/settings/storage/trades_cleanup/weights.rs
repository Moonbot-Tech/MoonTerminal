//! The tapes' weights and their cleaning by a button (`moon_core::market::tape_weights`), with this
//! terminal's trades for claimants: what they need is what the start's cleaning leaves them
//! ([`super::CleanupContext::claimed`]).

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Task};

use super::CleanupContext;
use crate::Backend;
use moon_core::market::tape_weights::{Cleaned, TAPE_WEIGHTS};

/// A count is asked for and has not begun.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Count what moved, in the background: on opening whatever shows the figures, after a collection
/// was changed, and when `TAPE_WEIGHTS.is_behind()`. Asked while one runs, it is counted once more
/// after it. The answer is `TAPE_WEIGHTS.snapshot()`, and `TAPE_WEIGHTS.revision()` moves with it.
pub(crate) fn recount(backend: &Backend, cx: &App) {
    if ASKED.swap(true, Ordering::AcqRel) {
        return;
    }
    let context = CleanupContext::of(backend);
    cx.background_executor()
        .spawn(async move {
            // It has begun once it reads the claims: what moved before that is in it, and until then
            // it may be waiting for another one, or for a cleaning, to end.
            let counted = TAPE_WEIGHTS.count(&|inventory| {
                ASKED.store(false, Ordering::Release);
                context.trade_claims(inventory)
            });
            ASKED.store(false, Ordering::Release);
            if let Err(error) = counted {
                log::warn!("[x] tapes not weighed: {error:#}");
            }
        })
        .detach();
}

/// Delete what is nobody's now and give the space back, in the background. How far it is, is in
/// `TAPE_WEIGHTS.snapshot()`; it runs to its end whatever becomes of the task's holder that
/// detached it.
///
/// Args:
///     is_counted_first: Count anew before it. The page's button deletes what the figures beside it
///         told; an AI client was shown none, and what came since an older count would stay without a
///         word.
pub(crate) fn clean(
    backend: &Backend,
    is_counted_first: bool,
    cx: &App,
) -> Task<anyhow::Result<Cleaned>> {
    let context = CleanupContext::of(backend);
    cx.background_executor().spawn(async move {
        let claims = |inventory: &_| context.trade_claims(inventory);
        let counted = is_counted_first.then(|| TAPE_WEIGHTS.count(&claims));
        let cleaned = match counted.transpose() {
            Ok(_) => TAPE_WEIGHTS.clean(&claims),
            Err(error) => Err(error),
        };
        if let Err(error) = &cleaned {
            log::warn!("[x] tapes not cleaned: {error:#}");
        }
        cleaned
    })
}
