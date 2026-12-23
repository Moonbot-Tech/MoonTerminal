//! Localized rich reports over the same snapshot, time axis, and money reader as Report.
use crate::t;
use jiff::tz::TimeZone;
use moon_core::db::{CoreNamesExt, ReportFilterExt};
use moon_core::session::core_order::{self, CoreOrder};
use moon_core::{
    config::{
        CoreGroup, ReportLayout, telegram_access::TelegramReportAccess, telegram_menu::ReportBasis,
    },
    db::{self, QuoteBreakdown, ReportAxisLoad, ReportFilter, RowScope},
    telegram::{
        report::{ReportRequest, ReportScope},
        runtime::Response,
    },
    util::display_time,
};
use std::collections::BTreeSet;
use std::sync::mpsc::SyncSender;

use crate::mini_app::read_clock::ReadClock;
use crate::notify::trades::ClosedTrade;

use crate::labels::{answer, navigation_keyboard, section_label};
use crate::{HostKind, TgHost};
use moon_core::telegram::api::ReplyMarkup;

mod drill;
mod paging;
mod render;
mod sections;

pub(crate) use render::{escape, help, rich_message_fits};
use render::{render, report_html};

/// One report row, retaining core identity because archived names can be reused.
#[derive(Clone, Debug)]
pub(super) enum Row {
    /// An exchange, group summary, core or day, with its money and a UID only for a core.
    Line(Option<u64>, String, QuoteBreakdown),
    /// A core listed under an earlier group; Details includes it once on each page.
    Repeat(Option<u64>, String, QuoteBreakdown),
    /// A saved core group's header above its cores, or the header of the cores in none, with the
    /// group's own total: the database's sum over its cores.
    Group(String, QuoteBreakdown),
}

impl Row {
    /// The row's name or group header.
    #[cfg(test)]
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Line(_, name, _) | Self::Repeat(_, name, _) | Self::Group(name, _) => name,
        }
    }

    /// The row's money.
    pub(super) fn total(&self) -> &QuoteBreakdown {
        match self {
            Self::Line(_, _, total) | Self::Repeat(_, _, total) | Self::Group(_, total) => total,
        }
    }
}

/// A complete page plus a full-period total, all read in one SQLite snapshot.
#[derive(Clone)]
struct Page {
    request: ReportRequest,
    from: i64,
    to: i64,
    zone: TimeZone,
    total: QuoteBreakdown,
    rows: Vec<Row>,
    pages: usize,
    drilldowns: Vec<(String, ReportScope)>,
    scope_label: Option<String>,
    /// Which timestamp the period was read on.
    basis: ReportBasis,
    /// Saved appearance used by rendering and fit probes.
    layout: ReportLayout,
    /// Cores the chat may see, whose trades the totals can include.
    cores: Vec<u64>,
    /// An automatic report's own title and zone, which head the table in place of the view.
    caption: Option<AutoCaption>,
    /// Exchange summary or ranked roster, absent in the existing global views.
    exchange: Option<drill::Exchange>,
    /// Groups were selected but none have reached this host; show a note and only the total.
    groups_missing: bool,
}

/// Build a synthetic local-day table through the production layout walk, without reading storage.
pub(crate) fn preview_table(layout: &ReportLayout) -> crate::preview::PreviewTable {
    use moon_core::db::{EntrySpend, QuoteCurrency, QuoteSpend, UsdtTotal, ValuationCoverage};
    let money = |profit: f64, volume: f64, orders: i64| {
        let mut total = QuoteBreakdown::from_groups([(Some(1), profit, orders)]);
        total.entry_spend = EntrySpend {
            totals: vec![QuoteSpend {
                currency: QuoteCurrency::usdt(),
                spent: volume,
                profit,
                orders,
            }],
            counted_orders: orders,
            ..Default::default()
        };
        total.traded_volume.usdt = Some(volume);
        total.valuation = Some(ValuationCoverage {
            eligible_orders: orders,
            valued_orders: orders,
            unavailable_orders: 0,
            usdt: Some(UsdtTotal {
                profit,
                spent: Some(volume),
            }),
        });
        total
    };
    let now = crate::preview::sample_clock();
    let zone = TimeZone::UTC;
    // The UTC midnight of the synthetic clock's date: whole days of the UTC axis.
    let from = now.as_second().div_euclid(86_400) * 86_400;
    let page = Page {
        request: ReportRequest::new(moon_core::telegram::report::Period::Today, false),
        from,
        to: now.as_second(),
        zone,
        total: money(12.40, 250.0, 2),
        rows: vec![
            Row::Group("Margo".into(), money(12.40, 250.0, 2)),
            Row::Line(Some(1), "Binance-2".into(), money(8.40, 150.0, 1)),
            Row::Line(Some(2), "Spot-7".into(), money(4.0, 100.0, 1)),
        ],
        pages: 1,
        drilldowns: vec![],
        scope_label: None,
        basis: ReportBasis::Close,
        layout: layout.sanitized(),
        cores: vec![],
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    render::preview_table(&page)
}

/// What an automatic report names itself by: `📊 Today` and the zone its period is in (`UTC+3`).
#[derive(Clone, Debug)]
pub(crate) struct AutoCaption {
    pub(crate) title: String,
    pub(crate) zone: String,
}

/// Read off the owner thread and recheck the saved chat authorization before returning any money.
///
/// A request whose view the chat did not pick follows its saved mode, then the bot default; one that does
/// not carry its basis yet is read on the bot's `period_basis`, using its sanitized layout.
pub(crate) fn telegram_report(
    host: &mut dyn TgHost,
    chat: i64,
    request: ReportRequest,
    reply: SyncSender<Response>,
) {
    let Some(access) = host.config().telegram.report_access(chat) else {
        answer(&reply, t!("telegram.refusal").to_string());
        return;
    };
    let owner = access == TelegramReportAccess::Owner;
    let request = match chat_request(host, chat, request) {
        Ok(request) => request,
        Err(()) => {
            answer(&reply, t!("telegram.settings.not_saved").to_string());
            return;
        }
    };
    let bot = &host.config().telegram.bot;
    // A page's own buttons carry the basis it was read on; a fresh request takes the bot's.
    let basis = request.basis.unwrap_or(bot.period_basis);
    let layout = bot.message_layout.report.sanitized();
    let navigation = navigation_keyboard(host.kind(), owner, &host.config().telegram);
    if matches!(&access, TelegramReportAccess::Viewer(ids) if ids.is_empty()) {
        report_notice(
            &reply,
            t!("telegram.access_no_cores").to_string(),
            navigation,
        );
        return;
    }
    if host.state().report_pending {
        report_notice(&reply, t!("telegram.report_busy").to_string(), navigation);
        return;
    }
    let zone = host.report_zone();
    let now = moon_core::util::time::now_unix_secs() as i64;
    let Some((from, to)) = request.bounds(now, &zone) else {
        report_notice(&reply, crate::labels::report_help(host.kind()), navigation);
        return;
    };
    let order = CoreOrder::new(host.config());
    let names = db::CoreNames::from_servers(&host.config().servers);
    let venues = host.session().core_venues().clone();
    let groups = host.report_groups();
    let host_kind = host.kind();
    let read_access = access.clone();
    host.state_mut().report_pending = true;
    host.spawn(Box::new(move || {
        let result = read_page(
            request,
            from,
            to,
            &zone,
            basis,
            layout,
            order,
            names,
            venues,
            read_access,
            groups,
            host_kind,
        );
        Box::new(move |host: &mut dyn TgHost| {
            host.state_mut().report_pending = false;
            if host.config().telegram.report_access(chat).as_ref() != Some(&access) {
                answer(&reply, t!("telegram.refusal").to_string());
                return;
            }
            // The navigation as it is now: the menu may have changed during the read.
            let navigation = navigation_keyboard(host.kind(), owner, &host.config().telegram);
            match result {
                Ok(page) => {
                    let _ = reply.try_send(render(&page, host.kind(), navigation));
                }
                Err(_) => {
                    report_notice(&reply, t!("telegram.report_failed").to_string(), navigation)
                }
            }
        })
    }));
}

/// Resolve a period's per-chat mode or atomically save an explicit view switch.
/// A failed save leaves the prior preference intact and refuses the switch.
fn chat_request(
    host: &dyn TgHost,
    chat: i64,
    mut request: ReportRequest,
) -> Result<ReportRequest, ()> {
    use moon_core::config::telegram_menu::ReportView;
    let fallback = host.config().telegram.bot.report_view;
    let store = crate::notify::tick::current_store(host);
    if request.select_view {
        let view = if request.by_exchange {
            ReportView::Exchanges
        } else if request.by_group {
            ReportView::Groups
        } else {
            ReportView::Cores
        };
        let store = store.ok_or(())?;
        let mut guard = crate::notify::tick::lock_store(&store);
        if guard.file.chats.get(&chat).and_then(|row| row.report_view) != Some(view) {
            guard
                .update(|file| file.chats.entry(chat).or_default().report_view = Some(view))
                .map_err(|error| {
                    log::warn!("telegram report view not saved for chat {chat}: {error}");
                })?;
        }
        request.select_view = false;
        request.view_mode = Some(view);
        Ok(request)
    } else {
        let view = store
            .and_then(|store| {
                crate::notify::tick::lock_store(&store)
                    .file
                    .chats
                    .get(&chat)
                    .and_then(|row| row.report_view)
            })
            .unwrap_or(fallback);
        // Before `p`, period menus baked in e/c without a frozen window. Rendered report
        // navigation carries a window, so only these fresh, unscoped period choices migrate.
        if request.window.is_none()
            && request.scope == ReportScope::All
            && request.page == 0
            && !request.exchanges_open
            && !request.daily
            && !request.by_group
        {
            request.follow_view = true;
        }
        let mut request = request.resolve_view(view);
        request.view_mode = Some(view);
        Ok(request)
    }
}

/// A report notice exposes navigation limited to the admission grant, including on /start.
fn report_notice(reply: &SyncSender<Response>, text: String, navigation: ReplyMarkup) {
    let _ = reply.try_send(Response::Text {
        text,
        keyboard: Some(navigation),
    });
}

/// Read visible groups with the saved layout, while the total covers the entire period.
#[allow(clippy::too_many_arguments)]
fn read_page(
    request: ReportRequest,
    from: i64,
    to: i64,
    zone: &TimeZone,
    basis: ReportBasis,
    layout: ReportLayout,
    order: CoreOrder,
    names: db::CoreNames,
    venues: std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    access: TelegramReportAccess,
    groups: Vec<CoreGroup>,
    host: HostKind,
) -> db::ReadResult<Page> {
    let conn = db::open_reader()?;
    read_page_with(
        &conn,
        request,
        from,
        to,
        zone,
        basis,
        layout,
        &names,
        &groups,
        host,
        |cores| {
            order.sort_by(cores, |(id, _)| *id);
            (venues, access)
        },
    )
}

/// [`read_page_with`] for a bot with no saved core groups.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn read_page_on(
    conn: &rusqlite::Connection,
    request: ReportRequest,
    from: i64,
    to: i64,
    zone: &TimeZone,
    basis: ReportBasis,
    names: &db::CoreNames,
    order: impl FnOnce(
        &mut [(u64, String)],
    ) -> (
        std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
        TelegramReportAccess,
    ),
) -> db::ReadResult<Page> {
    read_page_with(
        conn,
        request,
        from,
        to,
        zone,
        basis,
        ReportLayout::default(),
        names,
        &[],
        HostKind::Station,
        order,
    )
}

