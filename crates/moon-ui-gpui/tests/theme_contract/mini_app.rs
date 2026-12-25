//! Source contracts for Mini App owner commands, the report-cache grant, viewer
//! isolation, and the page's label keys.
//!
//! These read the Telegram crate (`moon-tg`) as text, beside the page they serve. Each
//! oracle is the other side of a seam: the page's literal keys against the label
//! table and `locales/<lang>/telegram.<lang>.yml`, and the control-flow text a dropped guard
//! would delete. A string the test itself invented and then found is not an oracle.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::support::{
    assert_locale_key_in_every_language, braced_body, read_chart_src, read_core_src, read_tg_src,
};

/// The Mini App page's directory in `moon-core`.
fn mini_app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../moon-core/src/telegram/web")
}

/// Every ES module of the page (`web/js/**`), concatenated in path order, line endings normalized.
fn read_mini_app_js() -> String {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display()))
        {
            let path = entry.expect("a readable entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "js") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&mini_app_dir().join("js"), &mut files);
    files.sort();
    assert!(files.len() > 20, "the page's modules were not found");
    files
        .iter()
        .map(|path| {
            std::fs::read_to_string(path)
                .expect("a readable module")
                .replace("\r\n", "\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One module of the page, `rel` under `web/js`.
fn read_mini_app_module(rel: &str) -> String {
    read_core_src(&format!("telegram/web/js/{rel}"))
}

/// The page's stylesheets concatenated in the order `index.html` links them (the cascade order),
/// the generated `/theme.css` aside.
fn read_mini_app_css() -> String {
    let html = read_core_src("telegram/web/index.html");
    let needle = "<link rel=\"stylesheet\" href=\"__ASSET_BASE__/";
    let sheets: Vec<String> = html
        .match_indices(needle)
        .map(|(at, _)| {
            let rest = &html[at + needle.len()..];
            rest[..rest.find('"').expect("a quoted href")].to_string()
        })
        .filter(|href| href.starts_with("css/"))
        .collect();
    assert!(sheets.len() > 10, "index.html links too few stylesheets");
    sheets
        .iter()
        .map(|href| read_core_src(&format!("telegram/web/{href}")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Quoted `mini_*` keys in the page's modules that are whole label names.
///
/// A prefix such as `mini_fault_` is concatenated with a runtime kind and is not
/// itself a key. The shell keys are included: the page calls `tr` on them even
/// though they are inserted beside `MINI_LABEL_KEYS`.
fn page_label_keys(js: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut rest = js;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else {
            break;
        };
        let key = &rest[..end];
        rest = &rest[end + 1..];
        if is_whole_mini_key(key) {
            keys.insert(key.to_string());
        }
    }
    keys
}

/// True when `key` is a complete `mini_*` label rather than a concatenated prefix.
fn is_whole_mini_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    key.starts_with("mini_")
        && !key.ends_with('_')
        && first.is_ascii_lowercase()
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        && !key.contains(' ')
}

/// String literals inside one Rust array or match, in source order of appearance.
fn quoted_strings(block: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut rest = block;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else {
            break;
        };
        keys.insert(rest[..end].to_string());
        rest = &rest[end + 1..];
    }
    keys
}

/// The `MINI_LABEL_KEYS` array, and only that array.
fn mini_label_keys(telegram_rs: &str) -> BTreeSet<String> {
    let start = telegram_rs
        .find("const MINI_LABEL_KEYS: &[&str] = &[")
        .expect("moon-tg labels.rs defines MINI_LABEL_KEYS");
    let end = telegram_rs[start..]
        .find("];")
        .expect("MINI_LABEL_KEYS is a closed array");
    quoted_strings(&telegram_rs[start..start + end])
}

/// Label keys inserted by name in `telegram_labels`, outside `MINI_LABEL_KEYS`.
///
/// The three shell strings are composed next to the array. A page key has to be
/// in one of those two places or the WebApp renders an empty string.
fn inserted_mini_keys(telegram_rs: &str) -> BTreeSet<String> {
    let body = braced_body(telegram_rs, "fn telegram_labels(");
    let mut keys = BTreeSet::new();
    let mut rest = body;
    while let Some(marker) = rest.find(".to_string()") {
        let before = &rest[..marker];
        if let Some(close) = before.rfind('"')
            && let Some(open) = before[..close].rfind('"')
        {
            let key = &before[open + 1..close];
            if is_whole_mini_key(key) {
                keys.insert(key.to_string());
            }
        }
        rest = &rest[marker + ".to_string()".len()..];
    }
    keys
}

/// `moon-tg mini_app/mod.rs:mini_owner` must refuse a viewer and a
/// chat with no grant.
///
/// Mutation: the viewer arm returns `Ok(())`. A report viewer can then cancel
/// orders and arm Panic Sell. No grant returning `Ok(())` is the same hole for
/// an unpaired chat that still reached this function.
#[test]
fn mini_owner_rejects_viewer_and_absent_grant() {
    let source = read_tg_src("mini_app/mod.rs");
    let body = braced_body(&source, "fn mini_owner(");
    assert!(
        body.contains("Some(TelegramReportAccess::Viewer(_)) => Err(MiniAppApiError::Forbidden)"),
        "a viewer must be Forbidden before a money command runs"
    );
    assert!(
        body.contains("None => Err(MiniAppApiError::Rejected)"),
        "a chat with no grant must be Rejected before a money command runs"
    );
    assert!(
        !body.contains("Some(TelegramReportAccess::Viewer(_)) => Ok(())"),
        "a viewer arm that returns Ok lets that chat move money"
    );
}

/// `moon-tg control.rs:cancel_order` — the Mini App's cancel and the chat's alike — must refuse
/// an unlisted uid before `session.cancel_order`, and send the leg that answered.
///
/// Mutation: ignore the `shown_leg` miss and send the uid. It then goes to the core even though the
/// open-order list the page showed did not contain it, or held it as an entry that is a take now.
#[test]
fn mini_cancel_unlisted_uid_is_not_sent() {
    let commands = read_tg_src("mini_app/commands.rs");
    assert!(
        braced_body(&commands, "fn mini_cancel_order(").contains("control::cancel_order("),
        "the Mini App's cancel must go through the shared owner command"
    );
    let source = read_tg_src("control.rs");
    let body = braced_body(&source, "fn cancel_order(");
    let listed = body
        .find("= shown_leg(host.session().store(), core, uid, phase) else")
        .expect("cancel must decide from the open order in the phase the page showed");
    let miss = body[listed..]
        .find("return Err(Refusal::NotFound)")
        .map(|offset| listed + offset);
    let send = body.find(".cancel_order(core, order)");
    assert!(
        miss.is_some() && send.is_some() && miss.unwrap() < send.unwrap(),
        "an unlisted uid must return NotFound before session.cancel_order, so nothing is sent"
    );
}

/// `moon-tg control.rs:panic_market`, behind the Mini App's Panic Sell, must refuse a market
/// that is not on that core's open orders, before any toggle.
///
/// Mutation: delete the `order.market == market` miss. Panic Sell is then
/// toggled for a market the page did not list.
#[test]
fn mini_panic_unlisted_market_is_not_sent() {
    let commands = read_tg_src("mini_app/commands.rs");
    assert!(
        braced_body(&commands, "fn mini_panic_sell(").contains("control::panic_market("),
        "the Mini App's Panic Sell must go through the shared owner command"
    );
    let source = read_tg_src("control.rs");
    let body = braced_body(&source, "fn panic_market(");
    let listed = body
        .find("order.market == market")
        .expect("panic must decide from the open-order market");
    let miss = body[listed..]
        .find("return Err(Refusal::NotFound)")
        .map(|offset| listed + offset);
    let toggle = body.find("host.toggle_panic_sell(");
    assert!(
        miss.is_some() && toggle.is_some() && miss.unwrap() < toggle.unwrap(),
        "a market with no order must return NotFound before toggle_panic_sell"
    );
}

/// `moon-tg control.rs:panic_market` must return success without toggling when the market is
/// already in the asked state.
///
/// Mutation: delete the `is_panic_armed(core, market) == on` return. A second
/// tap sends another toggle and flips Panic Sell back off, or on, against the
/// state the page just showed.
#[test]
fn mini_panic_already_armed_does_not_toggle() {
    let source = read_tg_src("control.rs");
    let body = braced_body(&source, "fn panic_market(");
    let already = body
        .find("host.is_panic_armed(core, market) == on")
        .expect("panic must compare the asked state with the armed state");
    let hit = body[already..]
        .find("return Ok(on)")
        .map(|offset| already + offset);
    let toggle = body.find("host.toggle_panic_sell(");
    assert!(
        hit.is_some() && toggle.is_some() && hit.unwrap() < toggle.unwrap(),
        "an already-matching Panic Sell state must return ok before toggle_panic_sell"
    );
}

/// `moon-tg mini_app/reads.rs:mini_report` must serve a cached report
/// only when the cached grant still equals the chat's current grant.
///
/// Mutation: pass `true` instead of `cached.access == access` to `reuse`, or move
/// `reuse`'s `!same_grant` drop below its `Serve`/`Rebuild` returns. A report cached
/// under a wider grant is then served after the chat is narrowed.
#[test]
fn mini_report_cache_requires_same_grant() {
    let source = read_tg_src("mini_app/reads.rs");
    let body = braced_body(&source, "fn mini_report(");
    assert!(
        body.contains("cached.access == access,"),
        "a cache hit must compare the stored grant with the current one"
    );
    let cache = read_tg_src("mini_app/cache.rs");
    let reuse = braced_body(&cache, "fn reuse<");
    let drop = reuse
        .find("if !same_grant {\n        return Reuse::Drop;")
        .expect("another grant must drop the cache");
    let serve = reuse
        .find("Reuse::Serve")
        .expect("reuse serves within the TTL");
    let rebuild = reuse
        .find("Reuse::Rebuild")
        .expect("reuse rebuilds past the TTL");
    assert!(
        drop < serve && drop < rebuild,
        "the grant check must come before any answer from the cache"
    );
}

/// `moon-tg mini_app/mod.rs:visible_cores` must keep an empty viewer list empty.
///
/// Mutation: the viewer arm returns `true` instead of `ids.contains(&session.id)`.
/// A viewer whose grant lists no cores then sees every core's orders, the Cores
/// totals, and status.
#[test]
fn visible_cores_empty_viewer_grant_matches_nothing() {
    let source = read_tg_src("mini_app/mod.rs");
    let body = braced_body(&source, "fn visible_cores(");
    assert!(
        body.contains("TelegramReportAccess::Viewer(ids) => ids.contains(&session.id)"),
        "an empty viewer grant contains no session id, so the filter must use that list"
    );
    assert!(
        !body.contains("TelegramReportAccess::Viewer(_) => true")
            && !body.contains("TelegramReportAccess::Viewer(ids) => true"),
        "a viewer arm that returns true shows every core"
    );
}

/// `moon-tg control.rs:cancel_order` must send through `session.cancel_order`.
///
/// Mutation: replace the `cancel_order(core, order)` call with `Ok(())`. The
/// page reports the order cancelled and the core never receives the cancel.
#[test]
fn mini_cancel_goes_through_session_cancel_order() {
    let source = read_tg_src("control.rs");
    let body = braced_body(&source, "fn cancel_order(");
    assert!(
        body.contains("host.session_mut()") && body.contains(".cancel_order(core, order)"),
        "the owner's cancel must call session.cancel_order"
    );
}

/// `moon-tg control.rs:panic_market` must send through `toggle_panic_sell`.
///
/// Mutation: replace the `host.toggle_panic_sell(..)` call with `true`.
/// The page reports Panic Sell changed and the market's armed state does not.
#[test]
fn mini_panic_goes_through_toggle_panic_sell() {
    let source = read_tg_src("control.rs");
    let body = braced_body(&source, "fn panic_market(");
    assert!(
        body.contains("host.toggle_panic_sell("),
        "Mini App panic must call toggle_panic_sell"
    );
}

/// Every whole `mini_*` literal in the page's modules (`web/js`) must be a key `telegram_labels`
/// puts on the page, and that key must exist in every shipped `locales/<lang>/telegram.<lang>.yml`.
///
/// Shell copy is inserted by name beside `MINI_LABEL_KEYS`; every other literal
/// has to be in the array. Mutation: delete `"mini_cancel"` from
/// `MINI_LABEL_KEYS`. The cancel button then renders as an empty string while
/// the translated strings still exist in the locale files.
#[test]
fn mini_page_literals_are_wired_and_translated() {
    let page = page_label_keys(&read_mini_app_js());
    let telegram_rs = read_tg_src("labels.rs");
    let wired: BTreeSet<String> = mini_label_keys(&telegram_rs)
        .into_iter()
        .chain(inserted_mini_keys(&telegram_rs))
        .collect();
    assert!(
        page.len() >= 10,
        "the page scanner found too few mini label literals to be the WebApp copy"
    );
    assert!(
        page.contains("mini_cancel"),
        "the page must still ask for the cancel label this mutation removes"
    );
    let missing: Vec<&String> = page.difference(&wired).collect();
    assert!(
        missing.is_empty(),
        "page literals missing from MINI_LABEL_KEYS and telegram_labels inserts: {missing:?}"
    );
    for key in &page {
        assert_locale_key_in_every_language("telegram", &format!("telegram.{key}"));
    }
}

/// Ping and CPU units on the cores tab must come from the label map.
///
/// Mutation: put the unit back in the script as `" ms"` or `+ "%"`. Russian
/// then shows the Latin abbreviation, and the percent sign is no longer a
/// locale value the page can resolve.
#[test]
fn mini_core_units_come_from_labels() {
    let js = read_mini_app_js();
    assert!(
        js.contains("\"mini_unit_ms\""),
        "ping must read its unit from mini_unit_ms"
    );
    assert!(
        js.contains("\"mini_unit_pct\""),
        "cpu must read its unit from mini_unit_pct"
    );
    assert!(
        !js.contains("\" ms\""),
        "a hard-coded ms unit bypasses the Russian мс label"
    );
    assert!(
        !js.contains("+ \"%\""),
        "a hard-coded percent sign is not in the label map"
    );
}

/// `mini_app/dto.rs:balance_text` must format through `usd_grouped_cents`.
///
/// The Cores hero, each exchange header, and each core row display this text.
/// Mutation: call `fmt::usd_grouped` again. Those figures go back to one or
/// two decimals (`10 000.0$` beside `170 293.47$`) and the Cores list cannot
/// keep a single width.
#[test]
fn mini_balance_text_uses_fixed_cents() {
    let source = read_tg_src("mini_app/dto.rs");
    let body = braced_body(&source, "fn balance_text(");
    assert!(
        body.contains("fmt::usd_grouped_cents("),
        "Cores hero, exchange totals, and core rows must format through usd_grouped_cents"
    );
    assert!(
        !body.contains("fmt::usd_grouped("),
        "usd_grouped trims the hundredths this tab has to show"
    );
}

/// The day table, balance figures, core names, and Panic Sell button keep the
/// layout the narrow Mini App popup needs.
///
/// The inset is the spacing scale's 16px step (`--sp-4` in `css/tokens.css`).
///
/// Mutation: drop the core row's wrapping override, the day table's 16px cell inset, `.balance-figure`,
/// or `white-space: nowrap` on `.order-actions .cmd`. The day figures meet the card
/// edge, core names lose their tails, balance amounts stay pale, or
/// «Выключить Panic Sell» breaks onto two lines inside the button. Stretching
/// `.order-actions .cmd` with `flex: 1 1 auto` brings back the full-width
/// stacked pair the compact row replaced.
#[test]
fn mini_app_css_keeps_the_narrow_popup_layout() {
    let css = read_mini_app_css();
    assert!(
        css.contains("line-clamp: 2"),
        "a core name must wrap to two lines instead of one ellipsis"
    );
    assert!(
        css.contains(".day-table td {\n    padding: var(--sp-1-75) var(--sp-4);")
            && css.contains("--sp-4: calc(16px * var(--ui-scale));"),
        "the day table must use the card's 16px inner inset (at the Medium scale)"
    );
    assert!(
        css.contains(".balance-figure {\n    color: var(--ink);"),
        "balance amounts must use the Telegram text color"
    );
    assert!(
        braced_body(&css, ".core-sub {").contains("grid-column: 2 / -1;")
            && braced_body(&css, ".core-row .core-name").contains("line-clamp: none;"),
        "the status must span the row below a fully wrapping core name"
    );
    let actions = css
        .split(".order-actions {")
        .nth(1)
        .expect("order actions must have a row rule");
    let row = actions.split('}').next().unwrap_or("");
    assert!(
        row.contains("flex-wrap: nowrap;") && row.contains("justify-content: flex-end;"),
        "cancel and Panic Sell must share one right-aligned row"
    );
    let cmd = css
        .split(".order-actions .cmd {")
        .nth(1)
        .expect("order command buttons must have a rule");
    let body = cmd.split('}').next().unwrap_or("");
    assert!(
        body.contains("min-height: var(--tap);")
            && css.contains("--tap-min: 44px;")
            && css.contains("--tap: calc(var(--tap-min) * max(1, var(--ui-scale)));")
            && body.contains("white-space: nowrap;"),
        "Panic Sell must stay on one line and keep the 44px tap height under a finger (at Medium)"
    );
    assert!(
        !body.contains("flex: 1 1 auto;"),
        "order actions must stay compact instead of stretching across the row"
    );
}

/// `web/js/ui/group.js:ensureCollapse` starts the groups of every pane collapsed: Orders,
/// Strategies and Cores.
///
/// Mutation: restore `collapse[pane][slot] = count > 20 && !problem`, or drop
/// the `collapseUser` skip. Small order groups then open on first paint and on
/// every poll the user has not toggled. Dropping the cores call brings back
/// the wall of open exchange groups the owner asked to fold.
#[test]
fn mini_list_groups_start_collapsed_until_the_user_toggles() {
    let js = read_mini_app_js();
    let ensure = braced_body(&js, "function ensureCollapse(");
    assert!(
        ensure.contains("if (collapseUser[pane][slot]) continue;"),
        "a group the user toggled must keep that choice across a refresh"
    );
    assert!(
        ensure.contains("collapse[pane][slot] = true;"),
        "an untouched group must start collapsed"
    );
    assert!(
        !ensure.contains("count > 20") && !ensure.contains("isProblem"),
        "row count and problems must not decide the default"
    );
    assert!(
        js.contains("ensureCollapse(\"orders\", orders, orderCoreKey, true);")
            && ensure.contains("if (expanded) collapse[pane][slot] = false;")
            && js.contains("ensureCollapse(\"strategies\", withRows, strategyCoreKey);")
            && js.contains("ensureCollapse(\"cores\", cores, null);"),
        "orders open by default while strategies and cores start collapsed"
    );
    assert!(
        js.contains(
            "const TAB_NAMES = [\"report\", \"cores\", \"detects\", \"orders\", \"trades\", \"strategies\", \"chart\", \"settings\"];"
        ),
        "TAB_NAMES must stay the eight panes the page paints"
    );
    let append = braced_body(&js, "function appendGroups(");
    assert!(
        append.contains("var collapsed = !!collapse[pane][slot];"),
        "a group must draw folded exactly when its collapse slot says so"
    );
}

/// Collapsed group headers must keep the summary the open rows used to show.
///
/// Mutation: drop `coreGroupSummary` from the `paintCores` `appendGroups` call,
/// or stop reading `total_text` from that exchange's `per_exchange` row. A
/// collapsed exchange then shows only its name, or the online count without
/// the total the page already received.
///
/// An order group's PnL sums the dollar figures of real orders, shows nothing when
/// none hold a position, and "No value" when a real order has no dollar figure.
/// Mutation: set `known = false` and `break` on the first order
/// without a figure. A core with open positions plus one unfilled order
/// then loses those positions' PnL. Mutation: draw a dash for an unvalued
/// core. The header then shows "—" where a PnL is expected.
#[test]
fn mini_collapsed_groups_carry_their_summary() {
    let js = read_mini_app_js();
    let cores = braced_body(&js, "function coreGroupSummary(");
    assert!(
        cores.contains("\"mini_cores_online\"") && cores.contains("coreProblem("),
        "a core group must say how many are online and mark a faulted group"
    );
    assert!(
        cores.contains("exchangeBalance(") && cores.contains("total_text"),
        "a core group must show that exchange's per_exchange total"
    );
    let paint = braced_body(&js, "function paintCores(");
    assert!(
        paint.contains("coreGroupSummary"),
        "paintCores must pass coreGroupSummary into appendGroups"
    );
    let known = braced_body(&js, "function knownPnl(");
    assert!(
        known.contains("known += 1") && !known.contains("known = false"),
        "an order group must sum every finite PnL, not stop at the first unvalued order"
    );
    let orders = braced_body(&js, "function orderGroupSummary(");
    assert!(
        orders.contains("knownPnl(items)")
            && orders.contains("mini_orders_n_")
            && orders.contains(
                "applyMoney(fig, \"num\", pnl.unvalued ? null : signedDollars(pnl.sum), pnl.sum)"
            )
            && !orders.contains("\\u2014"),
        "an order group labels its count and shows PnL only when some order is valued"
    );
}

/// Balance figures on the Cores page draw through `paintFigure`, which masks them until
/// the eye is pressed. `balanceRevealed` starts false.
///
/// Mutation: call `applyMoney` in place of `paintFigure`. That leaves rows unmasked.
/// The eye would no longer hide the account total, an exchange header, a core balance,
/// or a coin value.
#[test]
fn mini_balance_figures_stay_masked_until_revealed() {
    let js = read_mini_app_js();
    assert!(
        read_mini_app_module("ui/money.js").contains("let balanceRevealed = false;"),
        "balances start hidden"
    );
    for signature in [
        "function coreGroupSummary(",
        "function coresHero(",
        "function coreRow(",
        "function coinLine(",
    ] {
        let body = braced_body(&js, signature);
        assert!(
            body.contains("paintFigure("),
            "{signature} must draw money through paintFigure"
        );
        assert!(
            !body.contains("applyMoney("),
            "{signature}: applyMoney in place of paintFigure leaves rows unmasked"
        );
    }
}

/// The order row's entry-to-mark percent must be the desktop table's figure.
///
/// Mutation: bypass `order_at_mark` in `order_draft`, replace `pnl_at_mark` in
/// the helper, or stop formatting `change_text` with `fmt::signed_pct` in
/// `OrderDraft::render`. The row would lose the desktop table's percent
/// arithmetic or signed formatting.
#[test]
fn mini_order_change_percent_matches_the_desktop_table() {
    let source = read_tg_src("mini_app/dto.rs");
    let body = braced_body(&source, "fn order_draft(");
    assert!(
        body.contains("order_at_mark("),
        "Mini App change percent must use order_at_mark"
    );
    let render = braced_body(&source, "fn render(");
    assert!(
        render.contains("change_text") && render.contains("fmt::signed_pct("),
        "the draft must format change_text with signed_pct"
    );
    let at_mark = braced_body(&source, "fn order_at_mark(");
    assert!(
        at_mark.contains("pnl_at_mark("),
        "the shared mark helper must use pnl_at_mark, the arithmetic behind the desktop table's order_pnl_pct"
    );
    assert!(
        body.contains("change_text:"),
        "the page reads change_text; dropping the field leaves the percent blank"
    );
}

/// Tab and period changes, and a confirmed money command, must use Telegram
/// haptics and the header BackButton, each behind a feature check.
///
/// Mutation: call `HapticFeedback.impactOccurred` or `BackButton.show` without
/// the `typeof` guard. An older Telegram client throws and the command or the
/// tab switch stops.
#[test]
fn mini_telegram_feedback_is_feature_detected() {
    let js = read_mini_app_js();
    assert!(
        js.contains("selectionChanged") && js.contains("impactOccurred(\"medium\")"),
        "tab and period switches use selectionChanged; a sent money command uses a medium impact"
    );
    assert!(
        js.contains("notificationOccurred"),
        "a money command still reports success and error with notificationOccurred"
    );
    assert!(
        js.contains("BackButton") && js.contains("typeof button.show"),
        "the header back button must be feature-detected"
    );
    let css = read_mini_app_css();
    let stamped = ".side-nav .updated:has(b) .age-label";
    let status = ".side-nav .updated:is(.loading, .none, .failed) .age-label";
    assert!(
        braced_body(&css, stamped).contains("display: none;")
            && braced_body(&css, status).contains("display: block;"),
        "the rail may hide the age label beside a timestamp but must keep read status visible"
    );
    let badge = braced_body(&js, "function balanceBadge(");
    assert!(
        badge.contains("state === \"live\"") && badge.contains("return null"),
        "a live balance row must not wear the fresh chip"
    );
}

/// `web/js/tabs/shell.js:loadTab` must keep painted data when a background read fails,
/// except on 401 and 403.
///
/// Mutation: drop `res.status !== 401 && res.status !== 403` from the stale
/// guard. An expired session then keeps showing old rows as if they were fine
/// instead of asking to relaunch. Mutation: call `showError` in place of
/// `showStale` in the stale branch, or forget the data there (`forgetRead`). One 503
/// during the 2 s poll then blanks the Cores or Orders list.
#[test]
fn mini_failed_background_read_keeps_data_but_not_on_auth_failure() {
    let js = read_mini_app_module("tabs/shell.js");
    let load = braced_body(&js, "function loadTab(");
    let failure = braced_body(load, "if (!res.ok || !res.data)");
    let stale = braced_body(failure, "if (silent && hasData[name]");
    let guard = &stale[..stale.find('{').expect("stale branch has a body")];
    assert!(
        guard.contains("res.status !== 401") && guard.contains("res.status !== 403"),
        "401 and 403 must skip the stale branch so the session error is shown: {guard}"
    );
    assert!(
        stale.contains("syncStale(name, res);")
            && stale.contains("return;")
            && braced_body(&js, "function syncStale(").contains("showStale(stale[name],"),
        "a failed background read must show the stale bar and stop there"
    );
    assert!(
        !stale.contains("showError(") && !stale.contains("forgetRead("),
        "the stale branch must keep the painted data"
    );
    let after = &failure[failure.find(stale).expect("stale branch inside failure") + stale.len()..];
    assert!(
        after.contains("forgetRead(name);") && after.contains("showError(paneBody(name)"),
        "every other failure, 401 and 403 included, takes the full error path"
    );
    let store = read_mini_app_module("core/store.js");
    let forget = braced_body(&store, "function forgetRead(");
    assert!(
        forget.contains("hasData[name] = false;"),
        "forgetRead must drop the tab's data, so the next read shows loading"
    );
}

/// `web/js/tabs/shell.js:loadTab` clears the busy flag only for the read that owns it.
///
/// Mutation: replace `if (inFlight[name] === ticket) {` with an unconditional
/// block. A cancelled older read then clears a newer read's flag and spinner,
/// so after a period switch a pull can start a duplicate read.
#[test]
fn mini_stale_read_does_not_clear_a_newer_reads_busy_flag() {
    let js = read_mini_app_module("tabs/shell.js");
    let load = braced_body(&js, "function loadTab(");
    assert!(
        load.contains("inFlight[name] = ticket;"),
        "each read must stamp its own ticket"
    );
    let owned = braced_body(load, "if (inFlight[name] === ticket)");
    assert!(
        owned.contains("inFlight[name] = null;") && owned.contains("setSpinning(false);"),
        "only the owning read clears the flag and stops the spinner"
    );
    assert_eq!(
        load.matches("inFlight[name] = null").count(),
        1,
        "the busy flag must not be cleared outside the ticket check"
    );
}

/// The page must not repaint Settings while the form is dirty or a save is in flight: the
/// shell asks the tab's `holdReads` (Settings answers with `settingsBusy`) before every read.
///
/// Mutation: drop the `holdsReads(...)` guard from `loadTab`, `refreshCurrent`, or
/// `onVisible`, unhook `holdReads: settingsBusy` from `SETTINGS_TAB`, or make `holdsReads`
/// ignore the hook. A background read, a pull to refresh, or a return to the visible page then
/// replaces the form and the unsaved edit is gone. Mutation: make `settingsBusy` return false
/// again. The guards stay in the source and still do nothing, so the same reload wipes the draft.
#[test]
fn mini_settings_draft_is_not_wiped_while_busy() {
    let shell = read_mini_app_module("tabs/shell.js");
    for signature in [
        "function loadTab(",
        "function refreshCurrent(",
        "function onVisible(",
    ] {
        let body = braced_body(&shell, signature);
        assert!(
            body.contains("holdsReads("),
            "{signature} must skip a tab that holds its reads (Settings with a draft or a save)"
        );
    }
    assert!(
        braced_body(&shell, "function holdsReads(").contains("spec.holdReads()"),
        "holdsReads must ask the tab's own hook"
    );
    let js = read_mini_app_module("tabs/settings.js");
    assert!(
        js.contains("holdReads: settingsBusy"),
        "the Settings tab must hold its reads while settingsBusy"
    );
    let busy = braced_body(&js, "function settingsBusy(");
    assert!(
        busy.contains("settingsSaving") && busy.contains("settingsIsDirty()"),
        "settingsBusy must be true while a save is in flight or the form differs from the last loaded settings"
    );
    assert!(
        !busy.contains("return false"),
        "settingsBusy must not stay a stub that always allows a reload"
    );
}

/// The open-PnL figures over a set of orders add dollars of real orders only.
///
/// Mutation: sum `order.pnl` again. That figure is in each market's own quote, so a BTC-quoted
/// order's PnL is added to dollars and the sum is labelled "$"; emulator orders were added too.
#[test]
fn mini_open_pnl_sums_real_orders_in_dollars() {
    let js = read_mini_app_js();
    let body = braced_body(&js, "function knownPnl(");
    assert!(
        body.contains(".pnl_usd"),
        "the order sums must add the dollar value the server converted, not the quote-currency pnl"
    );
    assert!(
        body.contains(".emulator"),
        "emulator orders must stay out of the order sums, as the desktop keeps them apart"
    );
    for caller in ["function orderGroupSummary(", "function ordersSummary("] {
        assert!(
            braced_body(&js, caller).contains("pnl.unvalued"),
            "{caller} must not print a dollar sum that is missing a real order"
        );
    }
}

/// The value of `<name> = <value>;` in `source`, as text: `pub const NAME: f32 = 6.0;` in Rust,
/// `const NAME = 6;` in the page.
fn assigned_number(source: &str, name: &str) -> f64 {
    let at = source
        .find(&format!("{name}:"))
        .or_else(|| source.find(&format!("{name} =")))
        .unwrap_or_else(|| panic!("{name} is not declared"));
    let rest = &source[at..];
    let value = rest
        [rest.find('=').expect("an assignment") + 1..rest.find(';').expect("a semicolon")]
        .trim();
    value
        .parse()
        .unwrap_or_else(|err| panic!("{name} = {value} is not a number: {err}"))
}

/// The Mini App draws a closed deal in the terminal's own sizes: the arrow, the connector's width
/// and the length below which the connector is skipped come from `moon-chart`'s trade marks.
///
/// Mutation: set `DEAL_ARROW_HALF_H` back to the 7 px wedge, or drop the connector skip. The
/// Mini App's deal then stops reading as the terminal's.
#[test]
fn mini_deal_marks_match_the_terminal() {
    let js = read_mini_app_js();
    let marks = read_chart_src("trade_marks.rs");
    for (page, terminal) in [
        ("DEAL_ARROW_HALF_H", "ARROW_HALF_H"),
        ("DEAL_ARROW_HALF_W", "ARROW_HALF_W"),
        ("DEAL_CONNECTOR_W", "CONNECTOR_THICKNESS"),
        ("DEAL_CONNECTOR_MIN", "CONNECTOR_MIN_PX"),
    ] {
        assert_eq!(
            assigned_number(&js, page),
            assigned_number(&marks, terminal),
            "the page's {page} must equal trade_marks.rs {terminal}"
        );
    }
    assert!(
        braced_body(&js, "function dealArrow(").contains("2 * DEAL_ARROW_HALF_H"),
        "the arrow's apex sits on the price and its body hangs a full height away"
    );
    assert!(
        braced_body(&js, "function dealConnects(").contains(">= DEAL_CONNECTOR_MIN"),
        "the connector is skipped only below DEAL_CONNECTOR_MIN"
    );
    let draw_js = read_mini_app_module("chart/draw.js");
    let draw = braced_body(&draw_js, "    draw: function (");
    assert!(
        draw.contains("dealConnects(xa, ya, xb, yb)"),
        "a connector shorter than DEAL_CONNECTOR_MIN must be skipped"
    );
}
