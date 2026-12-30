//! Temporary entry bans asked for by an AI client: what is accepted, and what the preview says.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

/// Longest ban accepted, in hours. The core drops a row of 100 days or more without a word.
const MAX_HOURS: u32 = 99 * 24;

/// Most markets one action may name.
const MAX_MARKETS: usize = 50;

/// The delta the settings writer takes: rows to set and rows to drop.
pub(crate) type Delta = (Vec<(String, Duration)>, Vec<String>);

/// What the action asks of the core's list. Only the named markets are touched.
pub(crate) fn delta(markets: &[String], hours: u32) -> Delta {
    if hours == 0 {
        return (Vec::new(), markets.to_vec());
    }
    let span = Duration::from_secs(u64::from(hours) * 3600);
    (
        markets
            .iter()
            .map(|market| (market.clone(), span))
            .collect(),
        Vec::new(),
    )
}

/// Refuse a request the core would drop in silence or that names one market twice.
fn check(markets: &[String], hours: u32) -> Result<()> {
    ensure!(
        (1..=MAX_MARKETS).contains(&markets.len()),
        "name 1..{MAX_MARKETS} markets"
    );
    ensure!(hours <= MAX_HOURS, "hours must be 0..{MAX_HOURS}");
    for (at, market) in markets.iter().enumerate() {
        ensure!(
            !markets[..at]
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(market)),
            "{market} is named twice"
        );
    }
    Ok(())
}

/// Refuse what this core cannot take now. Asked again as the action is sent.
pub(crate) fn admit(client: &moonproto::MoonClient, markets: &[String], hours: u32) -> Result<()> {
    check(markets, hours)?;
    let snapshot = client.snapshot().context("snapshot unavailable")?;
    ensure!(
        snapshot.settings().client_settings.is_some(),
        "the core has not sent its settings yet; retry shortly"
    );
    // A ban on a market the core does not list would be dropped unseen.
    if hours > 0 {
        ensure!(
            snapshot.markets().market_count() > 0,
            "the core's market list has not arrived yet; retry shortly"
        );
        let compact = snapshot.kernel_health().extreme_memory_mode == Some(true);
        for market in markets {
            snapshot.markets().get(market).with_context(|| {
                let unknown = "this core lists no such market; take the name from market_catalogue";
                format!("{market}: {}", super::missing_market(compact, unknown))
            })?;
        }
    }
    Ok(())
}

/// The effect of the action, for the user's review. The time left on a ban is not told here: it
/// runs, and `core_state` section `temp_blacklist` has the deadlines.
///
/// A lift must name a ban the core holds: any other name would send nothing and still read as
/// lifted. Only the preview asks it, for a ban that ends by itself before the send is lifted too.
pub(crate) fn preview(
    client: &moonproto::MoonClient,
    markets: &[String],
    hours: u32,
) -> Result<Value> {
    admit(client, markets, hours)?;
    if hours == 0 {
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        let settings = (snapshot.settings().client_settings.as_ref())
            .context("the core has not sent its settings yet; retry shortly")?;
        for market in markets {
            ensure!(
                crate::feed::temp_blacklist_held(settings, market).is_some(),
                "this core holds no temporary ban on {market}; core_state section temp_blacklist lists them"
            );
        }
    }
    Ok(told(markets, hours))
}

/// The preview's facts, apart from the live client.
fn told(markets: &[String], hours: u32) -> Value {
    let effect = if hours > 0 {
        "No new entries on these markets until the ban runs out; it ends by itself. The core also cancels a standing MoonShot entry there, which can still fill until the exchange confirms. Another strategy's standing entry goes only if that strategy checks its filters after the buy. Open positions stay and are still sold."
    } else {
        "Lifts the ban now: running strategies may enter these markets again at once. The core sets such bans itself too, for example at an exchange limit, so it may not be the user's own."
    };
    json!({"action":{"kind":"temp_blacklist","markets":markets,"hours":hours},"effect":effect,
        "others":"Bans on other markets stay as they are."})
}

#[cfg(test)]
mod tests;