/// Read page rows and exchange-button activity together on one snapshot, avoiding a second
/// full-period money pass when the report already covers every accessible exchange.
///
/// `groups` are the bot's saved core groups: cores lists members under their headers, while groups
/// lists one summary per group. Both query each group's total over its cores, so overlapping
/// membership counts in each group while the headline counts every core once.
/// The supplied layout also sizes the pages and their repeated group headers.
/// A terminal host with no saved groups reads the Groups view as Cores: its groups are its own
/// saved list, so none will arrive. A station's empty list means groups not synced yet.
#[allow(clippy::too_many_arguments)]
fn read_page_with(
    conn: &rusqlite::Connection,
    mut request: ReportRequest,
    from: i64,
    to: i64,
    zone: &TimeZone,
    basis: ReportBasis,
    layout: ReportLayout,
    names: &db::CoreNames,
    groups: &[CoreGroup],
    host: HostKind,
    order: impl FnOnce(
        &mut [(u64, String)],
    ) -> (
        std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
        TelegramReportAccess,
    ),
) -> db::ReadResult<Page> {
    if request.daily
        && let (Some(date), Some(end)) =
            (display_time::date(from, zone), display_time::date(to, zone))
    {
        // A frozen range can cover additional partial days after a display-zone change.
        // Validate rather than silently dropping dates from a complete-period headline.
        let days = i64::from((end - date).get_days());
        if !(0..370).contains(&days) {
            return Err(db::ReadFail::failed(
                db::FailKind::Other,
                "telegram report calendar range is invalid",
                moon_core::config::paths::reports_db_path(),
                "telegram: calendar range",
                db::FailCode::None,
            ));
        }
    }
    request.window = Some((from, to));
    request.basis = Some(basis);
    let snap = db::read_snapshot(conn)?;
    let mut cores = db::distinct_cores(&snap)?;
    relabel(&mut cores, names);
    let (venues, access) = order(&mut cores);
    if let TelegramReportAccess::Viewer(allowed) = &access {
        cores.retain(|(id, _)| allowed.contains(id));
    }
    let accessible = cores.clone();
    let in_scope = |id: u64| match request.scope {
        ReportScope::All => true,
        scope => scope_of(venues.get(&id)) == scope,
    };
    let scope_label = match request.scope {
        ReportScope::All => None,
        _ => Some(
            cores
                .iter()
                .find(|(id, _)| in_scope(*id))
                .map(|(id, _)| section_label(venues.get(id)))
                .unwrap_or_else(|| t!("telegram.report_scope_unavailable").to_string()),
        ),
    };
    cores.retain(|(id, _)| in_scope(*id));
    let scoped_ids = if request.scope == ReportScope::All && access == TelegramReportAccess::Owner {
        Vec::new()
    } else if cores.is_empty() {
        vec![moon_core::config::NO_MATCH_CORE_UID]
    } else {
        cores.iter().map(|(id, _)| *id).collect()
    };
    let filter = ReportFilter {
        core_uids: scoped_ids,
        date_from: Some(from),
        date_to: Some(to),
        emulator: Some(false),
        rows: RowScope::Closed,
        period_basis: basis.period_basis(),
        axis: db::ReportAxis::load(&snap, zone)?,
        ..Default::default()
    };
    // Slice dates replace the base dates, including for complete-period reads.
    let whole = |core_uids: Option<Vec<u64>>| db::TotalsSlice {
        core_uids,
        date_from: Some(from),
        date_to: Some(to),
    };
    if groups.is_empty() && host == HostKind::Terminal {
        request.by_group = false;
    }
    let groups_missing =
        groups.is_empty() && request.by_group && !request.daily && !request.by_exchange;
    if request.scope != ReportScope::All && !request.daily && !request.by_group {
        let drilldowns = exchange_drilldowns(&snap, &accessible, &venues, &filter)?;
        let roster_count = cores
            .iter()
            .map(|(id, _)| *id)
            .chain(
                venues
                    .iter()
                    .filter(|(id, _)| {
                        in_scope(**id)
                            && match &access {
                                TelegramReportAccess::Owner => true,
                                TelegramReportAccess::Viewer(ids) => ids.contains(id),
                            }
                    })
                    .map(|(id, _)| *id),
            )
            .collect::<BTreeSet<_>>()
            .len();
        let page = Page {
            request,
            from,
            to,
            zone: zone.clone(),
            total: Default::default(),
            rows: Vec::new(),
            pages: 1,
            drilldowns,
            scope_label,
            basis,
            layout,
            cores: accessible.iter().map(|(id, _)| *id).collect(),
            caption: None,
            exchange: None,
            groups_missing,
        };
        return drill::read(&snap, page, &filter, &cores, groups, roster_count);
    }
    let by_group = !request.daily && !request.by_exchange && request.by_group;
    let by_core = !request.daily && !request.by_exchange && !by_group;
    let mut rows_by = Vec::new();
    // The core of each row of the view by cores, by position.
    let mut row_cores = Vec::new();
    if request.daily {
        if let (Some(mut date), Some(end)) =
            (display_time::date(from, zone), display_time::date(to, zone))
        {
            let days = i64::from((end - date).get_days());
            for _ in 0..=days {
                let Ok(next) = date.tomorrow() else {
                    break;
                };
                if let (Some(start), Some(stop)) = (
                    display_time::day_start(date, zone),
                    display_time::day_start(next, zone),
                ) {
                    let day = db::TotalsSlice {
                        core_uids: None,
                        date_from: Some(start.max(from)),
                        date_to: Some((stop - 1).min(to)),
                    };
                    rows_by.push((date.to_string(), day));
                }
                date = next;
            }
        }
    } else if request.by_exchange {
        for (venue, members) in core_order::exchange_sections(
            cores
                .iter()
                .enumerate()
                .map(|(index, (id, _))| (index, venues.get(id))),
        ) {
            let group = whole(Some(members.iter().map(|&index| cores[index].0).collect()));
            rows_by.push((section_label(venue), group));
        }
    } else if by_group && !groups_missing {
        let ids = cores.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        for section in sections::summary_sections(&ids, groups) {
            let name = section.group.map_or_else(
                || t!("profit_monitor.group.ungrouped").to_string(),
                |group| group.name.clone(),
            );
            let slice = whole(Some(
                section.members.iter().map(|&index| ids[index]).collect(),
            ));
            rows_by.push((name, slice));
        }
    } else if !groups_missing {
        for (id, name) in cores {
            let core = whole(Some(vec![id]));
            rows_by.push((name, core));
            row_cores.push(id);
        }
    }
    let mut slices = vec![whole(None)];
    slices.extend(rows_by.iter().map(|(_, slice)| slice.clone()));
    let exchange_reads = if request.scope == ReportScope::All {
        exchange_reads(&accessible, &venues, &filter)
    } else {
        Vec::new()
    };
    slices.extend(exchange_reads.iter().map(|(_, slice)| slice.clone()));
    let mut totals = db::query_totals_sliced(&snap, &filter, &slices)?.into_iter();
    let total = totals.next().unwrap_or_default().quotes;
    // Filter by actual activity before paging, retaining zero-PnL trades and native-only money.
    let mut active = Vec::new();
    let mut active_cores = Vec::new();
    let row_count = rows_by.len();
    for (index, ((name, _), total)) in rows_by
        .into_iter()
        .zip(totals.by_ref().take(row_count))
        .enumerate()
    {
        let total = total.quotes;
        if total.orders > 0 {
            active.push(Row::Line(row_cores.get(index).copied(), name, total));
            active_cores.extend(row_cores.get(index).copied());
        }
    }
    let drilldowns = if request.scope == ReportScope::All {
        exchange_reads
            .into_iter()
            .zip(totals)
            .filter_map(|((button, _), total)| (total.quotes.orders > 0).then_some(button))
            .collect()
    } else {
        // Scoped daily/group reports still need activity outside their displayed scope.
        exchange_drilldowns(&snap, &accessible, &venues, &filter)?
    };
    let active = match sections::sections(&active_cores, groups).filter(|_| by_core) {
        Some(sections) => {
            let slices = sections
                .iter()
                .filter(|section| section.members.len() >= 2)
                .map(|section| {
                    whole(Some(
                        section
                            .members
                            .iter()
                            .map(|&index| active_cores[index])
                            .collect(),
                    ))
                })
                .collect::<Vec<_>>();
            let mut subtotals = db::query_totals_sliced(&snap, &filter, &slices)?.into_iter();
            let mut rows = Vec::new();
            let mut listed = std::collections::HashSet::new();
            for section in sections {
                let name = section.group.map_or_else(
                    || t!("profit_monitor.group.ungrouped").to_string(),
                    |group| group.name.clone(),
                );
                // A group of one core totals that core's own row; no second read.
                let subtotal = match section.members.as_slice() {
                    [only] => active[*only].total().clone(),
                    _ => subtotals.next().unwrap_or_default().quotes,
                };
                rows.push(Row::Group(name, subtotal));
                for &index in &section.members {
                    rows.push(match active[index].clone() {
                        Row::Line(uid, name, total) if !listed.insert(index) => {
                            Row::Repeat(uid, name, total)
                        }
                        row => row,
                    });
                }
            }
            rows
        }
        None => active,
    };
    // Every view shows all its rows while the message fits; an oversized one pages with the
    // largest ladder rung that fits (`paging`). A probe of a partial page carries the longest page
    // label it can show, so the page actually rendered is never longer than the one measured.
    // A partial page may open with its group's header repeated: measured with the longest one.
    let widest_header = active
        .iter()
        .filter(|row| matches!(row, Row::Group(..)))
        // Telegram counts characters of the escaped text.
        .max_by_key(|row| render::row_html(row, true, &layout).chars().count())
        .cloned();
    let fits = |rows: &[Row]| {
        let partial = rows.len() < active.len();
        let mut probed = Vec::with_capacity(rows.len() + 1);
        if partial {
            probed.extend(widest_header.clone());
        }
        probed.extend_from_slice(rows);
        let mut probe = request.clone();
        probe.page = if partial { 9_999 } else { 0 };
        rich_message_fits(&report_html(&Page {
            request: probe,
            from,
            to,
            zone: zone.clone(),
            total: total.clone(),
            rows: probed,
            pages: if partial { 10_000 } else { 1 },
            drilldowns: drilldowns.clone(),
            scope_label: scope_label.clone(),
            basis,
            layout: layout.clone(),
            cores: Vec::new(),
            caption: None,
            exchange: None,
            groups_missing,
        }))
    };
    let size = paging::fitting_page_size(&active, fits);
    let pages = active.len().div_ceil(size).max(1);
    request.page = request.page.min(pages - 1);
    let rows = page_rows(&active, request.page * size, size);
    Ok(Page {
        request,
        from,
        to,
        zone: zone.clone(),
        total,
        rows,
        pages,
        drilldowns,
        scope_label,
        basis,
        layout,
        cores: accessible.iter().map(|(id, _)| *id).collect(),
        caption: None,
        exchange: None,
        groups_missing,
    })
}

