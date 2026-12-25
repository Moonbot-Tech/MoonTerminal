//! Folding cores that report one exchange account into one contribution to a balance total.
//!
//! Several cores often trade on one account, and each reports the whole account's balance; a
//! plain sum would count that money once per core. This module decides which figures reach the
//! sum. It takes plain values and no GPUI types, so the rule is testable on its own.
//!
//! One account is not always one wallet. A Binance futures account keeps a wallet per currency in
//! Single-Asset mode and one shared wallet in Multi-Assets mode, and a core of MoonBot 7.77 A2 or
//! newer says which ([`ReportedWallet`]). The mode belongs to the account, so the report of
//! one core counted here speaks for the others, an older silent core included; amounts are never
//! compared to guess it. A core outside the scope, or set apart by its own setting, has no say.

use super::{AccountReading, BalanceFigures, BalanceState, ReportedWallet};
use crate::config::TotalMode;
use crate::venue::{AccountMergeKey, Brand};

/// One in-scope core as the fold sees it.
pub struct TotalMember {
    /// Display name, used to explain a fold in the tooltip.
    pub name: String,
    /// The core's balance as a total reads it.
    pub reading: AccountReading,
    /// Which account and wallet the balance is, or `None` when unknown (never merged).
    pub merge: Option<AccountMergeKey>,
    /// The core's persisted total setting.
    pub mode: TotalMode,
}

/// Cores left out of the sum because another core already counts their account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldedGroup {
    /// Name of the core whose reading was counted.
    pub kept: String,
    /// Names of the cores dropped in its favour, in input order.
    pub folded: Vec<String>,
    /// Brand of the shared account, which decides caveats the tooltip must add.
    pub brand: Option<Brand>,
    /// Currency of the shared wallet when the account keeps one per currency, `None` when the
    /// account was counted as a whole.
    pub currency: Option<String>,
}

/// What reaches the sum, and what was left out and why.
pub(crate) struct FoldOutcome {
    /// One reading per independent contribution, in first-seen order.
    pub(crate) rows: Vec<BalanceFigures>,
    /// Account groups where more than one core reported and only one was counted.
    pub(crate) folded: Vec<FoldedGroup>,
    /// Names of the cores the user set to `Exclude`.
    pub(crate) excluded_by_user: Vec<String>,
}

/// Fold the members into independent contributions to the total.
///
/// `Exclude` drops a core entirely; `Separate` or an unknown account keeps it as its own row.
/// `Auto` cores sharing a merge key are one account, in first-seen order, which is one wallet
/// unless its cores report a wallet per currency ([`split_wallets`]). A wallet contributes ONE
/// reading: the usable member (a value-bearing state and finite figures) with the largest total,
/// the earliest on a tie. Cores that did not report their wallet compute it through different
/// formulas, so the readings differ slightly; taking the largest avoids understating the account,
/// and taking one member whole keeps free and total from one consistent reading — a stale choice
/// therefore counts stale. Readings of a REPORTED wallet are one figure and differ only by age, so
/// there a live one goes before a stale one of any size, then a report before a silent core's
/// computation (which may print available funds for an empty wallet), and a reading of some other
/// wallet of the account is no candidate at all ([`reads_wallet`]).
///
/// Only usable members other than the kept one are reported as folded; an unusable member of such
/// a wallet is neither counted nor named. A wallet with no candidate keeps its first member's row
/// as one the total does not have yet, and reports nothing folded.
///
/// Args:
///     members: In-scope cores in display order.
///
/// Returns:
///     The rows to aggregate, the folds made, and the user exclusions.
pub(crate) fn fold_accounts(members: &[TotalMember]) -> FoldOutcome {
    let mut out = FoldOutcome {
        rows: Vec::new(),
        folded: Vec::new(),
        excluded_by_user: Vec::new(),
    };
    // Group slots in first-seen order; a solo member is a group of one.
    let mut groups: Vec<Vec<&TotalMember>> = Vec::new();
    for m in members {
        match (m.mode, &m.merge) {
            (TotalMode::Exclude, _) => out.excluded_by_user.push(m.name.clone()),
            (TotalMode::Separate, _) | (TotalMode::Auto, None) => groups.push(vec![m]),
            (TotalMode::Auto, Some(key)) => {
                let existing = groups
                    .iter_mut()
                    .find(|g| g[0].mode == TotalMode::Auto && g[0].merge.as_ref() == Some(key));
                match existing {
                    Some(g) => g.push(m),
                    None => groups.push(vec![m]),
                }
            }
        }
    }
    for account in groups {
        let mode = account_mode(&account);
        for wallet in split_wallets(account, mode) {
            fold_wallet(&wallet, mode, &mut out);
        }
    }
    out
}

