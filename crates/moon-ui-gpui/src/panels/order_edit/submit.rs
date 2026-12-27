//! Applying the edited stop groups back to the core through the trade API.

use super::*;

/// Decide whether a group-originated editor may still target its captured core.
///
/// Args:
///     workspace_owned: Whether Auto currently owns the originating group scope.
///     effective_core_ids: Current effective group membership.
///     core: Core captured when the editor opened.
///
/// Returns:
///     `true` for Classic/global authority or while Auto still contains the captured core.
pub(super) fn order_edit_core_is_authorized(
    workspace_owned: bool,
    effective_core_ids: &[CoreId],
    core: CoreId,
) -> bool {
    !workspace_owned || effective_core_ids.contains(&core)
}

/// Validate the trailing percentage before either the price move or stop set can be queued.
/// A disabled field never supplies a percentage, even if it still contains an earlier draft.
pub(super) fn trailing_edit(
    was_on: bool,
    initial: Option<f64>,
    on: bool,
    fixed: bool,
    text: &str,
) -> anyhow::Result<Option<StopGroupEdit>> {
    let level = if on && fixed {
        let text = text.trim();
        let parsed = parse_num(text.strip_suffix('%').unwrap_or(text).trim());
        // A legacy order can still report a positive fixed level. Opening and saving its
        // editor must not silently turn that level into a different trailing percentage.
        if let Some(level) = initial
            && parsed == initial
        {
            return Ok((!was_on).then_some(StopGroupEdit { on, fixed, level }));
        }
        let pct = parsed
            .filter(|v| v.is_finite() && *v != 0.0)
            .ok_or_else(|| anyhow::anyhow!("{}", t!("orders.edit.invalid_ts")))?;
        -pct.abs()
    } else {
        0.0
    };
    let changed = on != was_on || (on && fixed.then_some(level) != initial);
    Ok(changed.then_some(StopGroupEdit { on, fixed, level }))
}

/// Builds and submits edits from the dialog draft. A changed, positive, finite active-leg price is
/// sent through `move_order`; each changed stop group is included in `OrderStopsForm`, while an
/// untouched group remains `None`. `update_order_stops` treats an entirely empty form as a no-op.
/// The move command is queued before the stop form; submission is not atomic, and the first error is
/// returned so the OK handler can keep the dialog open and show a notification. The price belongs to
/// the leg the dialog was opened on: once the order has moved to another one, nothing is submitted. Group-owned
/// editors revalidate current Auto membership once inside the Backend update before either command.
///
/// Args:
///     state: Dialog draft plus originating dispatch authority.
///     cx: Application context used to read inputs and submit through Backend.
///
/// Returns:
///     Success after applicable commands were queued, including a no-op unchanged stop form.
///
/// Errors:
///     Returns a stale-scope refusal or the first session command error.
pub(super) fn apply(state: &Entity<OrderEditState>, cx: &mut App) -> anyhow::Result<()> {
    let (backend, authority_group, core, uid, leg, form, new_price) = {
        let s = state.read(cx);
        let init = s.init;
        let val = |input: &Entity<MoonInputState>| parse_num(&input.read(cx).value());

        // Submit the active-leg price only when it is positive, finite, and meaningfully changed.
        let new_price =
            val(&s.price_input).filter(|p| *p > 0.0 && p.is_finite() && differs(*p, init.price));

        let mut form = OrderStopsForm::default();
        let sl_price = val(&s.sl_input).unwrap_or(0.0);
        if s.sl_on != init.sl_on
            || s.sl_fixed != init.sl_fixed
            || (s.sl_on && s.sl_fixed && differs(sl_price, init.sl_price))
        {
            form.sl = Some(StopGroupEdit {
                on: s.sl_on,
                fixed: s.sl_fixed,
                level: sl_price,
            });
        }
        form.ts = trailing_edit(
            init.ts_on,
            init.ts_pct,
            s.ts_on,
            s.ts_fixed,
            &s.ts_input.read(cx).value(),
        )?;
        let tp_price = val(&s.tp_input).unwrap_or(0.0);
        if s.tp_on != init.tp_on || (s.tp_on && differs(tp_price, init.tp_price)) {
            form.tp = Some(TakeProfitEdit {
                on: s.tp_on,
                price: tp_price,
            });
        }
        let vs_level = val(&s.vstop_input).unwrap_or(0.0);
        let vs_vol = val(&s.vstop_vol_input).unwrap_or(0.0);
        if s.vstop_on != init.vstop_on
            || s.vstop_fixed != init.vstop_fixed
            || (s.vstop_on
                && (differs(vs_level, init.vstop_level) || differs(vs_vol, init.vstop_vol)))
        {
            form.vstop = Some(VStopEdit {
                on: s.vstop_on,
                fixed: s.vstop_fixed,
                level: vs_level,
                vol: vs_vol,
            });
        }
        (
            s.backend.clone(),
            s.authority_group.clone(),
            s.core,
            s.uid,
            (s.row.target, s.row.status.clone()),
            form,
            new_price,
        )
    };

    backend.update(cx, |b, _| -> anyhow::Result<()> {
        if let Some(group) = authority_group.as_deref() {
            let retained = [core];
            let scope = b.effective_workspace_scope(
                group,
                crate::workspace::RetainedCoreScope::Explicit(&retained),
            );
            anyhow::ensure!(
                order_edit_core_is_authorized(scope.is_workspace_owned(), scope.ids(), core),
                "order editor scope changed; reopen it from the current workspace core"
            );
        }
        if let Some(price) = new_price {
            let (order, status) = leg;
            anyhow::ensure!(
                b.session.store().core(core).is_some_and(|data| data
                    .orders
                    .iter()
                    .any(|row| row.uid == uid && row.status == status)),
                "{}",
                t!("chart.order_menu.force_cancel_stale")
            );
            b.session.move_order(core, order, price)?;
        }
        b.session.update_order_stops(core, uid, form)?;
        Ok(())
    })
}