/// The rows of the page that starts at `start` and holds `size` of `rows`, kept readable when it
/// cuts a group: a page that opens inside a group repeats the group's header first, and a header
/// that would close a page without its cores is left to the next page, which then opens with it.
fn page_rows(rows: &[Row], start: usize, size: usize) -> Vec<Row> {
    let mut page: Vec<Row> = rows.iter().skip(start).take(size).cloned().collect();
    if page.len() > 1
        && start + page.len() < rows.len()
        && matches!(page.last(), Some(Row::Group(..)))
    {
        page.pop();
    }
    let opens_inside = !matches!(rows.get(start), None | Some(Row::Group(..)));
    if opens_inside
        && let Some(caption) = rows[..start]
            .iter()
            .rev()
            .find(|row| matches!(row, Row::Group(..)))
    {
        page.insert(0, caption.clone());
    }
    page
}

/// An automatic report ready to queue: the rich HTML, its buttons, the cores it discloses.
pub(crate) struct AutoPage {
    pub(crate) html: String,
    pub(crate) keyboard: ReplyMarkup,
    /// A viewer's report discloses its granted cores. An owner's covers every core the report
    /// database holds, retired ones included, so it names none: `None` is kept while the chat is
    /// the owner and dropped if it becomes a viewer.
    pub(crate) cores: Option<Vec<u64>>,
}

/// What every automatic report of one read shares.
#[derive(Clone)]
pub(crate) struct AutoInputs {
    pub(crate) zone: TimeZone,
    pub(crate) basis: ReportBasis,
    /// Saved appearance for automatic reads and paging.
    pub(crate) layout: ReportLayout,
    pub(crate) view: moon_core::config::telegram_menu::ReportView,
    pub(crate) order: CoreOrder,
    pub(crate) names: db::CoreNames,
    pub(crate) venues: std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    /// The bot's saved groups, shared by core sections and group summaries.
    pub(crate) groups: Vec<CoreGroup>,
    /// Which process reads: decides what an empty `groups` means.
    pub(crate) host: HostKind,
}

