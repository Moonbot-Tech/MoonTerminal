//! Guarded automation admission at the same serialization point as terminal strategy edits.

use anyhow::{Context, Result, ensure};
use serde_json::json;

use moon_strategy_ops::{
    fields::strat_display_name,
    ops::{delete::DeleteTarget, rebuild_sync},
    view::StrategyView,
};

use super::{LocalStratEdits, MoonClient, PlacementGuard, log_sync};
use crate::automation::start_stop::AwaitedStartStop;
use crate::automation::{Action, Receipt, Submission};

/// Validate current authorization and preview before dispatch; queue success is never execution proof.
///
/// A Trading Start/Stop leaves its request UID in `start_stop`, where the core's receipt on this
/// connection confirms it later.
pub(super) fn execute(
    client: &MoonClient,
    server: &crate::config::ServerConfig,
    request: &Submission,
    strategy_proof: crate::automation::StrategyProofs<'_>,
    placements: &mut PlacementGuard,
    local_edits: &mut LocalStratEdits,
    start_stop: &mut AwaitedStartStop,
) -> Result<Receipt> {
    request.admitted(client)?;
    let check_saved_base = || {
        crate::automation::require_strategy_edit_base(
            &request.action,
            strategy_proof
                .saved
                .is_some_and(|origin| origin.current(client)),
        )
    };
    match &request.action {
        Action::StrategyDelete { id } => {
            check_saved_base()?;
            let snap = client.snapshot().context("no live snapshot")?;
            let row = crate::automation::delete_row(StrategyView::from_strats(snap.strats()), *id)?;
            crate::automation::apply_strategy(
                &mut vec![row.clone()],
                snap.strats().strategy_schema(),
                &request.action,
                &request.expected,
                crate::util::now_unix_ms_i64() as u64,
                strategy_proof
                    .schema
                    .is_some_and(|origin| origin.matches(client, &snap)),
            )?;
            // On a core the feed can bind (it reports an exchange code), a deletion
            // needs a runtime report observed on this very connection, so a retained snapshot
            // the previous connection or process left cannot vouch for "stopped".
            ensure!(
                snap.server_info().exchange_code.is_none()
                    || strategy_proof
                        .runtime
                        .is_some_and(|origin| origin.matches(client, &snap)),
                "awaiting a strategy runtime report for this connection"
            );
            DeleteTarget {
                id: *id,
                name: strat_display_name(row),
                folder_path: row.path.to_string(),
                last_edit_ms: row.last_edit_time().unix_millis(),
            }
            .submit(client, placements, "")?;
            Ok(json!({"status":"submitted","strategy_id":id.to_string(),"execution_confirmed":false}).into())
        }
        Action::StrategyEdit { .. } | Action::StrategyCreate { .. } => {
            check_saved_base()?;
            if matches!(&request.action, Action::StrategyCreate { .. }) {
                let id = crate::automation::ids::parse(&request.expected["id"])?;
                placements.reserve_strategy_ids(crate::strat_db::known_strategy_ids(server.uid));
                ensure!(
                    !placements.reserved_strategy_ids().contains(&id),
                    "strategy ID was already used; preview again"
                );
            }
            let apply_orders = matches!(
                &request.action,
                Action::StrategyEdit {
                    apply_to_orders: true,
                    ..
                }
            );
            let mut outcome = Err(anyhow::anyhow!("strategy snapshot unavailable"));
            let now = super::now_ms() as u64;
            let sync = rebuild_sync(client, placements, None, apply_orders, |full, schema| {
                outcome = check_saved_base().and_then(|()| {
                    crate::automation::apply_strategy(
                        full,
                        schema,
                        &request.action,
                        &request.expected,
                        now,
                        strategy_proof
                            .schema
                            .is_some_and(|origin| origin.current(client)),
                    )
                });
                // The count is the log line's; zero would also tell the caller nothing went.
                outcome.as_ref().map_or(0, |(_, sent)| sent.len())
            });
            log_sync(server.id, "automation", &sync);
            let (_, sent) = outcome?;
            sync.submission
                .context("strategy submission was not queued")?
                .map_err(|error| {
                    anyhow::anyhow!("ActiveLib rejected the strategy submission: {error}")
                })?;
            for revision in &sent {
                local_edits.mark(revision.id);
            }
            let ids: Vec<String> = sent
                .iter()
                .map(|revision| revision.id.to_string())
                .collect();
            Ok(Receipt {
                value: json!({"status":"submitted","strategy_ids":ids,"execution_confirmed":false}),
                admission: None,
                sent,
            })
        }
        _ => {
            let current = crate::automation::preview(client, &request.action, strategy_proof)?;
            ensure!(
                crate::automation::preview_matches(&request.action, &request.expected, &current),
                "state changed since preview"
            );
            request.admitted(client)?;
            if let Action::Trading { running } = request.action {
                let request_uid = crate::automation::submit_trading(client, running)?;
                return Ok(start_stop.sent(request_uid, request.reply.clone()));
            }
            crate::automation::execute(client, &request.action, &request.expected)
        }
    }
}