/// How the account keeps its money, as its cores report it.
///
/// The live cores decide: the mode can change while one core is offline, and that core's retained
/// report must not overrule a current one. Among equals `SharedUsd` wins, because for the moment
/// two live cores disagree its figure covers the whole account and nothing is counted twice.
///
/// Args:
///     account: Cores of one account.
///
/// Returns:
///     The reported mode, or `Unknown` when no core reported one.
fn account_mode(account: &[&TotalMember]) -> ReportedWallet {
    let widest = |live_only: bool| {
        account
            .iter()
            .filter(|m| !live_only || m.reading.figures.state.is_current())
            .map(|m| m.reading.wallet)
            .max()
            .unwrap_or_default()
    };
    match widest(true) {
        ReportedWallet::Unknown => widest(false),
        mode => mode,
    }
}

/// Split the cores of one account by the wallet they trade from, in first-seen order.
///
/// Only an account reported as Single-Asset has several: one per base currency. A core whose
/// currency has not arrived stays apart, so the total says it still waits for a wallet that may
/// not be one of the counted ones.
fn split_wallets(account: Vec<&TotalMember>, mode: ReportedWallet) -> Vec<Vec<&TotalMember>> {
    if mode != ReportedWallet::Currency {
        return vec![account];
    }
    let mut wallets: Vec<Vec<&TotalMember>> = Vec::new();
    for m in account {
        let currency = &m.reading.currency;
        let existing = wallets
            .iter_mut()
            .find(|w| !currency.is_empty() && w[0].reading.currency == *currency);
        match existing {
            Some(w) => w.push(m),
            None => wallets.push(vec![m]),
        }
    }
    wallets
}

/// Whether the core's figures are a reading of a wallet kept in `mode`.
///
/// The shared wallet is known only from a core that reports it: the trading balance of a silent
/// core on that account can be a credit balance. A currency wallet is what every core of that
/// currency reads, except one whose retained figures are the shared wallet of an earlier mode.
fn reads_wallet(m: &TotalMember, mode: ReportedWallet) -> bool {
    match mode {
        ReportedWallet::Unknown => true,
        ReportedWallet::Currency => m.reading.wallet != ReportedWallet::SharedUsd,
        ReportedWallet::SharedUsd => m.reading.wallet == ReportedWallet::SharedUsd,
    }
}

/// Add one wallet's contribution, and the cores folded into it, to `out`.
///
/// Args:
///     wallet: Cores trading from the wallet, never empty.
///     mode: How the account keeps its money ([`account_mode`]).
///     out: Outcome the row and the fold are added to.
fn fold_wallet(wallet: &[&TotalMember], mode: ReportedWallet, out: &mut FoldOutcome) {
    let figures = |m: &TotalMember| m.reading.figures;
    let standing = |m: &TotalMember| {
        (
            mode != ReportedWallet::Unknown && figures(m).state.is_current(),
            m.reading.wallet,
        )
    };
    // `max_by` keeps the LAST of equal maxima; reversing keeps the earliest instead.
    let best = wallet
        .iter()
        .rev()
        .filter(|m| figures(m).usable() && reads_wallet(m, mode))
        .max_by(|a, b| {
            standing(a)
                .cmp(&standing(b))
                .then(figures(a).total.total_cmp(&figures(b).total))
        });
    let Some(best) = best else {
        let mut row = figures(wallet[0]);
        if row.usable() {
            // A good figure, but of another wallet: this one has not been read yet.
            row.state = BalanceState::Awaiting;
        }
        out.rows.push(row);
        return;
    };
    out.rows.push(figures(best));
    // Only usable members were folded into the kept reading; an unusable one contributed
    // nothing either way, so naming it as "counted elsewhere" would misstate its account.
    let folded: Vec<String> = wallet
        .iter()
        .filter(|m| figures(m).usable() && !std::ptr::eq(**m, *best))
        .map(|m| m.name.clone())
        .collect();
    if !folded.is_empty() {
        out.folded.push(FoldedGroup {
            kept: best.name.clone(),
            folded,
            brand: best.merge.as_ref().map(AccountMergeKey::brand),
            currency: (mode == ReportedWallet::Currency).then(|| best.reading.currency.clone()),
        });
    }
}

#[cfg(test)]
mod tests;