/// Read one automatic report: the report a button opens, over the slot's frozen period, in the
/// bot's view, basis and layout, headed by `caption`.
///
/// Returns:
///     `None` for a viewer with no cores, which has nothing to see, and for a report that does
///     not fit a rich message even without its caption (logged). The caller spends the slot.
pub(crate) fn read_auto_report(
    conn: &rusqlite::Connection,
    window: &moon_core::telegram::report::AutoWindow,
    caption: AutoCaption,
    inputs: &AutoInputs,
    access: &TelegramReportAccess,
) -> db::ReadResult<Option<AutoPage>> {
    if matches!(access, TelegramReportAccess::Viewer(ids) if ids.is_empty()) {
        return Ok(None);
    }
    let mut request = ReportRequest::new(window.period.clone(), false).in_view(inputs.view);
    request.view_mode = Some(inputs.view);
    let mut page = read_page_with(
        conn,
        request,
        window.from,
        window.to,
        &inputs.zone,
        inputs.basis,
        inputs.layout.clone(),
        &inputs.names,
        &inputs.groups,
        inputs.host,
        |cores| {
            inputs.order.sort_by(cores, |(id, _)| *id);
            (inputs.venues.clone(), access.clone())
        },
    )?;
    page.caption = Some(caption);
    let mut html = report_html(&page);
    // The page was sized without the caption; a report it tips over goes without it.
    if !rich_message_fits(&html) {
        page.caption = None;
        html = report_html(&page);
    }
    if !rich_message_fits(&html) {
        log::warn!("telegram auto report does not fit a rich message; not sent");
        return Ok(None);
    }
    let cores = match access {
        TelegramReportAccess::Owner => None,
        TelegramReportAccess::Viewer(_) => Some(page.cores.clone()),
    };
    Ok(Some(AutoPage {
        html,
        keyboard: render::keyboard(&page),
        cores,
    }))
}

/// One Mini App report: the period total plus every exchange, core, and day on that snapshot.
#[derive(Clone)]
pub(crate) struct MiniReport {
    /// Inclusive window start, unix seconds.
    pub from: i64,
    /// Inclusive window end, unix seconds.
    pub to: i64,
    /// Display zone the day buckets were cut in.
    pub zone: TimeZone,
    /// Period total over the accessible cores.
    pub total: QuoteBreakdown,
    /// Active exchanges: stable key, caption, money.
    pub by_exchange: Vec<(String, String, QuoteBreakdown)>,
    /// Active cores in Mini App order: id key, caption, exchange section caption, money.
    pub by_core: Vec<(String, String, String, QuoteBreakdown)>,
    /// Every calendar day in the window, including days with no trades.
    pub days: Vec<(String, QuoteBreakdown)>,
    /// Whether the snapshot holds a closed row of the scope past `to`: while it holds none, a
    /// window reaching further on the same day reads exactly these rows. `None` when not asked
    /// (a window with a fixed end) or when the check itself failed.
    pub rows_after_to: Option<bool>,
}

/// Read a Mini App report on one snapshot, the same connection `read_page` uses.
///
/// Owner sees every core (an empty id list). A viewer whose cores do not intersect the
/// snapshot is queried with [`moon_core::config::NO_MATCH_CORE_UID`], so empty does not mean all.
/// Exchange and core rows keep the chat report's activity filter. Days keep every date in the window.
///
/// Args:
///     from: Inclusive window start, unix seconds.
///     to: Inclusive window end, unix seconds.
///     zone: Display zone for the day buckets and the report axis.
///     order: Canonical core order.
///     names: Current configured core names, shown in place of the stored ones.
///     venues: Live venue of each core id.
///     access: Chat grant captured at admission.
///     ends_now: Whether `to` is the instant of the request (Today, Month), so the read also
///         says whether any row lies past it.
///     clock: Step times of the whole request this read belongs to.
///
/// Returns:
///     The four breakdowns, or the database error. A successful empty period is not an error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_mini_report(
    from: i64,
    to: i64,
    zone: &TimeZone,
    order: CoreOrder,
    names: &db::CoreNames,
    venues: std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    access: TelegramReportAccess,
    ends_now: bool,
    clock: &mut ReadClock,
) -> db::ReadResult<MiniReport> {
    // Every step ends before its error leaves, or a slow failure would be charged to the next one.
    let conn = db::open_reader();
    clock.step("open");
    let conn = conn?;
    read_mini_report_on(
        &conn,
        from,
        to,
        zone,
        names,
        venues,
        access,
        ends_now,
        |cores| {
            order.sort_by(cores, |(id, _)| *id);
        },
        clock,
    )
}

/// Start the read's snapshot and list the cores it holds.
fn listed_cores(
    conn: &rusqlite::Connection,
) -> db::ReadResult<(db::ReportSnapshot<'_>, Vec<(u64, String)>)> {
    let snap = db::read_snapshot(conn)?;
    let cores = db::distinct_cores(&snap)?;
    Ok((snap, cores))
}

/// Connection-injected body of [`read_mini_report`], so fixtures exercise the production query.
#[allow(clippy::too_many_arguments)]
fn read_mini_report_on(
    conn: &rusqlite::Connection,
    from: i64,
    to: i64,
    zone: &TimeZone,
    names: &db::CoreNames,
    venues: std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    access: TelegramReportAccess,
    ends_now: bool,
    order: impl FnOnce(&mut [(u64, String)]),
    clock: &mut ReadClock,
) -> db::ReadResult<MiniReport> {
    let listed = listed_cores(conn);
    clock.step("cores");
    let (snap, mut cores) = listed?;
    relabel(&mut cores, names);
    order(&mut cores);
    if let TelegramReportAccess::Viewer(allowed) = &access {
        cores.retain(|(id, _)| allowed.contains(id));
    }
    let scoped_ids = if access == TelegramReportAccess::Owner {
        Vec::new()
    } else if cores.is_empty() {
        vec![moon_core::config::NO_MATCH_CORE_UID]
    } else {
        cores.iter().map(|(id, _)| *id).collect()
    };
    let axis = db::ReportAxis::load(&snap, zone);
    clock.step("axis");
    let filter = ReportFilter {
        core_uids: scoped_ids,
        date_from: Some(from),
        date_to: Some(to),
        emulator: Some(false),
        rows: RowScope::Closed,
        axis: axis?,
        ..Default::default()
    };
    // Every figure the page shows is one slice of `filter`: the period, each exchange, each core,
    // each day. One sliced read sums them all from a single pass over the period's rows, each
    // exactly what its own `query_totals` would state.
    let whole = |core_uids: Option<Vec<u64>>| db::TotalsSlice {
        core_uids,
        date_from: Some(from),
        date_to: Some(to),
    };
    let mut slices = vec![whole(None)];
    let exchanges = core_order::exchange_sections(
        cores
            .iter()
            .enumerate()
            .map(|(index, (id, _))| (index, venues.get(id))),
    )
    .into_iter()
    .map(|(venue, members)| {
        slices.push(whole(Some(
            members.iter().map(|&index| cores[index].0).collect(),
        )));
        venue
    })
    .collect::<Vec<_>>();
    let sections =
        crate::mini_app::by_section(cores.clone(), &venues, |(id, _)| *id, |(_, name)| name);
    for (_, (id, _)) in &sections {
        slices.push(whole(Some(vec![*id])));
    }
    let mut day_dates = Vec::new();
    if let (Some(mut date), Some(end)) =
        (display_time::date(from, zone), display_time::date(to, zone))
    {
        let span = i64::from((end - date).get_days());
        if !(0..370).contains(&span) {
            return Err(db::ReadFail::failed(
                db::FailKind::Other,
                "telegram report calendar range is invalid",
                moon_core::config::paths::reports_db_path(),
                "telegram: calendar range",
                db::FailCode::None,
            ));
        }
        for _ in 0..=span {
            let Ok(next) = date.tomorrow() else {
                break;
            };
            if let (Some(start), Some(stop)) = (
                display_time::day_start(date, zone),
                display_time::day_start(next, zone),
            ) {
                slices.push(db::TotalsSlice {
                    core_uids: None,
                    date_from: Some(start.max(from)),
                    date_to: Some((stop - 1).min(to)),
                });
                day_dates.push(date.to_string());
            }
            date = next;
        }
    }
    let sliced = db::query_totals_sliced(&snap, &filter, &slices);
    clock.step("totals");
    let mut sliced = sliced?.into_iter().map(|totals| totals.quotes);
    let total = sliced.next().unwrap_or_default();
    let mut by_exchange = Vec::new();
    for (venue, quotes) in exchanges.into_iter().zip(sliced.by_ref()) {
        if quotes.orders > 0 {
            by_exchange.push((exchange_key(venue), section_label(venue), quotes));
        }
    }
    let mut by_core = Vec::new();
    for ((section, (id, name)), quotes) in sections.into_iter().zip(sliced.by_ref()) {
        if quotes.orders > 0 {
            by_core.push((id.to_string(), name, section, quotes));
        }
    }
    let days = day_dates.into_iter().zip(sliced).collect::<Vec<_>>();
    // The complement of the window's upper edge on the same snapshot and axis: `closedate > to`
    // exactly where the window says `closedate <= to`. Asked only for a window ending now, and a
    // failure here is not the report's: it only withholds the answer from later reuse.
    let rows_after_to = ends_now
        .then(|| {
            let mut after = filter.clone();
            after.date_from = Some(to.saturating_add(1));
            after.date_to = None;
            db::query_totals(&snap, &after)
                .ok()
                .map(|totals| totals.quotes.orders > 0)
        })
        .flatten();
    clock.step("after");
    Ok(MiniReport {
        from,
        to,
        zone: zone.clone(),
        total,
        by_exchange,
        by_core,
        days,
        rows_after_to,
    })
}

/// Most closed trades the Mini App Trades tab lists.
pub(crate) const MINI_TRADES_LIMIT: usize = 50;

/// One closed Mini App trade, with UTC dates and the Report-gated entry-volume inputs.
#[derive(Clone, Debug)]
pub(crate) struct MiniTrade {
    /// Core that made the trade.
    pub core_uid: u64,
    /// Report row id.
    pub rec_id: i64,
    /// Recorder identity, distinct from the displayed report id.
    pub new_rec_id: i64,
    /// Identity of the archived order traces.
    pub report_uid: Option<i64>,
    /// Core-supplied exit reason, absent on older rows.
    pub sell_reason: Option<String>,
    pub coin: String,
    /// Configured name of the core, or the name stored on the row for a core no longer configured.
    pub core_name: String,
    pub is_short: bool,
    /// Valued profit in USDT, `None` when unvalued.
    pub profit_usdt: Option<f64>,
    /// Profit percent, already x100.
    pub pct: Option<f64>,
    /// Entry time, UTC seconds; `None` when unknown.
    pub buy_utc: Option<i64>,
    /// Close time, UTC seconds.
    pub close_utc: i64,
    /// Entry fill, UTC milliseconds: `buydatems` when the row has a positive one, else the
    /// whole second; `None` when the entry time is unknown. Where a chart draws the entry mark.
    pub buy_utc_ms: Option<i64>,
    /// Close fill, UTC milliseconds, resolved like [`Self::buy_utc_ms`] from `closedatems`.
    pub close_utc_ms: i64,
    pub buy_price: f64,
    pub sell_price: f64,
    pub quantity: f64,
    /// Entry quantity, distinct from exit quantity that can include a spot wallet top-up.
    pub bought_quantity: Option<f64>,
    /// Report valuation rate, withheld unless entry notional can safely share the money quote.
    pub entry_volume_rate: Option<f64>,
    /// Strategy id; `None` or `0` for a manual trade.
    pub strategy_id: Option<i64>,
    /// Stored `channelname`: the strategy's name when the row was written, empty when absent.
    pub channel_name: String,
}

/// Read the latest closed, non-emulator trades on one snapshot, newest first.
///
/// Scope follows [`read_mini_report`]: the owner reads every core, a viewer only granted cores,
/// and a viewer with no granted core in the snapshot reads [`moon_core::config::NO_MATCH_CORE_UID`].
/// Each core/offset segment contributes its own SQL top N, where raw close order equals UTC order.
/// The merged rows are then re-sorted on UTC and cut to `limit`, so no fixed over-read can lose a
/// newer trade. Coin windows apply their exact bounds before each segment's LIMIT.
///
/// Args:
///     zone: Display zone for the report axis.
///     access: Chat grant captured at admission.
///     names: Current configured core names, shown in place of the stored ones.
///     limit: Most trades to return.
///     window: Optional exact coin and inclusive UTC-second close bounds applied before LIMIT.
///     clock: Step times of the whole request this read belongs to.
///
/// Returns:
///     The trades, or the database error. No closed trades is an empty `Ok`.
pub(crate) fn read_mini_trades(
    zone: &TimeZone,
    access: TelegramReportAccess,
    names: db::CoreNames,
    limit: usize,
    window: Option<MiniTradeWindow>,
    clock: &mut ReadClock,
) -> db::ReadResult<Vec<MiniTrade>> {
    let conn = db::open_reader();
    clock.step("open");
    let conn = conn?;
    read_mini_trades_on(&conn, zone, access, names, limit, window, clock)
}

/// Optional exact coin and inclusive UTC-second close window, applied in SQL before LIMIT.
pub(crate) struct MiniTradeWindow {
    pub coin: String,
    pub from: i64,
    pub to: i64,
}

/// Read valued Mini App rows with optional SQL coin/window bounds before limiting the result.
fn read_mini_trades_on(
    conn: &rusqlite::Connection,
    zone: &TimeZone,
    access: TelegramReportAccess,
    names: db::CoreNames,
    limit: usize,
    window: Option<MiniTradeWindow>,
    clock: &mut ReadClock,
) -> db::ReadResult<Vec<MiniTrade>> {
    let listed = listed_cores(conn);
    clock.step("cores");
    let (snap, mut cores) = listed?;
    if let TelegramReportAccess::Viewer(allowed) = &access {
        cores.retain(|(id, _)| allowed.contains(id));
    }
    let scoped_ids = if cores.is_empty() && access != TelegramReportAccess::Owner {
        vec![moon_core::config::NO_MATCH_CORE_UID]
    } else {
        cores.iter().map(|(id, _)| *id).collect()
    };
    let axis = db::ReportAxis::load(&snap, zone);
    clock.step("axis");
    let filter = ReportFilter {
        core_uids: scoped_ids.clone(),
        exact_coins: window.as_ref().map(|window| vec![window.coin.clone()]),
        date_from: window.as_ref().map(|window| window.from),
        date_to: window.as_ref().map(|window| window.to),
        emulator: Some(false),
        rows: RowScope::Closed,
        axis: axis?,
        core_names: names,
        ..Default::default()
    };
    let table = query_newest_mini_trades(&snap, &filter, &scoped_ids, limit);
    clock.step("rows");
    let Some(table) = table? else {
        return Ok(Vec::new());
    };
    Ok(mini_trade_rows(table, &filter, limit))
}

/// How many of the replica's newest closes a newest-first read looks among before it reads every
/// row of its cores. The first covers a list filled by any usual mix of live and emulator trades;
/// the second a chat that sees a few of many cores.
const NEWEST_CLOSES: [usize; 2] = [256, 4096];

/// Read the newest `limit` rows of `cores`, looking among the newest closes first.
///
/// SQLite answers "the newest 50 of these cores" by fetching and sorting every closed row they
/// have: it cannot merge the per-core ranges of `idx_rep_core_close` in close order. A close floor
/// narrows those ranges to the few rows that can matter. A read that fills `limit` above the floor
/// is the exact answer, ties included, since every row below it closed earlier; one that does not
/// looks deeper, and at last without a floor. A read with its own window is bounded already.
fn query_newest_mini_trades(
    snap: &rusqlite::Transaction<'_>,
    filter: &ReportFilter,
    cores: &[u64],
    limit: usize,
) -> db::ReadResult<Option<db::ReportTable>> {
    if filter.date_from.is_none() {
        // The floor is a core-local stamp and the bound a UTC one: the largest offset keeps every
        // core's range at or below its own clock's floor.
        let offset = filter
            .axis
            .row_groups(cores)
            .iter()
            .map(|group| i64::from(group.offset_secs))
            .max()
            .unwrap_or_default();
        for depth in NEWEST_CLOSES {
            let Some(floor) = db::nth_newest_close(snap, depth)? else {
                break;
            };
            let near = ReportFilter {
                date_from: Some(floor.saturating_sub(offset)),
                ..filter.clone()
            };
            let table = query_mini_trade_segments(snap, &near, cores, limit)?;
            if table
                .as_ref()
                .is_some_and(|table| table.rows.len() >= limit)
            {
                return Ok(table);
            }
        }
    }
    query_mini_trade_segments(snap, filter, cores, limit)
}

/// Read up to `limit` rows per core/offset segment and merge them without a whole-period UTC sort.
///
/// A global top N cannot need a row below a segment's own first N: at least N rows in that segment
/// would be newer. Each segment query therefore uses the raw close-date index, while the caller's
/// full axis performs the final exact UTC merge.
fn query_mini_trade_segments(
    snap: &rusqlite::Transaction<'_>,
    filter: &ReportFilter,
    cores: &[u64],
    limit: usize,
) -> db::ReadResult<Option<db::ReportTable>> {
    let mut merged: Option<db::ReportTable> = None;
    for group in filter.axis.row_groups(cores) {
        let mut scoped = filter.clone();
        scoped.core_uids = group.cores.clone();
        scoped.axis = db::ReportAxis::from_measured(
            group
                .cores
                .iter()
                .map(|core| {
                    (
                        *core,
                        vec![db::OffsetSegment {
                            from_utc: 0,
                            offset_secs: group.offset_secs,
                        }],
                    )
                })
                .collect(),
            filter.axis.zone().clone(),
        );
        if let Some(local_from) = group.local_from {
            let bound = local_from.saturating_sub(i64::from(group.offset_secs));
            scoped.date_from = Some(scoped.date_from.map_or(bound, |current| current.max(bound)));
        }
        if let Some(local_to) = group.local_to {
            let bound = local_to
                .saturating_sub(i64::from(group.offset_secs))
                .saturating_sub(1);
            scoped.date_to = Some(scoped.date_to.map_or(bound, |current| current.min(bound)));
        }
        if scoped
            .date_from
            .zip(scoped.date_to)
            .is_some_and(|(from, to)| from > to)
        {
            continue;
        }
        let table = db::query_mini_trades(snap, &scoped, limit)?;
        if let Some(merged) = &mut merged {
            merged.rows.extend(table.rows);
            merged.core_uids.extend(table.core_uids);
            merged.rec_ids.extend(table.rec_ids);
        } else {
            merged = Some(table);
        }
    }
    Ok(merged)
}

/// Identity of one closed Mini App trade as its list row carries it.
///
/// A typed-replica row whose displayed `id` is `0` or absent (the station's replica) is still
/// named by the recorder's `newrecid`, so a row the list shows can always be charted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TradeKey {
    /// Displayed report id; `0` when the row has none.
    pub rec_id: i64,
    /// Recorder `newrecid`; `0` when unknown.
    pub new_rec_id: i64,
}

impl TradeKey {
    /// Whether the key names anything: a positive displayed id or a positive recorder id.
    pub(crate) fn is_valid(&self) -> bool {
        self.rec_id > 0 || self.new_rec_id > 0
    }

    /// Whether `trade` is the row this key names. The displayed id wins when the key has one.
    ///
    /// Args:
    ///     trade: A trade of the same core.
    ///
    /// Returns:
    ///     `true` on an exact match of the identity the key carries.
    pub(crate) fn matches(&self, trade: &MiniTrade) -> bool {
        if self.rec_id > 0 {
            trade.rec_id == self.rec_id
        } else {
            self.new_rec_id > 0 && trade.new_rec_id == self.new_rec_id
        }
    }
}

/// Read one authorized trade, or the newest closed row matching a previously observed order.
pub(crate) fn read_mini_chart_trade(
    zone: &TimeZone,
    names: db::CoreNames,
    core: u64,
    identity: Result<TradeKey, (String, i64)>,
) -> db::ReadResult<Option<MiniTrade>> {
    let conn = db::open_reader()?;
    read_mini_chart_trade_on(&conn, zone, names, core, identity)
}

/// Read chart identity on an existing connection, allowing transport-free regression fixtures.
pub(crate) fn read_mini_chart_trade_on(
    conn: &rusqlite::Connection,
    zone: &TimeZone,
    names: db::CoreNames,
    core: u64,
    identity: Result<TradeKey, (String, i64)>,
) -> db::ReadResult<Option<MiniTrade>> {
    if identity.as_ref().is_ok_and(|key| !key.is_valid()) {
        return Ok(None);
    }
    // A cancelled resting entry has no execution stamp to match against closed history.
    if identity.as_ref().is_err_and(|(_, entry_ms)| *entry_ms <= 0) {
        return Ok(None);
    }
    let snap = db::read_snapshot(conn)?;
    let mut filter = ReportFilter {
        core_uids: vec![core],
        emulator: Some(false),
        rows: RowScope::Closed,
        axis: db::ReportAxis::load(&snap, zone)?,
        core_names: names,
        ..Default::default()
    };
    let (table, entry) = match identity {
        Ok(key) if key.rec_id > 0 => (filter.mini_trade_table(&snap, key.rec_id)?, None),
        Ok(key) => (
            filter.mini_trade_table_by_recorder(&snap, key.new_rec_id)?,
            None,
        ),
        Err((coin, entry_ms)) => {
            filter.exact_coins = Some(vec![coin]);
            (
                filter.mini_trade_table_by_entry(&snap, entry_ms)?,
                Some(entry_ms),
            )
        }
    };
    Ok(mini_trade_rows(table, &filter, 1).pop().filter(|trade| {
        entry.is_none_or(|entry| {
            trade.close_utc.saturating_mul(1000) >= entry
                && trade
                    .buy_utc
                    .is_some_and(|buy| buy.saturating_mul(1000).abs_diff(entry) <= 1000)
        })
    }))
}

/// Decode shared Mini App columns without mixing display and recorder identities.
fn mini_trade_rows(table: db::ReportTable, filter: &ReportFilter, limit: usize) -> Vec<MiniTrade> {
    let index = |name: &str| table.cols.iter().position(|col| col == name);
    let (coin, core_name, is_short, quantity) = (
        index("coin"),
        index("core_name"),
        index("isshort"),
        index("quantity"),
    );
    let (buy_price, sell_price, buy_date, close_date, strategy) = (
        index("buyprice"),
        index("sellprice"),
        index("buydate"),
        index("closedate"),
        index("strategyid"),
    );
    let (rec_id, channel_name) = (index("id"), index("channelname"));
    let (buy_ms, close_ms) = (index("buydatems"), index("closedatems"));
    let bought_quantity = index("boughtq");
    let entry_volume_rate = index(db::MINI_ENTRY_VOLUME_RATE_COLUMN);
    let (profit, pct) = (
        index(db::VALUATION_PROFIT_COLUMN),
        index(db::PROFIT_PERCENT_COLUMN),
    );
    let mut trades = Vec::with_capacity(table.rows.len());
    for (row_index, row) in table.rows.iter().enumerate() {
        let Some(&core_uid) = table.core_uids.get(row_index) else {
            continue;
        };
        let cell = |ix: Option<usize>| ix.and_then(|ix| row.get(ix));
        let Some(close_local) = cell(close_date)
            .and_then(value_i64)
            .filter(|secs| *secs > 0)
        else {
            continue;
        };
        let buy_local = cell(buy_date).and_then(value_i64).filter(|secs| *secs > 0);
        let buy_utc = buy_local.map(|secs| filter.axis.to_utc(secs, core_uid));
        let close_utc = filter.axis.to_utc(close_local, core_uid);
        let close_stamp = db::ReportStamp::resolve(close_local, cell(close_ms).and_then(value_i64));
        // A positive millisecond fill wins even beside a missing second, as `ReportStamp::resolve`.
        let buy_stamp = match (buy_local, cell(buy_ms).and_then(value_i64)) {
            (_, Some(ms)) if ms > 0 => Some(db::ReportStamp::Millis(ms)),
            (secs, _) => secs.map(db::ReportStamp::Seconds),
        };
        let (buy_utc_ms, close_utc_ms) = match buy_stamp {
            Some(buy_stamp) => {
                let (buy, close) =
                    filter
                        .axis
                        .stamp_pair_to_utc_ms(buy_stamp, close_stamp, core_uid);
                (Some(buy), close)
            }
            None => (None, filter.axis.stamp_to_utc_ms(close_stamp, core_uid)),
        };
        trades.push(MiniTrade {
            core_uid,
            rec_id: cell(rec_id).and_then(value_i64).unwrap_or_default(),
            new_rec_id: cell(index("newrecid"))
                .and_then(value_i64)
                .unwrap_or_default(),
            report_uid: cell(index("reportuid")).and_then(value_i64),
            sell_reason: cell(index("sellreason"))
                .map(value_text)
                .filter(|s| !s.is_empty()),
            coin: cell(coin).map(value_text).unwrap_or_default(),
            core_name: cell(core_name).map(value_text).unwrap_or_default(),
            is_short: cell(is_short).and_then(value_i64).is_some_and(|v| v != 0),
            profit_usdt: cell(profit).and_then(value_f64),
            pct: cell(pct).and_then(value_f64),
            buy_utc,
            close_utc,
            buy_utc_ms,
            close_utc_ms,
            buy_price: cell(buy_price).and_then(value_f64).unwrap_or_default(),
            sell_price: cell(sell_price).and_then(value_f64).unwrap_or_default(),
            quantity: cell(quantity).and_then(value_f64).unwrap_or_default(),
            bought_quantity: cell(bought_quantity).and_then(value_f64),
            entry_volume_rate: cell(entry_volume_rate).and_then(value_f64),
            strategy_id: cell(strategy).and_then(value_i64),
            channel_name: cell(channel_name).map(value_text).unwrap_or_default(),
        });
    }
    trades.sort_by_key(|trade| std::cmp::Reverse(trade.close_utc));
    trades.truncate(limit);
    trades
}

/// Closed rows fetched per core on one notification page.
const NOTIFY_READ_PAGE: usize = 32;
/// Largest page before an equal-timestamp stampede steps the window back one second.
const NOTIFY_READ_PAGE_CAP: usize = 1_048_576;

/// Read closed trades with `close_utc >= from_utc`, paging each replica core separately.
///
/// There is no UI row limit. At [`NOTIFY_READ_PAGE_CAP`], a saturated equal-timestamp page
/// steps back one second and can omit additional rows at that timestamp.
/// A window that crosses a core clock-offset change can admit or drop a
/// trade within one offset of the edge, because the SQL bound uses each core's offset at now.
///
/// Args:
///     zone: Display zone for the report axis.
///     names: Current configured core names, shown in place of the stored ones.
///     from_utc: Inclusive lower bound, true UTC seconds.
///
/// Returns:
///     The trades, oldest close first, or the database error. No rows is an empty `Ok`. A funding
///     payment (`SellReason` `Funding`) is a closed row but no trade, and is left out.
///
/// Errors:
///     The report replica could not be opened or read.
pub(crate) fn read_closed_since(
    zone: &TimeZone,
    names: db::CoreNames,
    from_utc: i64,
) -> db::ReadResult<Vec<ClosedTrade>> {
    let conn = db::open_reader()?;
    read_closed_since_on(&conn, zone, &names, from_utc)
}

/// [`read_closed_since`] on an already open connection.
///
/// Each core is paged on its own: one cross-core `(close_utc, rec_id)` cursor is unsafe, because
/// `LIMIT` can drop a later close on another core.
fn read_closed_since_on(
    conn: &rusqlite::Connection,
    zone: &TimeZone,
    names: &db::CoreNames,
    from_utc: i64,
) -> db::ReadResult<Vec<ClosedTrade>> {
    let snap = db::read_snapshot(conn)?;
    let cores = db::distinct_cores(&snap)?;
    let axis = db::ReportAxis::load(&snap, zone)?;
    let mut trades = Vec::new();
    for (core, _) in cores {
        trades.extend(page_closed_core(&snap, &axis, names, core, from_utc)?);
    }
    trades.sort_by(|left, right| {
        left.close_utc
            .cmp(&right.close_utc)
            .then(left.rec_id.cmp(&right.rec_id))
    });
    Ok(trades)
}

/// SQL window and page size for one core.
struct PageCursor {
    window_to: Option<i64>,
    limit: usize,
}

impl PageCursor {
    /// Start at the newest row with the small page size.
    fn start() -> Self {
        Self {
            window_to: None,
            limit: NOTIFY_READ_PAGE,
        }
    }

    /// `true` once the inclusive upper bound has moved before `from_utc`.
    fn exhausted(&self, from_utc: i64) -> bool {
        self.window_to.is_some_and(|to| to < from_utc)
    }

    /// Move the window after one page. `false` means stop.
    ///
    /// A short page is done. A full page with no accepted close is done, because older rows are
    /// earlier. No new row doubles the limit, then steps the bound back one second at the cap.
    fn advance(&mut self, raw_len: usize, boundary: Option<i64>, added: usize) -> bool {
        if raw_len < self.limit {
            return false;
        }
        let Some(boundary) = boundary else {
            return false;
        };
        if added == 0 {
            return self.grow_or_step(boundary);
        }
        self.window_to = Some(boundary);
        true
    }

    /// Widen the page, or step one second earlier once the page is already at the cap.
    fn grow_or_step(&mut self, boundary: i64) -> bool {
        if self.limit < NOTIFY_READ_PAGE_CAP {
            self.limit = self.limit.saturating_mul(2).min(NOTIFY_READ_PAGE_CAP);
            return true;
        }
        let next = boundary.saturating_sub(1);
        if self.window_to == Some(next) {
            return false;
        }
        self.window_to = Some(next);
        self.limit = NOTIFY_READ_PAGE;
        true
    }
}

/// Page one core until its closed rows in the window are collected.
fn page_closed_core(
    snap: &rusqlite::Transaction<'_>,
    axis: &db::ReportAxis,
    names: &db::CoreNames,
    core: u64,
    from_utc: i64,
) -> db::ReadResult<Vec<ClosedTrade>> {
    let mut cursor = PageCursor::start();
    let mut seen = BTreeSet::new();
    let mut trades = Vec::new();
    while !cursor.exhausted(from_utc) {
        let filter = closed_filter(axis, names, core, from_utc, cursor.window_to);
        let table = db::query_notify_trades(snap, &filter, cursor.limit)?;
        let cols = ClosedCols::from_table(&table);
        let mut boundary: Option<i64> = None;
        let mut added = 0usize;
        for (row_index, row) in table.rows.iter().enumerate() {
            let Some(trade) = map_closed_row(&table, row, row_index, &cols, axis) else {
                continue;
            };
            if trade.close_utc < from_utc {
                continue;
            }
            boundary = Some(boundary.map_or(trade.close_utc, |low| low.min(trade.close_utc)));
            if seen.insert((trade.core, trade.rec_id)) {
                added += 1;
                // A funding payment is a closed row, not a trade: it pages on, and is no card.
                if !is_funding(row, &cols) {
                    trades.push(trade);
                }
            }
        }
        if !cursor.advance(table.rows.len(), boundary, added) {
            break;
        }
    }
    Ok(trades)
}

/// Report filter for one core's closed, non-emulator rows inside the SQL window.
fn closed_filter(
    axis: &db::ReportAxis,
    names: &db::CoreNames,
    core: u64,
    from_utc: i64,
    window_to: Option<i64>,
) -> ReportFilter {
    ReportFilter {
        core_uids: vec![core],
        date_from: Some(from_utc),
        date_to: window_to,
        emulator: Some(false),
        rows: RowScope::Closed,
        axis: axis.clone(),
        core_names: names.clone(),
        ..Default::default()
    }
}

/// Column indexes used to map one notification row.
struct ClosedCols {
    coin: Option<usize>,
    core_name: Option<usize>,
    buy_price: Option<usize>,
    sell_price: Option<usize>,
    buy_date: Option<usize>,
    close_date: Option<usize>,
    rec_id: Option<usize>,
    channel: Option<usize>,
    bought: Option<usize>,
    rate: Option<usize>,
    profit: Option<usize>,
    pct: Option<usize>,
    profit_native: Option<usize>,
    volume_native: Option<usize>,
    quote: Option<usize>,
    reason: Option<usize>,
    short: Option<usize>,
    report_uid: Option<usize>,
}

impl ClosedCols {
    /// Resolve the columns this page actually returned.
    fn from_table(table: &db::ReportTable) -> Self {
        let index = |name: &str| table.cols.iter().position(|col| col == name);
        Self {
            coin: index("coin"),
            core_name: index("core_name"),
            buy_price: index("buyprice"),
            sell_price: index("sellprice"),
            buy_date: index("buydate"),
            close_date: index("closedate"),
            rec_id: index("id"),
            channel: index("channelname"),
            bought: index("boughtq"),
            rate: index(db::MINI_ENTRY_VOLUME_RATE_COLUMN),
            profit: index(db::VALUATION_PROFIT_COLUMN),
            pct: index(db::PROFIT_PERCENT_COLUMN),
            profit_native: index(db::NOTIFY_PROFIT_NATIVE_COLUMN),
            volume_native: index(db::NOTIFY_ENTRY_VOLUME_NATIVE_COLUMN),
            quote: index(db::NOTIFY_QUOTE_COLUMN),
            reason: index("sellreason"),
            short: index("isshort"),
            report_uid: index("reportuid"),
        }
    }
}

/// Whether a closed row is a funding payment (`SellReason` `Funding`), as the Report's volume and
/// average-order gates tell it.
fn is_funding(row: &[rusqlite::types::Value], cols: &ClosedCols) -> bool {
    matches!(
        cols.reason.and_then(|ix| row.get(ix)),
        Some(rusqlite::types::Value::Text(reason)) if reason == "Funding"
    )
}

/// Map one report row. A missing buy time uses the close time, so the duration is zero.
///
/// `rec_id` is the replica `newrecid`. A legacy `0` falls back to the display `id` column.
fn map_closed_row(
    table: &db::ReportTable,
    row: &[rusqlite::types::Value],
    row_index: usize,
    cols: &ClosedCols,
    axis: &db::ReportAxis,
) -> Option<ClosedTrade> {
    let core = *table.core_uids.get(row_index)?;
    let cell = |ix: Option<usize>| ix.and_then(|ix| row.get(ix));
    let close_local = cell(cols.close_date)
        .and_then(value_i64)
        .filter(|secs| *secs > 0)?;
    let close_utc = axis.to_utc(close_local, core);
    let buy_utc = cell(cols.buy_date)
        .and_then(value_i64)
        .filter(|secs| *secs > 0)
        .map(|secs| axis.to_utc(secs, core));
    let replica = table.rec_ids.get(row_index).copied().unwrap_or(0);
    let rec_id = if replica != 0 {
        replica
    } else {
        cell(cols.rec_id).and_then(value_i64).unwrap_or(0)
    };
    Some(ClosedTrade {
        core,
        rec_id,
        close_utc,
        coin: cell(cols.coin).map(value_text).unwrap_or_default(),
        core_name: cell(cols.core_name).map(value_text).unwrap_or_default(),
        strategy: cell(cols.channel).map(value_text).unwrap_or_default(),
        volume_usd: entry_volume_usd(
            cell(cols.bought).and_then(value_f64),
            cell(cols.buy_price).and_then(value_f64),
            cell(cols.rate).and_then(value_f64),
        ),
        profit_usd: finite_number(cell(cols.profit).and_then(value_f64)),
        profit_pct: finite_number(cell(cols.pct).and_then(value_f64)),
        quote: cell(cols.quote)
            .and_then(value_i64)
            .and_then(db::QuoteCurrency::from_report_ordinal),
        profit_native: finite_number(cell(cols.profit_native).and_then(value_f64)),
        volume_native: finite_number(cell(cols.volume_native).and_then(value_f64))
            .filter(|volume| *volume > 0.0),
        open_utc: buy_utc.unwrap_or(close_utc),
        buy_price: finite_number(cell(cols.buy_price).and_then(value_f64)),
        sell_price: finite_number(cell(cols.sell_price).and_then(value_f64)),
        short: cell(cols.short).and_then(value_i64).is_some_and(|v| v != 0),
        report_uid: cell(cols.report_uid)
            .and_then(value_i64)
            .filter(|uid| *uid != 0),
    })
}

/// Entry notional in USDT using the Report-gated rate; any missing, non-finite, or non-positive
/// input or product is `None`. The notification rule's USD-named thresholds use this amount.
fn entry_volume_usd(bought: Option<f64>, price: Option<f64>, rate: Option<f64>) -> Option<f64> {
    let bought = bought.filter(|value| value.is_finite() && *value > 0.0)?;
    let price = price.filter(|value| value.is_finite() && *value > 0.0)?;
    let rate = rate.filter(|value| value.is_finite() && *value > 0.0)?;
    let product = bought * price * rate;
    (product.is_finite() && product > 0.0).then_some(product)
}

/// Keep a finite number. `NaN` and infinities are unvalued.
fn finite_number(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

/// Label each `(uid, stored name)` core with its configured name, as the desktop Report does.
///
/// Args:
///     cores: Cores as `db::distinct_cores` lists them, relabelled in place.
///     names: Current configured core names; an unconfigured uid keeps its stored name.
fn relabel(cores: &mut [(u64, String)], names: &db::CoreNames) {
    for (id, name) in cores {
        *name = names.resolve(*id, name).to_string();
    }
}

/// A stored whole number, accepting a real from an older database.
fn value_i64(value: &rusqlite::types::Value) -> Option<i64> {
    match value {
        rusqlite::types::Value::Integer(i) => Some(*i),
        rusqlite::types::Value::Real(r) => Some(*r as i64),
        _ => None,
    }
}

/// A stored number as `f64`, or `None` for text, blobs and nulls.
fn value_f64(value: &rusqlite::types::Value) -> Option<f64> {
    match value {
        rusqlite::types::Value::Real(r) => Some(*r),
        rusqlite::types::Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

/// A stored value as text; numbers print in decimal, null is empty.
fn value_text(value: &rusqlite::types::Value) -> String {
    match value {
        rusqlite::types::Value::Text(text) => text.clone(),
        rusqlite::types::Value::Integer(i) => i.to_string(),
        rusqlite::types::Value::Real(r) => r.to_string(),
        _ => String::new(),
    }
}

/// Stable exchange key shared by the Mini App row and independent of the localized caption.
fn exchange_key(venue: Option<&moon_core::venue::CoreVenue>) -> String {
    match scope_of(venue) {
        moon_core::telegram::report::ReportScope::Venue(id) => {
            format!("{:x}.{:x}", id.code, id.dex)
        }
        moon_core::telegram::report::ReportScope::Unidentified
        | moon_core::telegram::report::ReportScope::All => "unidentified".to_string(),
    }
}

/// Exchange buttons always list every active venue the chat can see, including from a scoped view.
fn exchange_drilldowns(
    snap: &rusqlite::Transaction<'_>,
    cores: &[(u64, String)],
    venues: &std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    filter: &ReportFilter,
) -> db::ReadResult<Vec<(String, ReportScope)>> {
    let mut base = filter.clone();
    // Buttons cover every accessible exchange, including outside the current scoped view.
    base.core_uids = Vec::new();
    let reads = exchange_reads(cores, venues, filter);
    let slices = reads
        .iter()
        .map(|(_, slice)| slice.clone())
        .collect::<Vec<_>>();
    let totals = db::query_totals_sliced(snap, &base, &slices)?;
    Ok(reads
        .into_iter()
        .zip(totals)
        .filter_map(|((button, _), total)| (total.quotes.orders > 0).then_some(button))
        .collect())
}

/// Each accessible exchange's unchanged button and the slice whose activity admits it.
fn exchange_reads(
    cores: &[(u64, String)],
    venues: &std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    filter: &ReportFilter,
) -> Vec<((String, ReportScope), db::TotalsSlice)> {
    core_order::exchange_sections(
        cores
            .iter()
            .enumerate()
            .map(|(index, (id, _))| (index, venues.get(id))),
    )
    .into_iter()
    .map(|(venue, members)| {
        (
            (section_label(venue), scope_of(venue)),
            db::TotalsSlice {
                core_uids: Some(members.iter().map(|&index| cores[index].0).collect()),
                date_from: filter.date_from,
                date_to: filter.date_to,
            },
        )
    })
    .collect()
}

/// Resolve exactly the same venue identity used by the terminal's core lists.
fn scope_of(venue: Option<&moon_core::venue::CoreVenue>) -> ReportScope {
    match core_order::section_of(venue) {
        core_order::ExchangeSection::Unidentified => ReportScope::Unidentified,
        core_order::ExchangeSection::Venue(id) => ReportScope::Venue(id),
    }
}

#[cfg(test)]
mod tests;
