//! Money presentation must stay honest when valuation or currency identity is incomplete.

mod interactive;
mod scale;
use super::paging;
use super::render::{profit, render};
use super::{Page, Row, page_rows, relabel, report_html, rich_message_fits, scope_of, sections};
use crate::labels::section_label;
use crate::t;
use jiff::tz::TimeZone;
use moon_core::config::telegram_menu::ReportBasis;
use moon_core::config::{CoreGroup, telegram_access::TelegramReportAccess};
use moon_core::config::{GroupRowStyle, ReportColumn, ReportLayout, TotalPlace, TotalSeparation};
use moon_core::db::{self, ReportAxisLoad, ReportFilter, RowScope};
use moon_core::session::core_order;
use moon_core::telegram::report::ReportScope;
use moon_core::util::display_time;

/// Fixture whose average amount and percent differ, with valued volume and profit.
fn layout_page(layout: ReportLayout) -> Page {
    let mut total = QuoteBreakdown::from_groups([(Some(0), 20.0, 2)]);
    total.entry_spend = moon_core::db::EntrySpend {
        totals: vec![moon_core::db::QuoteSpend {
            currency: moon_core::db::QuoteCurrency::btc(),
            spent: 200.0,
            profit: 20.0,
            orders: 2,
        }],
        counted_orders: 2,
        ..Default::default()
    };
    total.traded_volume.usdt = Some(1234.4);
    total.valuation = Some(ValuationCoverage {
        eligible_orders: 2,
        valued_orders: 2,
        unavailable_orders: 0,
        usdt: Some(UsdtTotal {
            profit: 20.0,
            spent: Some(200.0),
        }),
    });
    Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: total.clone(),
        rows: vec![super::Row::Line(None, "Fixture".into(), total)],
        pages: 1,
        drilldowns: vec![],
        scope_label: None,
        basis: ReportBasis::Close,
        layout,
        cores: vec![],
        caption: None,
        exchange: None,
        groups_missing: false,
    }
}

/// Restoring a caption or placing an empty notice first would hide report identity in previews.
/// Manual pages lead with "Report"; automatic titles and the open-basis note stay exactly once.
#[test]
fn report_preview_title_leads_every_kind() {
    let _locale = crate::test_locale::force("en");
    for period in [Period::Hour, Period::Today, Period::Month] {
        for (by_exchange, daily, scope, title) in [
            (
                true,
                false,
                None,
                "<b>Report</b> · 01.01.1970 · 00:00—00:59",
            ),
            (
                false,
                false,
                None,
                "<b>Report · Cores</b> · 01.01.1970 · 00:00—00:59",
            ),
            (
                false,
                true,
                None,
                "<b>Report · Days</b> · 01.01.1970 · 00:00—00:59",
            ),
            (
                false,
                false,
                Some("Desk <A>"),
                "<b>Report · Desk &lt;A&gt;</b> · 01.01.1970 · 00:00—00:59",
            ),
        ] {
            for auto in [
                None,
                Some("Hourly <report>"),
                Some("Today report"),
                Some("Month report"),
            ] {
                for basis in [ReportBasis::Close, ReportBasis::Open] {
                    for empty in [false, true] {
                        let mut page = layout_page(ReportLayout::default());
                        page.request = ReportRequest::new(period.clone(), daily);
                        page.request.by_exchange = by_exchange;
                        page.scope_label = scope.map(str::to_owned);
                        page.to = 3599;
                        page.basis = basis;
                        page.caption = auto.map(|title| super::AutoCaption {
                            title: title.into(),
                            zone: "UTC".into(),
                        });
                        if empty {
                            page.total = QuoteBreakdown::default();
                            page.rows.clear();
                        }
                        let mut expected = auto.map_or_else(
                            || title.to_owned(),
                            |title| {
                                format!(
                                    "<b>{}</b> · 01.01.1970 · 00:00—00:59 UTC",
                                    title.replace('<', "&lt;").replace('>', "&gt;")
                                )
                            },
                        );
                        if basis == ReportBasis::Open {
                            expected.push_str(" · <i>By open date</i>");
                        }
                        let html = super::report_html(&page);
                        assert!(html.starts_with(&format!("<p>{expected}</p>")), "{html}");
                        assert_eq!(
                            html.matches("01.01.1970 · 00:00—00:59").count(),
                            1,
                            "{html}"
                        );
                        assert!(!html.contains("<caption>"), "{html}");
                        let after_title = &html[html.find("</p>").unwrap() + 4..];
                        assert!(
                            after_title.starts_with(if empty {
                                "<p>No closed trades in this period</p>"
                            } else {
                                "<table compact>"
                            }),
                            "{html}"
                        );
                        assert!(super::rich_message_fits(&html), "{html}");
                    }
                }
            }
        }
    }
}

/// Missing a locale key or using a bare period would hide report identity in localized previews.
/// Scope labels must stay escaped and automatic titles must not receive a second report word.
#[test]
fn report_preview_titles_are_localized() {
    for (locale, report, cores, days) in [
        ("ru", "Отчёт", "Ядра", "Дни"),
        ("en", "Report", "Cores", "Days"),
        ("es", "Informe", "Núcleos", "Días"),
        ("uk", "Звіт", "Ядра", "Дні"),
        ("tr", "Rapor", "Çekirdekler", "Günler"),
        ("pt", "Relatório", "Núcleos", "Dias"),
        ("vi", "Báo cáo", "Core", "Ngày"),
        ("zh", "报告", "内核", "每日"),
    ] {
        let _locale = crate::test_locale::force(locale);
        for (by_exchange, daily, scope, title) in [
            (true, false, None, report.to_owned()),
            (false, false, None, format!("{report} · {cores}")),
            (false, true, None, format!("{report} · {days}")),
            (
                true,
                false,
                Some("Desk <A>"),
                format!("{report} · Desk &lt;A&gt;"),
            ),
        ] {
            let mut page = layout_page(ReportLayout::default());
            page.request.by_exchange = by_exchange;
            page.request.daily = daily;
            page.scope_label = scope.map(str::to_owned);
            page.to = 3599;
            let html = super::report_html(&page);
            assert!(
                html.starts_with(&format!("<p><b>{title}</b> · 01.01.1970 · 00:00—00:59</p>")),
                "{locale}: {html}"
            );
            page.caption = Some(super::AutoCaption {
                title: "Auto <report>".into(),
                zone: "UTC".into(),
            });
            let html = super::report_html(&page);
            assert!(
                html.starts_with(
                    "<p><b>Auto &lt;report&gt;</b> · 01.01.1970 · 00:00—00:59 UTC</p>"
                ),
                "{locale}: {html}"
            );
        }
    }
}

/// Bypassing the shared period formatter would leave the builder's date and clock run together.
#[test]
fn report_builder_preview_separates_date_from_time() {
    let _locale = crate::test_locale::force("en");
    let mut page = layout_page(ReportLayout::default());
    page.to = 3599;
    assert_eq!(
        super::render::preview_table(&page).caption,
        "01.01.1970 · 00:00—00:59"
    );
}

/// Ignoring the preview paragraph in fit accounting could send a page over Telegram's block cap.
#[test]
fn report_preview_paragraph_counts_toward_block_limit() {
    let at_limit = format!(
        "<p>Report title</p><table compact>{}</table>",
        "<tr><td>row</td></tr>".repeat(498)
    );
    assert_eq!(super::render::rich_message_blocks(&at_limit), 500);
    assert!(super::rich_message_fits(&at_limit));
    assert!(!super::rich_message_fits(&format!(
        "{at_limit}<p>Page 2/2</p>"
    )));
}

/// Reordering or ignoring saved columns must change neither header nor numeric cell order.
#[test]
fn report_layout_columns_follow_saved_order_and_skip_future_ids() {
    let _locale = crate::test_locale::force("en");
    let page = layout_page(ReportLayout {
        columns: vec![ReportColumn::Trades, ReportColumn::Volume],
        ..Default::default()
    });
    let html = super::report_html(&page);
    let table = html.split("</table>").next().unwrap();
    assert!(table.contains("<th align=\"right\">Trades</th><th align=\"right\">Volume</th></tr>"));
    assert!(table.contains(
        "<tr><td>Fixture</td><td align=\"right\">2</td><td align=\"right\">1 234$</td></tr>"
    ));
    assert!(!table.contains("Profit / loss"));
    assert!(!table.contains("+20.00$"));
    let page = layout_page(ReportLayout {
        columns: vec![
            ReportColumn::Profit,
            ReportColumn::Other("fees".into()),
            ReportColumn::Trades,
        ],
        ..Default::default()
    });
    let row = super::render::row_html(&page.rows[0], true, &page.layout);
    assert_eq!(
        row,
        "<tr><td>Fixture</td><td align=\"right\">+20.00$</td><td align=\"right\">2</td></tr>"
    );
    let html = super::report_html(&page);
    assert!(
        html.contains("<th align=\"right\">Profit / loss</th><th align=\"right\">Trades</th></tr>")
    );
    assert!(!html.contains("fees"));
}

/// Using the details' average amount in the configurable column would misstate return.
#[test]
fn report_average_column_shows_percent_and_missing_values_stay_unvalued() {
    let _locale = crate::test_locale::force("en");
    let mut page = layout_page(ReportLayout {
        columns: vec![ReportColumn::Average, ReportColumn::Volume],
        ..Default::default()
    });
    // Average order size is 200 / 2 = 100 BTC; 20 BTC total profit is 20% of that size.
    assert_eq!(
        super::render::row_html(&page.rows[0], true, &page.layout),
        "<tr><td>Fixture</td><td align=\"right\">+20.0%</td><td align=\"right\">1 234$</td></tr>"
    );
    page.rows = vec![super::Row::Line(
        None,
        "Missing".into(),
        QuoteBreakdown::default(),
    )];
    let missing = super::render::escape(&crate::t!("telegram.report_unvalued"));
    assert_eq!(
        super::render::row_html(&page.rows[0], true, &page.layout),
        format!(
            "<tr><td>Missing</td><td align=\"right\">{missing}</td><td align=\"right\">{missing}</td></tr>"
        )
    );
}

/// The native column shows a row's own quote currency and leaves the mixed-currency total empty.
#[test]
fn report_native_column_shows_quote_currency_and_blank_total() {
    let _locale = crate::test_locale::force("en");
    let page = layout_page(ReportLayout {
        columns: vec![ReportColumn::Native, ReportColumn::Trades],
        ..Default::default()
    });
    assert_eq!(
        super::render::row_html(&page.rows[0], true, &page.layout),
        "<tr><td>Fixture</td><td align=\"right\">+20.00000000\u{a0}BTC</td><td align=\"right\">2</td></tr>"
    );
    let empty = super::Row::Line(None, "Empty".into(), QuoteBreakdown::default());
    assert_eq!(
        super::render::row_html(&empty, true, &page.layout),
        "<tr><td>Empty</td><td align=\"right\">0</td><td align=\"right\">0</td></tr>"
    );
    let html = super::report_html(&page);
    let table = html.split("</table>").next().unwrap();
    assert!(table.contains(&format!(
        "<th align=\"right\">{}</th><th align=\"right\">Trades</th></tr>",
        crate::t!("telegram.report_native_col")
    )));
    assert!(table.contains(
        "<tr><th align=\"left\"><b>Total</b></th><th align=\"right\"></th><th align=\"right\"><b>2</b></th></tr>"
    ));
}

/// Total placement and spacer rows must follow the saved layout without losing band shading.
#[test]
fn report_total_band_and_gap_follow_saved_placement() {
    let _locale = crate::test_locale::force("en");
    let total = "<tr><th align=\"left\"><b>Total</b></th><th align=\"right\"><b>+20.00$</b></th><th align=\"right\"><b>2</b></th></tr>";
    let row = "<tr><td>Fixture</td><td align=\"right\">+20.00$</td><td align=\"right\">2</td></tr>";
    for place in [TotalPlace::Bottom, TotalPlace::Top] {
        for separation in [TotalSeparation::Band, TotalSeparation::GapBand] {
            let page = layout_page(ReportLayout {
                total: place,
                separation,
                ..Default::default()
            });
            let html = super::report_html(&page);
            let table = html.split("</table>").next().unwrap();
            let gap = if separation == TotalSeparation::GapBand {
                "<tr><td colspan=\"3\">&#160;</td></tr>"
            } else {
                ""
            };
            let expected = if place == TotalPlace::Top {
                format!("{total}{gap}{row}")
            } else {
                format!("{row}{gap}{total}")
            };
            assert!(table.ends_with(&expected), "{table}");
            assert_eq!(
                table.matches("<tr>").count(),
                if gap.is_empty() { 3 } else { 4 }
            );
        }
    }
}

/// Losing explicit total bolding would make its band blend into an ordinary group band.
#[test]
fn report_total_band_is_bold_while_group_band_is_unchanged() {
    let _locale = crate::test_locale::force("en");
    let mut page = layout_page(ReportLayout::default());
    page.rows = vec![super::Row::Group("Group".into(), page.total.clone())];
    let html = super::report_html(&page);
    assert!(html.contains("<tr><th align=\"right\">Group</th><th align=\"right\">+20.00$</th><th align=\"right\">2</th></tr>"));
    assert!(html.contains("<tr><th align=\"left\"><b>Total</b></th><th align=\"right\"><b>+20.00$</b></th><th align=\"right\"><b>2</b></th></tr>"));
}

/// Withholding a single native bucket would hide usable volume; mixing currencies must not
/// invent a unified amount. Stablecoin rounding and crypto precision match trade cards.
#[test]
fn report_volume_falls_back_to_one_native_quote_only() {
    let _locale = crate::test_locale::force("en");
    let page = layout_page(ReportLayout {
        columns: vec![ReportColumn::Volume],
        ..Default::default()
    });
    let bucket = |currency, amount| moon_core::db::QuoteVolume {
        currency,
        amount,
        orders: 1,
        reconstructed: 1,
    };
    let btc = bucket(moon_core::db::QuoteCurrency::btc(), 0.01234567);
    let usdt = bucket(moon_core::db::QuoteCurrency::usdt(), 1234.4);
    for (buckets, expected) in [
        (vec![btc], "0.01234567 BTC".to_string()),
        (vec![usdt], "1 234$".to_string()),
        (
            vec![bucket(
                moon_core::db::QuoteCurrency::from_report_ordinal(8).expect("USDC"),
                5992.5,
            )],
            "5 993$".to_string(),
        ),
        (
            vec![bucket(moon_core::db::QuoteCurrency::usdt(), 0.12)],
            "0.12$".to_string(),
        ),
        (
            vec![btc, usdt],
            crate::t!("telegram.report_unvalued").to_string(),
        ),
        (vec![], crate::t!("telegram.report_unvalued").to_string()),
    ] {
        let mut total = page.total.clone();
        total.traded_volume.usdt = None;
        total.traded_volume.eligible_orders = buckets.len() as i64;
        total.traded_volume.reconstructed_orders = buckets.len() as i64;
        total.traded_volume.totals = buckets;
        let row = super::Row::Line(None, "Native".into(), total);
        assert_eq!(
            super::render::row_html(&row, true, &page.layout),
            format!("<tr><td>Native</td><td align=\"right\">{expected}</td></tr>")
        );
    }
}

/// A partly rebuilt scope prints its rebuilt subtotal marked with the trades it leaves out (unknown
/// quotes included); a scope that rebuilt nothing stays unvalued. One liquidation among a row's
/// trades used to blank the whole cell.
#[test]
fn report_native_volume_marks_a_partial_scope_and_withholds_an_empty_one() {
    let _locale = crate::test_locale::force("en");
    let page = layout_page(ReportLayout {
        columns: vec![ReportColumn::Volume],
        ..Default::default()
    });
    // The wording is pinned as a literal, so a lost key or a dropped placeholder fails here.
    for (eligible, reconstructed, unknown, expected) in [
        (2, 1, 0, "0.01 BTC (left out: 1)".to_string()),
        (3, 1, 2, "0.01 BTC (left out: 4)".to_string()),
        (2, 0, 0, crate::t!("telegram.report_unvalued").to_string()),
        (0, 0, 0, crate::t!("telegram.report_unvalued").to_string()),
        (1, 1, 0, "0.01 BTC".to_string()),
    ] {
        let mut total = page.total.clone();
        total.traded_volume = moon_core::db::TradedVolume {
            totals: vec![moon_core::db::QuoteVolume {
                currency: moon_core::db::QuoteCurrency::btc(),
                amount: 0.01,
                orders: eligible,
                reconstructed,
            }],
            eligible_orders: eligible,
            reconstructed_orders: reconstructed,
            unknown_orders: unknown,
            ..Default::default()
        };
        let row = super::Row::Line(None, "Native".into(), total);
        assert_eq!(
            super::render::row_html(&row, true, &page.layout),
            format!("<tr><td>Native</td><td align=\"right\">{expected}</td></tr>")
        );
    }
}

/// Group styles must preserve current right-aligned bands or render bold left-aligned cells.
#[test]
fn report_group_rows_follow_saved_style() {
    let _locale = crate::test_locale::force("en");
    let mut page = layout_page(ReportLayout::default());
    let row = super::Row::Group("Group & name".into(), page.total.clone());
    assert_eq!(
        super::render::row_html(&row, true, &page.layout),
        "<tr><th align=\"right\">Group &amp; name</th><th align=\"right\">+20.00$</th><th align=\"right\">2</th></tr>"
    );
    page.layout.group_row = GroupRowStyle::BoldLeft;
    assert_eq!(
        super::render::row_html(&row, true, &page.layout),
        "<tr><td><b>Group &amp; name</b></td><td align=\"right\"><b>+20.00$</b></td><td align=\"right\"><b>2</b></td></tr>"
    );
}

/// Four-column pages with a spacer must be sized by their actual markup, including group headers.
#[test]
fn report_four_columns_page_within_rich_message_caps_and_auto_uses_layout() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);").unwrap();
    for id in 1..=300 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,1,150,1,100,0)",
            rusqlite::params![
                id,
                format!("Desk {id:03} / a long account name of this core")
            ],
        )
        .unwrap();
    }
    let layout = ReportLayout {
        columns: vec![
            ReportColumn::Trades,
            ReportColumn::Volume,
            ReportColumn::Average,
            ReportColumn::Profit,
        ],
        separation: TotalSeparation::GapBand,
        total: TotalPlace::Top,
        group_row: GroupRowStyle::BoldLeft,
    };
    let groups = vec![moon_core::config::CoreGroup {
        name: "Group with a long header".into(),
        cores: (1..=300).collect(),
    }];
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let mut seen = 0;
    loop {
        let page = super::read_page_with(
            &conn,
            request.clone(),
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            layout.clone(),
            &Default::default(),
            &groups,
            crate::HostKind::Station,
            |cores| {
                cores.sort_by_key(|(id, _)| *id);
                (Default::default(), super::TelegramReportAccess::Owner)
            },
        )
        .unwrap();
        let html = super::report_html(&page);
        assert!(super::rich_message_fits(&html));
        assert!(html.starts_with("<p><b>Report · Cores</b> · "), "{html}");
        assert!(!html.contains("<caption>"), "{html}");
        assert!(html.contains("<th align=\"right\">Trades</th><th align=\"right\">Volume</th><th align=\"right\">Avg %</th><th align=\"right\">Profit / loss</th>"));
        assert!(html.contains("<tr><td colspan=\"5\">&#160;</td></tr>"));
        assert!(page.pages > 1);
        seen += page
            .rows
            .iter()
            .filter(|row| !matches!(row, super::Row::Group(..)))
            .count();
        request.page += 1;
        // `>=`: a page count that shrinks between two pages fails on `seen` instead of hanging.
        if request.page >= page.pages {
            break;
        }
    }
    assert_eq!(seen, 300);
    let inputs = super::AutoInputs {
        zone: TimeZone::UTC,
        basis: ReportBasis::Close,
        layout,
        order: moon_core::session::core_order::CoreOrder::new(
            &moon_core::config::AppConfig::headless(Vec::new()),
        ),
        names: Default::default(),
        venues: Default::default(),
        groups,
        host: crate::HostKind::Station,
    };
    let window = moon_core::telegram::report::AutoWindow {
        at: 201,
        from: 100,
        to: 200,
        period: Period::Today,
    };
    let auto = super::read_auto_report(
        &conn,
        &window,
        super::AutoCaption {
            title: "Auto".into(),
            zone: "UTC".into(),
        },
        &inputs,
        moon_core::config::telegram_menu::ReportView::Cores,
        &super::TelegramReportAccess::Owner,
    )
    .unwrap()
    .unwrap();
    assert!(super::rich_message_fits(&auto.html));
    assert!(auto.html.starts_with("<p><b>Auto</b> · "), "{}", auto.html);
    assert!(!auto.html.contains("<caption>"));
    assert!(auto.html.contains("<th align=\"right\">Trades</th><th align=\"right\">Volume</th><th align=\"right\">Avg %</th><th align=\"right\">Profit / loss</th>"));
    assert!(auto.html.contains("<tr><td colspan=\"5\">&#160;</td></tr>"));
}

/// A viewer never receives another client's rows or money, including daily and exchange totals.
#[test]
fn viewer_membership_filters_every_report_view_and_total() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'Client core',1,150,7,100,0),(2,'Private other client',1,150,900,100,0),(3,'Archived other client',1,150,800,100,0);").unwrap();
    let venues = std::collections::HashMap::from([
        (1, moon_core::venue::CoreVenue::identify(2, "", None)),
        (2, moon_core::venue::CoreVenue::identify(6, "", None)),
    ]);
    for (daily, by_exchange) in [(false, false), (false, true), (true, false)] {
        let mut request = ReportRequest::new(Period::Today, daily);
        request.by_exchange = by_exchange;
        let page = super::read_page_on(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            &Default::default(),
            |_| (venues.clone(), super::TelegramReportAccess::Viewer(vec![1])),
        )
        .unwrap();
        assert_eq!(page.total.orders, 1);
        assert_eq!(page.total.totals[0].profit, 7.0);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].total().totals[0].profit, 7.0);
        let Response::Rich { html, .. } = render(
            &page,
            crate::HostKind::Terminal,
            nav(crate::HostKind::Terminal, true),
        ) else {
            panic!("expected report");
        };
        assert!(!html.contains("other client"));
        assert!(!html.contains("900"));
        assert!(!html.contains("800"));
    }
}

/// Empty grants, stale core IDs, and another client's old exchange callback all fail closed.
#[test]
fn viewer_empty_or_unavailable_scope_never_becomes_global() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'Client',1,150,7,100,0),(2,'Private',1,150,900,100,0);").unwrap();
    for ids in [vec![], vec![99], vec![1]] {
        let mut request = ReportRequest::new(Period::Today, false);
        let viewer_core = ids == vec![1];
        if viewer_core {
            request.scope = moon_core::telegram::report::ReportScope::Venue(
                moon_core::feed::ExchangeId::new(6),
            );
        }
        let page = super::read_page_on(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            &Default::default(),
            |_| {
                (
                    std::collections::HashMap::from([
                        (1, moon_core::venue::CoreVenue::identify(2, "", None)),
                        (2, moon_core::venue::CoreVenue::identify(6, "", None)),
                    ]),
                    super::TelegramReportAccess::Viewer(ids),
                )
            },
        )
        .unwrap();
        assert_eq!(page.total.orders, 0);
        assert!(page.rows.is_empty());
        if viewer_core {
            assert_eq!(
                page.drilldowns.len(),
                1,
                "the viewer's own exchanges stay on the keyboard"
            );
            assert_ne!(
                page.drilldowns[0].1,
                moon_core::telegram::report::ReportScope::Venue(moon_core::feed::ExchangeId::new(
                    6
                ))
            );
        } else {
            assert!(page.drilldowns.is_empty());
        }
    }
}

/// Putting the total first or summing only visible rows would break the report's footer.
/// Nonempty views keep translated column titles and shaded totals; empty periods keep the notice.
#[test]
fn full_total_is_the_tables_last_row_under_column_titles() {
    let _locale = crate::test_locale::force("en");
    let total = QuoteBreakdown {
        orders: 12,
        valuation: Some(ValuationCoverage {
            eligible_orders: 12,
            valued_orders: 12,
            unavailable_orders: 0,
            usdt: Some(UsdtTotal {
                profit: 123.45,
                spent: Some(1200.0),
            }),
        }),
        ..Default::default()
    };
    let page = || Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: total.clone(),
        rows: vec![super::Row::Line(
            None,
            "Visible row".into(),
            QuoteBreakdown::from_groups([(Some(0), 1.0, 1)]),
        )],
        pages: 2,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    for (daily, by_exchange, title) in [
        (false, false, "Cores"),
        (false, true, "Exchanges"),
        (true, false, "Date"),
    ] {
        for empty in [false, true] {
            let mut shown = page();
            shown.request.daily = daily;
            shown.request.by_exchange = by_exchange;
            if empty {
                shown.rows.clear();
                shown.total = QuoteBreakdown::default();
            }
            let Response::Rich { html, .. } = render(
                &shown,
                crate::HostKind::Terminal,
                nav(crate::HostKind::Terminal, true),
            ) else {
                panic!("expected report")
            };
            if empty {
                assert!(html.contains("No closed trades in this period"));
                assert!(!html.contains("<table"));
                continue;
            }
            let table_start = html.find("<table").unwrap();
            let table_end = html.find("</table>").unwrap();
            let table = &html[table_start..table_end];
            let header = &table[table.find("<tr>").unwrap()..];
            assert!(header.starts_with(&format!(
                "<tr><th align=\"left\">{title}</th><th align=\"right\">Profit / loss</th><th align=\"right\">Trades</th></tr>"
            )), "{table}");
            let footer = &table[table.rfind("<tr>").unwrap()..];
            let (profit, trades) = if empty {
                ("0.00$", 0)
            } else {
                ("+123.45$", 12)
            };
            assert_eq!(
                footer,
                format!(
                    "<tr><th align=\"left\"><b>Total</b></th><th align=\"right\"><b>{profit}</b></th><th align=\"right\"><b>{trades}</b></th></tr>"
                )
            );
            if !empty {
                assert!(table.find("Visible row").unwrap() < table.find("+123.45").unwrap());
            }
            assert!(!html[..table_start].contains("+123.45"));
            assert_eq!(
                html.matches("<details>").count(),
                1,
                "calculation explanation belongs in Help"
            );
        }
    }
}

/// Inline navigation changes the current report, never duplicates global period selection.
#[test]
fn inline_buttons_keep_the_current_period() {
    let mut request = ReportRequest::new(Period::Yesterday, false);
    request.window = Some((0, 1));
    let page = Page {
        request,
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: QuoteBreakdown::default(),
        rows: Vec::new(),
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
    else {
        panic!("expected inline navigation")
    };
    for button in markup.inline_keyboard.into_iter().flatten() {
        let request =
            ReportRequest::parse_callback(button.callback_data.as_deref().unwrap()).unwrap();
        assert_eq!(
            request.period,
            Period::Yesterday,
            "{} changed the period",
            button.text
        );
        assert_eq!(
            request.window, page.request.window,
            "inline navigation must not refresh a preset"
        );
    }
}

/// Even an unavailable average must disclose that all entries were excluded.
#[test]
fn unavailable_average_keeps_nonzero_exclusion_disclosure() {
    let _locale = crate::test_locale::force("en");
    let total = QuoteBreakdown::from_groups([(Some(0), 0.1, 2)]);
    assert!(total.average_order_return().is_none());
    let page = Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: total.clone(),
        rows: vec![super::Row::Line(None, "Fixture".into(), total)],
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected report")
    };
    let coverage = rust_i18n::t!(
        "telegram.report_average_coverage",
        counted = 0,
        excluded = 2
    )
    .to_string();
    assert!(html.contains(&super::render::escape(&coverage)));
}

/// Dollar-denominated subtotals should not expose eight-decimal replica noise.
#[test]
fn detail_money_uses_readable_currency_precision() {
    let total = QuoteBreakdown {
        totals: vec![moon_core::db::QuoteTotal {
            currency: moon_core::db::QuoteCurrency::usdt(),
            profit: 47.58247420,
            orders: 158,
        }],
        orders: 158,
        ..Default::default()
    };
    assert_eq!(super::render::native(&total), "+47.58 USDT");
    let btc = QuoteBreakdown {
        totals: vec![moon_core::db::QuoteTotal {
            currency: moon_core::db::QuoteCurrency::btc(),
            profit: 0.00001234,
            orders: 1,
        }],
        orders: 1,
        ..Default::default()
    };
    assert_eq!(super::render::native(&btc), "+0.00001234 BTC");
}

/// Idle rows interleaved with zero-profit activity neither take a row nor disappear from totals, and
/// a core list that fits the message is one page, not six-row pages.
#[test]
fn inactive_cores_do_not_consume_page_slots() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);").unwrap();
    for id in 1..=18 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,1,?3,0,100,0)",
            rusqlite::params![id, id.to_string(), if id % 2 == 1 { 150 } else { 99 }],
        )
        .unwrap();
    }
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let page = super::read_page_on(
        &conn,
        request,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |rows| {
            rows.sort_by_key(|(id, _)| *id);
            (Default::default(), super::TelegramReportAccess::Owner)
        },
    )
    .unwrap();
    assert_eq!(page.total.orders, 9);
    assert_eq!(page.pages, 1);
    assert_eq!(
        page.rows.iter().map(|row| row.name()).collect::<Vec<_>>(),
        vec!["1", "3", "5", "7", "9", "11", "13", "15", "17"]
    );
}

/// Exchange aggregation keeps zero-profit activity, drops idle groups, and never broadens a missing scope.
#[test]
fn exchanges_group_real_identities_and_filter_idle_groups_before_paging() {
    use moon_core::{feed::ExchangeId, telegram::report::ReportScope, venue::CoreVenue};
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);
    INSERT INTO orders_rep VALUES (1,'Misleading Bybit name',1,150,10,100,0),(2,'Second',1,150,-10,100,0),(3,'Idle',1,99,1000,100,0),(4,'Archive',1,150,7,100,0);").unwrap();
    let venues = std::collections::HashMap::from([
        (1, CoreVenue::identify(2, "", None)),
        (2, CoreVenue::identify(2, "", None)),
        (3, CoreVenue::identify(6, "", None)),
    ]);
    let request = ReportRequest::new(Period::Today, false);
    let page = super::read_page_on(
        &conn,
        request.clone(),
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |_| (venues.clone(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(page.total.orders, 3);
    assert_eq!(page.rows.len(), 2);
    let zero = page
        .rows
        .iter()
        .find(|row| row.total().orders == 2)
        .unwrap();
    assert_eq!(zero.total().totals[0].profit, 0.0);
    assert_eq!(page.drilldowns.len(), 2);
    let mut scoped = request;
    scoped.scope = ReportScope::Venue(ExchangeId::new(13));
    scoped.by_exchange = false;
    let empty = super::read_page_on(
        &conn,
        scoped,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |_| (venues, super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(empty.total.orders, 0);
    assert!(empty.rows.is_empty());
}

/// Reinterpreting a frozen leap-year window in UTC+1 must retain its last partial day.
#[test]
fn daily_pages_include_partial_day_after_zone_change() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let mut request = ReportRequest::dates("2024-01-01", "2024-12-31").unwrap();
    let (from, to) = request.bounds(0, &TimeZone::UTC).unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);").unwrap();
    conn.execute(
        "INSERT INTO orders_rep VALUES (1,'Fixture',1,?1,1,100,0)",
        [to],
    )
    .unwrap();
    request.daily = true;
    request.page = 36;
    let page = super::read_page_on(
        &conn,
        request,
        from,
        to,
        &jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
        ReportBasis::Close,
        &Default::default(),
        |_| (Default::default(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(page.rows.last().unwrap().name(), "2025-01-01");
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.total.orders, 1);
    assert_eq!(page.rows.last().unwrap().total().orders, 1);
}

/// A month of daily rows and a handful of exchanges fit one message.
#[test]
fn breakdown_views_render_every_row_until_the_rich_message_limit() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);").unwrap();
    let mut daily = ReportRequest::dates("2026-01-01", "2026-01-31").unwrap();
    daily.daily = true;
    daily.by_exchange = false;
    let (from, to) = daily.bounds(0, &TimeZone::UTC).unwrap();
    for day in 0..31 {
        let closedate = from + day * 86_400 + 3_600;
        conn.execute(
            "INSERT INTO orders_rep VALUES (1,'Fixture',?1,?2,1,100,0)",
            rusqlite::params![day + 1, closedate],
        )
        .unwrap();
    }
    let page = super::read_page_on(
        &conn,
        daily,
        from,
        to,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |_| (Default::default(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(page.rows.len(), 31);
    assert_eq!(page.pages, 1);
    let Response::Rich { html, keyboard, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    assert!(
        super::rich_message_fits(&html),
        "chars={} blocks={}",
        html.chars().count(),
        super::render::rich_message_blocks(&html)
    );
    assert!(!html.contains(&rust_i18n::t!("telegram.report_page").to_string()));
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = keyboard else {
        panic!("expected inline navigation")
    };
    assert!(markup.inline_keyboard.iter().flatten().all(|button| {
        ReportRequest::parse_callback(button.callback_data.as_deref().unwrap())
            .unwrap()
            .page
            == 0
    }));

    conn.execute("DELETE FROM orders_rep", []).unwrap();
    let codes = [2_u8, 3, 4, 5, 6, 7];
    let mut venues = std::collections::HashMap::new();
    for (index, code) in codes.into_iter().enumerate() {
        let id = (index as u64) + 1;
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,1,150,1,100,0)",
            rusqlite::params![id as i64, format!("core-{id}")],
        )
        .unwrap();
        venues.insert(id, moon_core::venue::CoreVenue::identify(code, "", None));
    }
    let request = ReportRequest::new(Period::Today, false);
    let page = super::read_page_on(
        &conn,
        request,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |_| (venues.clone(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(page.rows.len(), 6);
    assert_eq!(page.pages, 1);
    let Response::Rich { html, keyboard, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    assert!(
        super::rich_message_fits(&html),
        "chars={} blocks={}",
        html.chars().count(),
        super::render::rich_message_blocks(&html)
    );
    assert!(!html.contains(&rust_i18n::t!("telegram.report_page").to_string()));
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = keyboard else {
        panic!("expected inline navigation")
    };
    assert!(markup.inline_keyboard.iter().flatten().all(|button| {
        !button
            .callback_data
            .as_deref()
            .and_then(ReportRequest::parse_callback)
            .is_some_and(|request| request.page > 0)
    }));
}

/// Half a year of daily rows exceeds Telegram's 500-block cap, so the report pages — with the
/// largest page that fits, not six rows.
#[test]
fn oversized_daily_report_still_pages() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);").unwrap();
    let mut request = ReportRequest::dates("2026-01-01", "2026-06-30").unwrap();
    request.daily = true;
    request.by_exchange = false;
    let (from, to) = request.bounds(0, &TimeZone::UTC).unwrap();
    let days = ((to - from) / 86_400) + 1;
    for day in 0..days {
        let closedate = from + day * 86_400 + 3_600;
        conn.execute(
            "INSERT INTO orders_rep VALUES (1,'Fixture',?1,?2,1,100,0)",
            rusqlite::params![day + 1, closedate.min(to)],
        )
        .unwrap();
    }
    let page = super::read_page_on(
        &conn,
        request,
        from,
        to,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |_| (Default::default(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert!(
        page.pages > 1,
        "expected paging after {} active days, got {} pages / {} rows",
        days,
        page.pages,
        page.rows.len()
    );
    assert!(page.rows.len() > 6, "got {} rows per page", page.rows.len());
    assert!(super::rich_message_fits(&super::report_html(&page)));
    let Response::Rich { html, keyboard, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    assert!(html.contains(&rust_i18n::t!("telegram.report_page").to_string()));
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = keyboard else {
        panic!("expected inline navigation")
    };
    assert!(markup.inline_keyboard.iter().flatten().any(|button| {
        ReportRequest::parse_callback(button.callback_data.as_deref().unwrap())
            .unwrap()
            .page
            == 1
    }));
}

/// A core roster too long for one message pages with pages far larger than six rows, and every
/// page it makes fits the rich-message caps.
///
/// Mutation: restore the fixed six-row page for cores. The roster then needs 50 pages.
///
/// The page count follows the rendered text's length (Spanish makes 5 pages of this roster,
/// English 4), so the test holds the locale: a neighbour switching it between two pages once made
/// the count shrink under the loop, which then never reached its exit and hung the suite.
#[test]
fn an_oversized_core_list_pages_with_large_fitting_pages() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);").unwrap();
    for id in 1..=300 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,1,150,1,100,0)",
            rusqlite::params![
                id,
                format!("Desk {id:03} / a long account name of this core")
            ],
        )
        .unwrap();
    }
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let mut seen = 0;
    let mut page_index = 0;
    loop {
        request.page = page_index;
        let page = super::read_page_on(
            &conn,
            request.clone(),
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            &Default::default(),
            |rows| {
                rows.sort_by_key(|(id, _)| *id);
                (Default::default(), super::TelegramReportAccess::Owner)
            },
        )
        .unwrap();
        assert!(page.pages > 1 && page.pages < 50, "{} pages", page.pages);
        assert!(super::rich_message_fits(&super::report_html(&page)));
        seen += page.rows.len();
        page_index += 1;
        // `>=`: a page count that shrinks between two pages fails on `seen` instead of hanging.
        if page_index >= page.pages {
            break;
        }
    }
    assert_eq!(
        seen, 300,
        "every core appears exactly once across the pages"
    );
}

/// Small native averages must retain significant digits and exclude uncounted entries.
#[test]
fn native_average_keeps_small_btc_amount_visible() {
    let mut total = QuoteBreakdown::from_groups([(Some(0), 0.0001, 2)]);
    total.entry_spend = moon_core::db::EntrySpend {
        totals: vec![moon_core::db::QuoteSpend {
            currency: moon_core::db::QuoteCurrency::btc(),
            spent: 0.001,
            profit: 0.0001,
            orders: 1,
        }],
        counted_orders: 1,
        ..Default::default()
    };
    let page = Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: total.clone(),
        rows: vec![super::Row::Line(None, "Fixture".into(), total)],
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    assert!(html.replace("&#160;", " ").contains("0.001 BTC"));
    assert!(!html.replace("&#160;", " ").contains("0.00 BTC"));
}

/// The production reader excludes open/emulator/deleted rows, keeps the total global, and clamps a
/// stale page index to the pages that exist.
#[test]
fn report_reader_preserves_filters_and_full_total_across_pages() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
        core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, buydate INTEGER,
        profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER, deleted INTEGER
    );
    INSERT INTO orders_rep VALUES (1,'First',1,100,50,10,100,0,0,0),
      (1,'First',2,200,50,-3,100,0,0,0),
      (1,'First',3,0,50,1000,100,0,0,0),
      (1,'First',4,150,50,1000,100,0,1,0),
      (1,'First',5,150,50,1000,100,0,0,1),
      (1,'First',6,201,50,1000,100,0,0,0);",
    )
    .unwrap();
    for id in 2..=12 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,'Other',1,150,50,1,100,0,0,0)",
            [id],
        )
        .unwrap();
    }
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let first = super::read_page_on(
        &conn,
        request.clone(),
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |rows| {
            rows.sort_by_key(|(id, _)| *id);
            (Default::default(), super::TelegramReportAccess::Owner)
        },
    )
    .unwrap();
    assert_eq!(first.total.orders, 13);
    assert_eq!(first.total.totals[0].profit, 18.0);
    assert_eq!(first.rows.len(), 12);
    assert_eq!(first.pages, 1);
    assert_eq!(first.rows[0].total().orders, 2);
    assert_eq!(first.rows[0].total().totals[0].profit, 7.0);
    request.page = 1;
    let second = super::read_page_on(
        &conn,
        request,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &Default::default(),
        |rows| {
            rows.sort_by_key(|(id, _)| *id);
            (Default::default(), super::TelegramReportAccess::Owner)
        },
    )
    .unwrap();
    assert_eq!(second.request.page, 0);
    assert_eq!(second.total.orders, 13);
    assert_eq!(second.total.totals[0].profit, 18.0);
    assert_eq!(second.rows.len(), 12);
}
use moon_core::{
    db::{QuoteBreakdown, UsdtTotal, ValuationCoverage},
    telegram::{
        report::{Period, ReportRequest},
        runtime::Response,
    },
};

/// Ignoring the role in rich report or Help navigation would reinstall Status for a viewer.
#[test]
fn station_reports_and_help_limit_navigation_to_the_owner() {
    let page = Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: QuoteBreakdown::default(),
        rows: Vec::new(),
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    for locale in ["ru", "en", "es"] {
        let _locale = crate::test_locale::force(locale);
        let labels = crate::labels::telegram_labels(crate::HostKind::Station);
        for owner in [false, true] {
            for response in [
                render(
                    &page,
                    crate::HostKind::Station,
                    nav(crate::HostKind::Station, owner),
                ),
                super::help(
                    "UTC",
                    crate::HostKind::Station,
                    owner,
                    nav(crate::HostKind::Station, owner),
                ),
            ] {
                let Response::Rich { navigation, .. } = response else {
                    panic!("expected rich response")
                };
                let moon_core::telegram::api::ReplyMarkup::Reply(markup) = navigation.1 else {
                    panic!("expected the reply keyboard")
                };
                assert_eq!(
                    markup.keyboard.iter().flatten().any(|button| {
                        moon_core::telegram::commands::parse_reply_button(&button.text, &labels)
                            == moon_core::telegram::commands::ParsedCommand::StationStatus
                    }),
                    owner
                );
            }
            let Response::Rich { html, .. } = super::help(
                "UTC",
                crate::HostKind::Station,
                owner,
                nav(crate::HostKind::Station, owner),
            ) else {
                panic!("expected help")
            };
            assert_eq!(html.contains("<code>/status</code>"), owner);
        }
    }
}

/// Missing valuation must never display a native BTC subtotal as USDT or invent a zero: an
/// unvalued currency is stated in its own ticker, and unknown money stays unvalued.
#[test]
fn unvalued_and_unknown_money_is_not_a_usdt_total() {
    let _locale = crate::test_locale::force("en");
    let total = QuoteBreakdown::from_groups([(Some(0), 2.0, 1)]);
    assert_eq!(profit(&total), "+2.00000000\u{a0}BTC");
    let total = QuoteBreakdown::from_groups([(None, 2.0, 1)]).with_valuation(ValuationCoverage {
        eligible_orders: 0,
        valued_orders: 0,
        unavailable_orders: 0,
        usdt: Some(UsdtTotal {
            profit: 2.0,
            spent: None,
        }),
    });
    assert!(total.unified_usdt().is_none());
    assert_eq!(profit(&total), rust_i18n::t!("telegram.report_unvalued"));
}

/// Bot names are data, including markup, newlines, and excessive text.
#[test]
fn rich_report_escapes_names_and_bounds_long_labels() {
    let total = QuoteBreakdown::default();
    let page = Page {
        request: ReportRequest::new(Period::Today, false),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: total.clone(),
        rows: vec![super::Row::Line(
            None,
            format!("<b>&{}", "x".repeat(50_000)),
            total,
        )],
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    assert!(html.contains("&lt;b&gt;&amp;"));
    assert!(!html.contains("<b>&xxxx"));
    assert!(html.len() < 10_000);
}

/// The exchange drill-down keeps its two-button row beside the separate persistent mode control.
#[test]
fn collapsed_keyboard_hides_exchanges_until_opened() {
    let _locale = crate::test_locale::force("ru");
    let mut page = layout_page(Default::default());
    page.request.window = Some((0, 1));
    let binance = ReportScope::Venue(moon_core::feed::ExchangeId::new(2));
    page.drilldowns = vec![("EX-XX".into(), binance)];
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
    else {
        panic!("inline")
    };
    assert_eq!(markup.inline_keyboard.len(), 2);
    assert_eq!(markup.inline_keyboard[0][0].text, "Вид: Биржи ▾");
    assert_eq!(markup.inline_keyboard[0][1].text, "Биржа ▾");
    assert_eq!(markup.inline_keyboard[1][0].text, "🧩 Все ядра");
    let opened = ReportRequest::parse_callback(
        markup.inline_keyboard[0][1]
            .callback_data
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert!(opened.exchanges_open);
    assert!(!opened.select_view);
    page.request = opened;
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
    else {
        panic!("inline")
    };
    let picked = ReportRequest::parse_callback(
        markup.inline_keyboard[0][0]
            .callback_data
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(picked.scope, binance);
    assert!(picked.by_exchange, "an exchange opens the summary");
    assert!(!picked.exchanges_open);
    assert!(!picked.select_view);
    assert_eq!(picked.window, Some((0, 1)));
    page.total = Default::default();
    page.rows.clear();
    page.request.exchanges_open = false;
    page.request.scope = ReportScope::All;
    let html = report_html(&page);
    assert!(html.contains("За этот период закрытых сделок нет"));
    assert!(!html.contains("<table"));
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
    else {
        panic!("inline")
    };
    assert_eq!(markup.inline_keyboard.len(), 1);
    assert_eq!(markup.inline_keyboard[0].len(), 2);
}

/// Daily reports remain available from commands while the mockup's keyboard keeps only its actions.
#[test]
fn today_omits_daily_navigation() {
    for period in [Period::Today, Period::Month] {
        let mut page = layout_page(Default::default());
        page.request = ReportRequest::new(period, false);
        let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
        else {
            panic!("inline")
        };
        assert!(markup.inline_keyboard.iter().flatten().all(|button| {
            !ReportRequest::parse_callback(button.callback_data.as_deref().unwrap())
                .unwrap()
                .daily
        }));
    }
}

/// A core is one table row: its name keeps both ends, and the full name stays in the details.
///
/// Mutation: restore the full-width name row. The main table then has two rows per core, the
/// "every other line" layout.
#[test]
fn a_core_is_one_row_with_its_full_name_in_details() {
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let name = "Sample Desk / ACCOUNT No 11 with a long server name";
    let page = Page {
        request,
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: QuoteBreakdown::default(),
        rows: vec![
            super::Row::Line(None, name.into(), QuoteBreakdown::default()),
            super::Row::Line(None, "Short".into(), QuoteBreakdown::default()),
        ],
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected rich report")
    };
    let main = &html[..html.find("<details>").unwrap()];
    // Column titles, one row per core, then the total.
    assert_eq!(main.matches("<tr>").count(), 4, "titles, two cores, total");
    assert!(!main.contains("colspan"));
    assert!(main.contains("<tr><td>Sample D…ong server name</td>"));
    assert!(main.contains("<tr><td>Short</td>"));
    assert!(html.contains(&format!("<td colspan=\"2\"><b>{name}</b>")));
}

/// Deletable Help must not own the reply keyboard; accounting stays collapsed and escaped.
#[test]
fn help_keeps_the_reply_keyboard_on_a_separate_message() {
    let Response::Rich {
        html,
        keyboard,
        navigation,
    } = super::help(
        "<UTC>",
        crate::HostKind::Terminal,
        true,
        nav(crate::HostKind::Terminal, true),
    )
    else {
        panic!("expected rich help")
    };
    assert_eq!(html.matches("<details>").count(), 3);
    assert!(!html.contains("<details open"));
    assert!(html.contains("&lt;UTC&gt;"));
    assert!(matches!(
        navigation.1,
        moon_core::telegram::api::ReplyMarkup::Reply(_)
    ));
    assert!(!navigation.0.is_empty());
    assert!(matches!(
        keyboard,
        moon_core::telegram::api::ReplyMarkup::Inline(_)
    ));
}

/// A station's bot answers with the terminal off: its Help must not tell the chat to keep a
/// terminal running, nor point it to terminal settings for the Mini App.
#[test]
fn station_help_does_not_ask_for_a_running_terminal() {
    let _locale = crate::test_locale::force("en");
    let text = |host| {
        let Response::Rich { html, .. } = super::help("UTC", host, true, nav(host, true)) else {
            panic!("expected rich help")
        };
        html
    };
    let terminal = text(crate::HostKind::Terminal);
    let station = text(crate::HostKind::Station);
    assert!(terminal.contains("Keep the terminal running"));
    assert!(!station.contains("Keep the terminal running"));
    assert!(!station.contains("terminal settings"));
    assert!(station.contains("around the clock"));
    assert!(terminal.contains("terminal history"));
    assert!(!station.contains("terminal history"));
    assert!(station.contains("the station's history"));
    assert!(!crate::labels::report_help(crate::HostKind::Station).contains("terminal"));
}

/// A renamed core is listed under its configured name; a core no longer configured keeps the
/// name its rows stored.
#[test]
fn chat_report_names_a_renamed_core_by_its_configured_name() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'core-a-old',1,150,7,100,0),(1,'core-a-older',2,160,1,100,0),(2,'core-b-gone',3,150,2,100,0);").unwrap();
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let names = moon_core::db::CoreNames::from_pairs([(1, "core-a-renamed")]);
    let page = super::read_page_on(
        &conn,
        request,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        &names,
        |rows| {
            rows.sort_by_key(|(id, _)| *id);
            (Default::default(), super::TelegramReportAccess::Owner)
        },
    )
    .unwrap();
    let labels: Vec<&str> = page.rows.iter().map(|row| row.name()).collect();
    assert_eq!(labels, ["core-a-renamed", "core-b-gone"]);
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected report");
    };
    assert!(html.contains("core-a-renamed"));
    assert!(!html.contains("core-a-old"));
}

/// Filtering after LIMIT would let 600 newer unrelated trades hide this coin's three deals.
#[test]
fn mini_app_coin_window_filters_before_limit() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER);
        INSERT INTO orders_rep VALUES
        (1,'CORE_A',1,1,'XALPHA',100,600,1,100,1,0),
        (1,'CORE_A',2,2,'XALPHA',100,650,1,100,1,0),
        (1,'CORE_A',3,3,'XALPHA',100,700,1,100,1,0),
        (1,'CORE_A',4,4,'XALPHA',10,50,1,100,1,0),
        (1,'CORE_A',5,5,'XALPHA',100,2500,1,100,1,0),
        (2,'CORE_B',6,6,'XALPHA',100,800,1,100,1,0),
        (1,'CORE_A',7,7,'XALPHA_X',100,850,1,100,1,0),
        (1,'CORE_A',8,8,'XALPHA',100,900,1,100,1,1);").unwrap();
    for index in 0..600_i64 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (1,'CORE_A',?1,?1,'XBETA',100,?2,1,100,1,0)",
            (index + 100, index + 1000),
        )
        .unwrap();
    }
    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Viewer(vec![1]),
        Default::default(),
        50,
        Some(super::MiniTradeWindow {
            coin: "XALPHA".into(),
            from: 100,
            to: 2000,
        }),
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    assert_eq!(
        trades
            .iter()
            .map(|trade| (trade.core_uid, trade.coin.as_str(), trade.close_utc))
            .collect::<Vec<_>>(),
        vec![(1, "XALPHA", 700), (1, "XALPHA", 650), (1, "XALPHA", 600)]
    );
}

/// Limiting core-local times before UTC sorting hides newer closes on a peer with a lower offset.
#[test]
fn mini_app_coin_window_overreads_before_utc_sorting() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER);
        CREATE TABLE core_time_offset (core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER, observed_at INTEGER, source TEXT);
        INSERT INTO core_time_offset VALUES (1,0,3600,0,'fixture'),(2,0,0,0,'fixture');
        INSERT INTO orders_rep VALUES (2,'CORE_B',100,100,'XALPHA',8900,9000,1,100,1,0);").unwrap();
    for index in 0..50_i64 {
        conn.execute(
            "INSERT INTO orders_rep VALUES (1,'CORE_A',?1,?1,'XALPHA',11000,?2,1,100,1,0)",
            (index + 1, 12000 + index),
        )
        .unwrap();
    }
    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Viewer(vec![1, 2]),
        Default::default(),
        50,
        Some(super::MiniTradeWindow {
            coin: "XALPHA".into(),
            from: 8000,
            to: 10000,
        }),
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    assert_eq!(trades.len(), 50);
    assert_eq!((trades[0].core_uid, trades[0].close_utc), (2, 9000));
    assert_eq!(trades.last().unwrap().close_utc, 8401);
}

/// SQLite instructions between two calls of [`count_work`]'s counter.
const WORK_STEP: i32 = 100;

/// Count the work `conn` does from now on, in steps of [`WORK_STEP`] instructions.
fn count_work(conn: &mut rusqlite::Connection) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
    let work = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counted = work.clone();
    conn.progress_handler(
        WORK_STEP,
        Some(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            false
        }),
    )
    .unwrap();
    work
}

/// The newest trades of many cores must not cost a read of every trade they ever closed, and the
/// bound that saves it must not change a row: not among closes of one second, not for a chat whose
/// cores last traded long before everyone else's.
#[test]
fn mini_app_newest_trades_do_not_read_the_whole_history() {
    use std::sync::atomic::Ordering;

    let mut conn = scale::source_on(
        rusqlite::Connection::open_in_memory().unwrap(),
        20_000,
        1_700_000_000,
        // Two closes a second, so a cut at 50 rows and the floors land inside ties.
        1_700_010_031,
    );
    conn.execute_batch(
        "UPDATE orders_rep SET emulator = 1 WHERE newrecid % 3 = 0;
         INSERT INTO orders_rep SELECT 99, 'CORE_Z', newrecid, coin, buydate - 90000,
             closedate - 90000, channelname, 0, buyprice, sellprice, profitbtc, spentbtc, 0
             FROM orders_rep WHERE newrecid < 60;",
    )
    .unwrap();
    let work = count_work(&mut conn);
    let all = super::TelegramReportAccess::Owner;
    let quiet = super::TelegramReportAccess::Viewer(vec![99]);
    for (access, scope, most) in [(all, "1=1", 1_000), (quiet, "core_uid = 99", u64::MAX)] {
        let expected: Vec<(u64, i64)> = conn
            .prepare(&format!(
                "SELECT core_uid, newrecid FROM orders_rep WHERE emulator = 0 AND {scope}
                 ORDER BY closedate DESC, core_uid DESC, newrecid DESC LIMIT 50"
            ))
            .unwrap()
            .query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(expected.len(), 50);
        work.store(0, Ordering::Relaxed);
        let trades = super::read_mini_trades_on(
            &conn,
            &TimeZone::UTC,
            access,
            Default::default(),
            50,
            None,
            &mut crate::mini_app::read_clock::ReadClock::start("test"),
        )
        .unwrap();
        let steps = work.load(Ordering::Relaxed);
        assert_eq!(
            trades
                .iter()
                .map(|trade| (trade.core_uid, trade.new_rec_id))
                .collect::<Vec<_>>(),
            expected
        );
        assert!(
            steps <= most,
            "{steps} x {WORK_STEP} instructions for 50 rows"
        );
    }
}

/// Asking whether any row lies past the end of the period must not cost a read of every trade the
/// replica holds, and least of all when there is none.
#[test]
fn mini_app_report_of_a_day_does_not_read_the_whole_history() {
    use std::sync::atomic::Ordering;

    const DAY: i64 = 86_400;
    let from = 1_700_000_000;
    let to = from + 100 * DAY;
    let mut conn = scale::source(20_000, from, to);
    conn.execute_batch(
        // No row counts towards the volume, or its core, without a sell reason column.
        "ALTER TABLE orders_rep ADD COLUMN sellreason TEXT;
         CREATE TABLE core_time_offset (core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER,
             observed_at INTEGER, source TEXT);
         INSERT INTO core_time_offset SELECT DISTINCT core_uid, 0, 3600, 0, 'fixture'
             FROM orders_rep;",
    )
    .unwrap();
    let work = count_work(&mut conn);
    let report = super::read_mini_report_on(
        &conn,
        to - DAY,
        to,
        &TimeZone::UTC,
        &Default::default(),
        Default::default(),
        super::TelegramReportAccess::Owner,
        true,
        |rows| rows.sort_by_key(|(id, _)| *id),
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    assert!(report.total.orders > 0);
    assert_eq!(report.rows_after_to, Some(false));
    let steps = work.load(Ordering::Relaxed);
    assert!(
        steps <= 1_000,
        "{steps} x {WORK_STEP} instructions for a day"
    );
}

/// A read that fails slowly still names the step that took the time, not the wait after it.
#[test]
fn mini_app_failed_read_keeps_the_step_it_failed_in() {
    let mut conn = scale::source(10, 1_700_000_000, 1_700_000_100);
    conn.progress_handler(1, Some(|| true)).unwrap();
    let mut clock = crate::mini_app::read_clock::ReadClock::start("test");
    super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Owner,
        Default::default(),
        50,
        None,
        &mut clock,
    )
    .unwrap_err();
    assert!(format!("{clock:?}").contains("\"cores\""), "{clock:?}");
}

/// Mini App core rows and trades name a renamed core by its configured name on every trade.
#[test]
fn mini_app_names_a_renamed_core_by_its_configured_name() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, closedate INTEGER, buydate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER);
        INSERT INTO orders_rep VALUES (1,'core-a-old',1,1,'BTC',150,120,7,100,0,0),(1,'core-a-older',2,2,'ETH',160,120,1,100,0,0),(2,'core-b-gone',3,3,'SOL',170,120,2,100,0,0);").unwrap();
    let names = moon_core::db::CoreNames::from_pairs([(1, "core-a-renamed")]);

    let report = super::read_mini_report_on(
        &conn,
        100,
        200,
        &TimeZone::UTC,
        &names,
        Default::default(),
        super::TelegramReportAccess::Owner,
        false,
        |rows| rows.sort_by_key(|(id, _)| *id),
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    let cores: Vec<&str> = report
        .by_core
        .iter()
        .map(|(_, name, _, _)| name.as_str())
        .collect();
    assert_eq!(cores, ["core-a-renamed", "core-b-gone"]);

    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Owner,
        names,
        10,
        None,
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    let mut named: Vec<(u64, &str)> = trades
        .iter()
        .map(|trade| (trade.core_uid, trade.core_name.as_str()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        [
            (1, "core-a-renamed"),
            (1, "core-a-renamed"),
            (2, "core-b-gone")
        ]
    );
}

/// Substituting exit quantity for bought quantity inflates spot top-ups; a missing entry or
/// conversion must stay absent even though the closed trade remains visible.
#[test]
fn mini_app_trades_keep_safe_entry_inputs_separate_from_exit_quantity() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
        core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER,
        boughtq REAL, quantity REAL, buyprice REAL, sellprice REAL, sellreason TEXT,
        basecurrency INTEGER, profitbtc REAL, spentbtc REAL);
        INSERT INTO orders_rep VALUES
        (2,'Demo',1,'DEMO',100,150,2,9,250,260,'Sell Price',1,20,500),
        (2,'Demo',2,'DEMO',100,160,2,9,NULL,260,'Sell Price',1,20,500),
        (2,'Demo',3,'DEMO',100,170,2,9,250,260,'Sell Price',8,20,500);
        ATTACH ':memory:' AS valuation;
        CREATE TABLE valuation.trade_values (
            source_kind INTEGER, core_uid INTEGER, row_id INTEGER, algorithm_version INTEGER,
            closedate INTEGER, quote_ordinal INTEGER, profit_quote REAL, spent_quote REAL,
            rate_minute_utc INTEGER, rate_usdt REAL, profit_usdt REAL, spent_usdt REAL);
        CREATE TABLE valuation.rates (
            algorithm_version INTEGER, quote_ordinal INTEGER, minute_utc INTEGER,
            provider TEXT, symbol TEXT, orientation INTEGER, leg2_provider TEXT,
            leg2_symbol TEXT, leg2_orientation INTEGER, resolved_minute_utc INTEGER);",
    )
    .unwrap();
    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Owner,
        Default::default(),
        10,
        None,
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    assert_eq!(trades.len(), 3);
    let ordinary = trades.iter().find(|t| t.close_utc == 150).unwrap();
    assert_eq!(ordinary.bought_quantity, Some(2.0));
    assert_eq!(ordinary.quantity, 9.0);
    assert_eq!(ordinary.entry_volume_rate, Some(1.0));
    assert_eq!(ordinary.profit_usdt, Some(20.0));
    assert_eq!(
        trades
            .iter()
            .find(|t| t.close_utc == 160)
            .unwrap()
            .entry_volume_rate,
        None
    );
    assert_eq!(
        trades
            .iter()
            .find(|t| t.close_utc == 170)
            .unwrap()
            .entry_volume_rate,
        None
    );
}

/// Mini App chart marks sit on the fill: `buydatems` / `closedatems` lifted through the report
/// axis, the whole second only when a column is NULL or zero, and a same-second mixed pair is
/// never inverted. Read on seconds alone, every mark lands up to 999 ms before its print.
#[test]
fn mini_app_trades_carry_millisecond_fills() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER, buydatems INTEGER, closedatems INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER);
        CREATE TABLE core_time_offset (core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER, observed_at INTEGER, source TEXT);
        INSERT INTO core_time_offset VALUES (1,0,3600,0,'fixture');
        INSERT INTO orders_rep VALUES
        (1,'CORE_A',1,1,'XALPHA',10000,10060,10000420,10060870,1,100,1,0),
        (1,'CORE_A',2,2,'XALPHA',20000,20030,0,NULL,1,100,1,0),
        (1,'CORE_A',3,3,'XALPHA',30000,30000,30000500,0,1,100,1,0),
        (1,'CORE_A',4,4,'XALPHA',0,40010,40000250,40010125,1,100,1,0);").unwrap();
    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Owner,
        Default::default(),
        10,
        None,
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();
    let mut fills: Vec<(i64, Option<i64>, i64)> = trades
        .iter()
        .map(|trade| (trade.rec_id, trade.buy_utc_ms, trade.close_utc_ms))
        .collect();
    fills.sort();
    assert_eq!(
        fills,
        vec![
            (1, Some(6_400_420), 6_460_870),
            (2, Some(16_400_000), 16_430_000),
            (3, Some(26_400_500), 26_400_500),
            (4, Some(36_400_250), 36_410_125),
        ]
    );
    let chart = super::read_mini_chart_trade_on(
        &conn,
        &TimeZone::UTC,
        Default::default(),
        1,
        Ok(super::TradeKey {
            rec_id: 1,
            new_rec_id: 1,
        }),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (chart.buy_utc_ms, chart.close_utc_ms),
        (Some(6_400_420), 6_460_870)
    );
}

/// A window ending now learns whether any closed row lies past its end, on the production query.
#[test]
fn a_window_ending_now_learns_whether_rows_lie_past_its_end() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT, closedate INTEGER, buydate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER);
        INSERT INTO orders_rep VALUES (1,'a',1,1,'BTC',150,120,7,100,0,0),(1,'a',2,2,'ETH',160,120,1,100,0,0),(2,'b',3,3,'SOL',170,120,2,100,0,0);").unwrap();
    let names = moon_core::db::CoreNames::default();
    let read = |to, ends_now| {
        super::read_mini_report_on(
            &conn,
            100,
            to,
            &TimeZone::UTC,
            &names,
            Default::default(),
            super::TelegramReportAccess::Owner,
            ends_now,
            |rows| rows.sort_by_key(|(id, _)| *id),
            &mut crate::mini_app::read_clock::ReadClock::start("test"),
        )
        .unwrap()
        .rows_after_to
    };
    assert_eq!(
        read(160, true),
        Some(true),
        "the row closed at 170 lies past 160"
    );
    assert_eq!(
        read(170, true),
        Some(false),
        "the edge itself is inside the window"
    );
    assert_eq!(read(200, true), Some(false));
    assert_eq!(read(160, false), None, "a fixed window does not ask");
}

/// Notification reads page past the Mini App cap, keep equal close times, and map the entry
/// timestamp as well as chart prices so the card's duration survives the database read.
#[test]
fn closed_reads_page_past_the_ui_limit_and_keep_equal_close_times() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, channelname TEXT, emulator INTEGER,
            buyprice REAL, sellprice REAL
        )",
    )
    .unwrap();
    let mut insert = conn
        .prepare(
            "INSERT INTO orders_rep
             (core_uid, core_name, newrecid, coin, buydate, closedate, channelname, emulator,
              buyprice, sellprice)
             VALUES (1, 'CoreA', ?1, 'BTC', ?2, ?3, '', 0, 0.10739, 0.10844)",
        )
        .unwrap();
    for close in 1000_i64..=1059 {
        insert
            .execute(rusqlite::params![close, close - 10, close])
            .unwrap();
    }
    insert
        .execute(rusqlite::params![500_i64, 490_i64, 500_i64])
        .unwrap();
    insert
        .execute(rusqlite::params![7001_i64, 1990_i64, 2000_i64])
        .unwrap();
    insert
        .execute(rusqlite::params![7002_i64, 1990_i64, 2000_i64])
        .unwrap();
    insert
        .execute(rusqlite::params![90000_i64, 89990_i64, 90000_i64])
        .unwrap();
    drop(insert);

    let names = moon_core::db::CoreNames::default();
    let since = super::read_closed_since_on(&conn, &TimeZone::UTC, &names, 1000).unwrap();
    let since_ids: std::collections::BTreeSet<i64> =
        since.iter().map(|trade| trade.rec_id).collect();
    let mut expected_since = std::collections::BTreeSet::new();
    for rec in 1000_i64..=1059 {
        expected_since.insert(rec);
    }
    expected_since.insert(7001);
    expected_since.insert(7002);
    expected_since.insert(90000);
    assert_eq!(since_ids, expected_since);
    assert_eq!(
        since.len(),
        expected_since.len(),
        "paging must not repeat a row"
    );
    assert!(since.len() > super::MINI_TRADES_LIMIT);
    assert!(since.len() > super::NOTIFY_READ_PAGE);
    let first = since.iter().find(|trade| trade.rec_id == 1000).unwrap();
    assert_eq!(
        first.close_utc, 1000,
        "a missing core offset leaves the stored close time unchanged"
    );
    assert_eq!(
        first.open_utc, 990,
        "the duration starts at the stored entry"
    );
    assert_eq!(
        (first.buy_price, first.sell_price),
        (Some(0.10739), Some(0.10844)),
        "chart prices come off the row"
    );
}

/// The keyboard a chat of `owner` gets from a bot with the default menu.
fn nav(host: crate::HostKind, owner: bool) -> moon_core::telegram::api::ReplyMarkup {
    crate::labels::navigation_keyboard(host, owner, &moon_core::config::TelegramConfig::default())
}

/// The bot's period basis reaches the query: by open time a trade counts in the period it opened
/// in, and the report says so.
#[test]
fn the_open_basis_counts_trades_by_when_they_opened() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,buydate INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'Core',1,50,150,7,100,0),(1,'Core',2,120,300,5,100,0);").unwrap();
    let read = |basis| {
        super::read_page_on(
            &conn,
            ReportRequest::new(Period::Today, false),
            100,
            200,
            &TimeZone::UTC,
            basis,
            &Default::default(),
            |_| (Default::default(), super::TelegramReportAccess::Owner),
        )
        .unwrap()
    };
    let close = read(ReportBasis::Close);
    assert_eq!(close.total.orders, 1);
    assert_eq!(close.total.totals[0].profit, 7.0);
    let open = read(ReportBasis::Open);
    assert_eq!(
        open.request.basis,
        Some(ReportBasis::Open),
        "its buttons keep the basis"
    );
    assert_eq!(open.total.orders, 1);
    assert_eq!(open.total.totals[0].profit, 5.0);
    let caption = rust_i18n::t!("report.period_basis.open").to_string();
    let html = |page: &Page| super::render::report_html(page);
    assert!(html(&open).contains(&caption));
    assert!(!html(&close).contains(&caption));
}

/// An automatic report is the button's report over the slot's frozen period, its title and zone
/// opening the message in one paragraph, its buttons carrying the window, the cores it may disclose; a
/// viewer with no cores gets none.
#[test]
fn an_auto_report_reads_the_frozen_slot_with_its_caption() {
    use moon_core::config::AppConfig;
    use moon_core::telegram::report::AutoWindow;
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,buydate INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'Core',1,50,150,7,100,0),(1,'Core',2,120,3700,5,100,0);").unwrap();
    let window = AutoWindow {
        at: 3600,
        from: 0,
        to: 3599,
        period: Period::Hour,
    };
    let inputs = super::AutoInputs {
        zone: TimeZone::UTC,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        order: moon_core::session::core_order::CoreOrder::new(&AppConfig::headless(Vec::new())),
        names: Default::default(),
        venues: Default::default(),
        groups: Vec::new(),
        host: crate::HostKind::Station,
    };
    let caption = |title: &str| super::AutoCaption {
        title: title.into(),
        zone: "UTC".into(),
    };
    let page = super::read_auto_report(
        &conn,
        &window,
        caption("Hourly report"),
        &inputs,
        moon_core::config::telegram_menu::ReportView::Cores,
        &super::TelegramReportAccess::Owner,
    )
    .unwrap()
    .expect("an owner always gets a report");
    assert!(
        page.html.starts_with(
            "<p><b>Hourly report</b> · 01.01.1970 · 00:00—00:59 UTC</p><table compact>"
        ),
        "{}",
        page.html
    );
    assert_eq!(page.cores, None, "an owner's report names no core");
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = &page.keyboard else {
        panic!("inline buttons")
    };
    let callbacks: Vec<&str> = markup
        .inline_keyboard
        .iter()
        .flatten()
        .filter_map(|button| button.callback_data.as_deref())
        .collect();
    assert!(!callbacks.is_empty());
    for data in callbacks {
        let request = ReportRequest::parse_callback(data).expect(data);
        assert_eq!(request.window, Some((0, 3599)), "{data}");
    }
    let none = super::read_auto_report(
        &conn,
        &window,
        caption(""),
        &inputs,
        moon_core::config::telegram_menu::ReportView::Cores,
        &super::TelegramReportAccess::Viewer(Vec::new()),
    )
    .unwrap();
    assert!(none.is_none());
}

/// A card prints the trade's own money the moment its row lands, so the read must hand back the
/// settled profit, the entry notional and their currency without any valuation; a row the
/// Report's volume gates cannot prove (no close reason) keeps its profit and loses its volume.
#[test]
fn closed_trades_carry_their_own_money() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT, fname TEXT,
            buydate INTEGER, closedate INTEGER, channelname TEXT, emulator INTEGER,
            profitbtc REAL, spentbtc REAL, basecurrency INTEGER, boughtq REAL, buyprice REAL,
            sellprice REAL, sellreason TEXT
        );
        INSERT INTO orders_rep VALUES
            (1, 'CoreA', 1, 'ACE', 'ACEUSDC', 990, 1000, '', 0, 3.3, 150.0, 8, 10.0, 15.0, 15.33,
             'TakeProfit'),
            (1, 'CoreA', 2, 'ETH', 'ETHBTC', 990, 1001, '', 0, 0.00012, 0.01, 0, 0.5, 0.02, 0.0202,
             'TakeProfit'),
            (1, 'CoreA', 3, 'ACE', 'ACEUSDC', 990, 1002, '', 0, -1.0, 150.0, 8, 10.0, 15.0, 14.9,
             NULL);",
    )
    .unwrap();
    let names = moon_core::db::CoreNames::default();
    let rows = super::read_closed_since_on(&conn, &TimeZone::UTC, &names, 0).unwrap();
    assert_eq!(rows.len(), 3);
    let usdc = &rows[0];
    assert_eq!(usdc.quote.map(|q| q.ticker()), Some("USDC"));
    assert_eq!(usdc.profit_native, Some(3.3));
    assert_eq!(usdc.volume_native, Some(150.0));
    let btc = &rows[1];
    assert_eq!(btc.quote.map(|q| q.ticker()), Some("BTC"));
    assert_eq!(btc.profit_native, Some(0.00012));
    assert!((btc.volume_native.unwrap() - 0.01).abs() < 1e-12);
    let unproven = &rows[2];
    assert_eq!(unproven.profit_native, Some(-1.0));
    assert_eq!(unproven.volume_native, None);
}

/// Moving the period into the table hides it from previews; a single day names its date once
/// and keeps navigation separate from the persistent mode control in either view.
#[test]
fn a_days_report_is_compact() {
    let _locale = crate::test_locale::force("en");
    for by_exchange in [false, true] {
        let mut request = ReportRequest::new(Period::Today, false);
        request.by_exchange = by_exchange;
        let page = Page {
            request,
            from: 0,
            to: 8 * 3600 + 59 * 60,
            zone: TimeZone::UTC,
            total: QuoteBreakdown::default(),
            rows: vec![super::Row::Line(
                None,
                "Core".into(),
                QuoteBreakdown::default(),
            )],
            pages: 1,
            drilldowns: Vec::new(),
            scope_label: None,
            basis: ReportBasis::Close,
            layout: moon_core::config::ReportLayout::default(),
            cores: Vec::new(),
            caption: None,
            exchange: None,
            groups_missing: false,
        };
        let html = super::render::report_html(&page);
        let table = html.find("<table").unwrap();
        assert!(
            html[..table].contains("01.01.1970 · 00:00—08:59</p>"),
            "{html}"
        );
        assert!(html.starts_with("<p>"), "{html}");
        assert!(!html[table..].contains("01.01.1970"), "{html}");
        assert!(!html.contains("<caption>"), "{html}");
        let moon_core::telegram::api::ReplyMarkup::Inline(markup) = super::render::keyboard(&page)
        else {
            panic!("expected inline navigation")
        };
        assert_eq!(
            markup.inline_keyboard.len(),
            2,
            "{:?}",
            markup.inline_keyboard
        );
    }
}

/// A funding payment is a closed report row, not a trade: the chat gets no card for it.
#[test]
fn funding_is_not_a_trade_card() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT, fname TEXT,
            buydate INTEGER, closedate INTEGER, channelname TEXT, emulator INTEGER,
            profitbtc REAL, spentbtc REAL, basecurrency INTEGER, boughtq REAL, buyprice REAL,
            sellprice REAL, sellreason TEXT
        );
        INSERT INTO orders_rep VALUES
            (1, 'CoreA', 1, 'ACE', 'ACEUSDT', 990, 1000, '', 0, -0.02, 0.0, 1, 0.0, 0.0, 0.0,
             'Funding'),
            (1, 'CoreA', 2, 'ACE', 'ACEUSDT', 990, 1001, '', 0, 3.3, 150.0, 1, 10.0, 15.0, 15.33,
             'TakeProfit');",
    )
    .unwrap();
    let names = moon_core::db::CoreNames::default();
    let rows = super::read_closed_since_on(&conn, &TimeZone::UTC, &names, 0).unwrap();
    assert_eq!(
        rows.iter().map(|row| row.rec_id).collect::<Vec<_>>(),
        vec![2],
        "only the trade becomes a card"
    );
}

/// The view by cores lists its cores under the saved groups, as the Profit monitor does: groups by
/// saved order, a core in two groups under both, the cores in none last. A group is one header row
/// carrying its total, the database's sum over its cores (a group of one core totals that core);
/// the headline counts every core once. The details name each core once.
#[test]
fn cores_are_listed_under_their_groups() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'A',1,150,10,100,0),(2,'B',1,150,20,100,0),(3,'C',1,150,40,100,0);").unwrap();
    let groups = vec![
        moon_core::config::CoreGroup {
            name: "margo".into(),
            cores: vec![2],
        },
        moon_core::config::CoreGroup {
            name: "main".into(),
            cores: vec![2, 1],
        },
    ];
    let read = |request: ReportRequest| {
        super::read_page_with(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            moon_core::config::ReportLayout::default(),
            &Default::default(),
            &groups,
            crate::HostKind::Station,
            |cores| {
                cores.sort_by_key(|(id, _)| *id);
                (Default::default(), super::TelegramReportAccess::Owner)
            },
        )
        .unwrap()
    };
    let _locale = crate::test_locale::force("en");
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let page = read(request.clone());
    let rows: Vec<(String, f64)> = page
        .rows
        .iter()
        .map(|row| {
            let kind = match row {
                super::Row::Line(..) => "",
                super::Row::Repeat(..) => "~ ",
                super::Row::Group(..) => "# ",
            };
            (
                format!("{kind}{}", row.name()),
                row.total().totals[0].profit,
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("# margo".to_string(), 20.0),
            ("B".to_string(), 20.0),
            ("# main".to_string(), 30.0),
            ("A".to_string(), 10.0),
            ("~ B".to_string(), 20.0),
            ("# Ungrouped".to_string(), 40.0),
            ("C".to_string(), 40.0),
        ]
    );
    assert_eq!(page.total.totals[0].profit, 70.0, "each core counted once");
    let Response::Rich { html, keyboard, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected report");
    };
    assert!(html.contains("<tr><th align=\"right\">main</th>"), "{html}");
    let table = &html[..html.find("</table>").unwrap()];
    // The fixture's BTC has no USDT valuation, so its total band is labelled with its currency.
    assert!(
        table[table.rfind("<tr>").unwrap()..]
            .starts_with("<tr><th align=\"left\"><b>Total BTC</b></th>"),
        "{html}"
    );
    assert!(html.contains("<tr><td>A</td>"), "{html}");
    assert!(!html.contains("total</i>"), "no subtotal row: {html}");
    // Stripes would run across the group headers out of step with them.
    assert!(html.contains("<table compact>"), "{html}");
    let details = &html[html.find("<details>").unwrap()..];
    assert_eq!(details.matches("<b>B</b>").count(), 1, "{details}");
    let moon_core::telegram::api::ReplyMarkup::Inline(markup) = keyboard else {
        panic!("expected inline navigation")
    };
    assert!(
        markup.inline_keyboard.iter().flatten().any(|button| {
            button
                .callback_data
                .as_deref()
                .and_then(ReportRequest::parse_callback)
                .is_some_and(|request| request.select_view)
        }),
        "a persistent view switch is offered"
    );
    // The view by exchanges and by days stay flat.
    request.by_exchange = true;
    assert!(
        read(request)
            .rows
            .iter()
            .all(|row| matches!(row, super::Row::Line(..)))
    );
    // One group holding every listed core puts one caption over everything: flat.
    let all = vec![moon_core::config::CoreGroup {
        name: "all".into(),
        cores: vec![1, 2, 3],
    }];
    let mut flat = ReportRequest::new(Period::Today, false);
    flat.by_exchange = false;
    let page = super::read_page_with(
        &conn,
        flat,
        100,
        200,
        &TimeZone::UTC,
        ReportBasis::Close,
        moon_core::config::ReportLayout::default(),
        &Default::default(),
        &all,
        crate::HostKind::Station,
        |_| (Default::default(), super::TelegramReportAccess::Owner),
    )
    .unwrap();
    assert_eq!(page.rows.len(), 3);
    assert!(
        page.rows
            .iter()
            .all(|row| matches!(row, super::Row::Line(..)))
    );
}

/// Summaries retain overlapping groups in saved order without double-counting the headline.
/// Dropping ungrouped cores, counting idle groups, or emitting core rows would break this fixture.
/// An absent group list retains Groups with an explanation and the same full-scope total.
#[test]
fn groups_summarize_activity_and_keep_the_scope_total() {
    use moon_core::config::{CoreGroup, telegram_menu::ReportView};
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'CORE_A',1,150,10,100,1),(2,'CORE_B',1,150,20,100,1),(3,'CORE_C',1,150,0,100,1),(4,'CORE_D',1,50,90,100,1);
        ATTACH ':memory:' AS valuation;
        CREATE TABLE valuation.trade_values (
            source_kind INTEGER, core_uid INTEGER, row_id INTEGER, algorithm_version INTEGER,
            closedate INTEGER, quote_ordinal INTEGER, profit_quote REAL, spent_quote REAL,
            rate_minute_utc INTEGER, rate_usdt REAL, profit_usdt REAL, spent_usdt REAL);
        CREATE TABLE valuation.rates (
            algorithm_version INTEGER, quote_ordinal INTEGER, minute_utc INTEGER,
            provider TEXT, symbol TEXT, orientation INTEGER, leg2_provider TEXT,
            leg2_symbol TEXT, leg2_orientation INTEGER, resolved_minute_utc INTEGER);").unwrap();
    let groups = vec![
        CoreGroup {
            name: "GROUP_B".into(),
            cores: vec![2],
        },
        CoreGroup {
            name: "GROUP_A".into(),
            cores: vec![2, 1],
        },
        CoreGroup {
            name: "GROUP_IDLE".into(),
            cores: vec![4],
        },
    ];
    let read = |groups: &[CoreGroup], access| {
        super::read_page_with(
            &conn,
            ReportRequest::new(Period::Today, false).in_view(ReportView::Groups),
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            moon_core::config::ReportLayout::default(),
            &Default::default(),
            groups,
            crate::HostKind::Station,
            |_| (Default::default(), access),
        )
        .unwrap()
    };
    let page = read(&groups, super::TelegramReportAccess::Owner);
    let rows = page
        .rows
        .iter()
        .map(|row| {
            assert!(
                matches!(row, Row::Line(None, ..)),
                "summary rows have no core identity"
            );
            (row.name(), row.total().totals[0].profit, row.total().orders)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        vec![
            ("GROUP_B", 20.0, 1),
            ("GROUP_A", 30.0, 2),
            ("Ungrouped", 0.0, 1)
        ]
    );
    assert_eq!((page.total.totals[0].profit, page.total.orders), (30.0, 3));
    let html = report_html(&page);
    assert!(rich_message_fits(&html));
    let table = html.split("</table>").next().unwrap();
    assert!(!table.contains("CORE_"), "{table}");
    assert!(table.contains("<tr><td>GROUP_A</td>"), "{table}");
    assert!(
        table.contains("<b>Total</b></th><th align=\"right\"><b>+30.00$</b></th>"),
        "{table}"
    );
    let single = vec![CoreGroup {
        name: "GROUP_ALL".into(),
        cores: vec![1, 2, 3],
    }];
    let page = read(&single, super::TelegramReportAccess::Owner);
    assert_eq!(page.rows.len(), 1, "one group remains a summary");
    assert_eq!(page.rows[0].name(), "GROUP_ALL");
    let restricted = read(&groups, super::TelegramReportAccess::Viewer(vec![1, 3]));
    assert_eq!(
        restricted.rows.iter().map(Row::name).collect::<Vec<_>>(),
        vec!["GROUP_A", "Ungrouped"]
    );
    assert_eq!(
        (restricted.total.totals[0].profit, restricted.total.orders),
        (10.0, 2)
    );
    let missing = read(&[], super::TelegramReportAccess::Owner);
    assert!(missing.rows.is_empty());
    assert!(missing.request.by_group);
    assert!(missing.groups_missing);
    assert_eq!(
        (missing.total.totals[0].profit, missing.total.orders),
        (30.0, 3)
    );
    assert!(report_html(&missing).contains(&*t!("telegram.report_groups_missing")));
}

/// Picking the visible switch must survive a host reload and govern every later period button.
/// One-off exchange drill-downs must not overwrite that saved choice.
#[test]
fn groups_choice_survives_restart_and_period_changes() {
    use crate::notify::test_host::{CHAT, TempRoot, TickHost};
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("groups-mode");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    let mut page = layout_page(Default::default());
    page.request.by_exchange = true;
    let moon_core::telegram::api::ReplyMarkup::Inline(keyboard) = super::render::keyboard(&page)
    else {
        panic!("inline report");
    };
    let picked = keyboard
        .inline_keyboard
        .iter()
        .flatten()
        .filter_map(|button| {
            button
                .callback_data
                .as_deref()
                .and_then(ReportRequest::parse_callback)
        })
        .find(|request| request.select_view)
        .expect("visible view switch");
    assert!(picked.by_group);
    let picked = super::chat_request(&host, CHAT, picked).unwrap();
    assert!(picked.by_group && !picked.select_view);
    drop(host);
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'CORE_A',1,150,10,100,1);").unwrap();
    let groups = vec![CoreGroup {
        name: "GROUP_A".into(),
        cores: vec![1],
    }];
    for period in [
        Period::Today,
        Period::Yesterday,
        Period::Month,
        Period::LastMonth,
        Period::Hour,
    ] {
        let request = super::chat_request(&host, CHAT, ReportRequest::preset(period)).unwrap();
        assert!(request.by_group && !request.by_exchange && !request.daily);
        let page = super::read_page_with(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            Default::default(),
            &Default::default(),
            &groups,
            crate::HostKind::Station,
            |_| (Default::default(), TelegramReportAccess::Owner),
        )
        .unwrap();
        let html = report_html(&page);
        assert!(html.contains("<b>Report · Groups</b>"), "{html}");
        assert!(html.contains("<tr><td>GROUP_A</td>"), "{html}");
        assert!(!html.contains("CORE_A"), "{html}");
    }
    let old_menu = ReportRequest::parse_callback("r:p:t:0").unwrap();
    assert!(super::chat_request(&host, CHAT, old_menu).unwrap().by_group);
    for legacy in [
        "r:e:t:0",
        "r:c:y:0",
        "r:e:m:0",
        "r:c:l:0",
        "r:c:2026-10-01,2026-10-02:0",
    ] {
        let request = ReportRequest::parse_callback(legacy).unwrap();
        assert!(
            super::chat_request(&host, CHAT, request).unwrap().by_group,
            "{legacy}"
        );
    }
    let frozen = ReportRequest::parse_callback("r:ez:t:0:x64,c8").unwrap();
    assert!(
        super::chat_request(&host, CHAT, frozen)
            .unwrap()
            .by_exchange
    );
    let custom = ReportRequest::dates("2026-10-01", "2026-10-02").unwrap();
    assert!(super::chat_request(&host, CHAT, custom).unwrap().by_group);
    let one_off = ReportRequest::parse_callback("r:c1.0kz:t:0:x64,c8").unwrap();
    assert!(!super::chat_request(&host, CHAT, one_off).unwrap().by_group);
    assert!(
        super::chat_request(&host, CHAT, ReportRequest::preset(Period::Today))
            .unwrap()
            .by_group
    );
    assert!(
        !super::chat_request(&host, CHAT + 1, ReportRequest::preset(Period::Today))
            .unwrap()
            .by_group
    );
    let mut exchange = ReportRequest::new(Period::Today, false);
    exchange.select_view = true;
    super::chat_request(&host, CHAT, exchange).unwrap();
    drop(host);
    let host = TickHost::open(root.notifications());
    assert!(
        super::chat_request(&host, CHAT, ReportRequest::preset(Period::Yesterday))
            .unwrap()
            .by_exchange
    );
}

/// Daily and one-off venue pages must label and cycle the saved mode rather than their table view.
#[test]
fn groups_switch_uses_the_saved_mode_on_one_off_pages() {
    use crate::notify::test_host::{CHAT, TempRoot, TickHost};
    use moon_core::config::telegram_menu::ReportView;
    let _locale = crate::test_locale::force("en");
    let root = TempRoot::new("groups-one-off-mode");
    let mut host = TickHost::open(root.notifications());
    host.admit(CHAT);
    let daily = ReportRequest::new(Period::Month, true);
    let scoped = ReportRequest::parse_callback("r:c1.0kz:t:0:x64,c8").unwrap();
    for request in [daily, scoped] {
        host.edit(|file| {
            file.chats.entry(CHAT).or_default().report_view = Some(ReportView::Groups)
        });
        let mut page = layout_page(Default::default());
        page.request = super::chat_request(&host, CHAT, request).unwrap();
        let moon_core::telegram::api::ReplyMarkup::Inline(keyboard) =
            super::render::keyboard(&page)
        else {
            panic!("inline report");
        };
        let (button, next) = keyboard
            .inline_keyboard
            .iter()
            .flatten()
            .find_map(|button| {
                let request = ReportRequest::parse_callback(button.callback_data.as_deref()?)?;
                request.select_view.then_some((button, request))
            })
            .expect("persistent view control");
        assert_eq!(button.text, "View: Groups ▾");
        assert!(
            !next.by_exchange && !next.by_group && !next.daily,
            "Groups cycles to Cores"
        );
        super::chat_request(&host, CHAT, next).unwrap();
        let later = super::chat_request(&host, CHAT, ReportRequest::preset(Period::Today)).unwrap();
        assert!(!later.by_exchange && !later.by_group && !later.daily);
    }
}

/// A failed atomic preference write must refuse a view switch and retain the prior stored mode.
#[test]
fn groups_choice_save_failure_keeps_the_old_mode() {
    use crate::notify::test_host::{CHAT, TempRoot, TickHost};
    let root = TempRoot::new("groups-save-failure");
    let host = TickHost::open(root.notifications());
    let store = host.state.notify_store_override.as_ref().unwrap();
    let before = host.file();
    let mut request = ReportRequest::new(Period::Today, false)
        .in_view(moon_core::config::telegram_menu::ReportView::Groups);
    request.select_view = true;
    // An existing directory used as a file is an unconditional atomic-save failure.
    crate::notify::tick::lock_store(store).path =
        root.notifications().parent().unwrap().to_path_buf();
    assert!(super::chat_request(&host, CHAT, request).is_err());
    assert_eq!(host.file(), before);
}

/// Oversized summary tables must page using actual layout limits and keep the scope total.
#[test]
fn groups_pages_fit_the_saved_layout() {
    use moon_core::config::{CoreGroup, ReportColumn, telegram_menu::ReportView};
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'CORE_A',1,150,10,100,1);").unwrap();
    let groups = (0..180)
        .map(|id| CoreGroup {
            name: format!("GROUP_{id}_{}", "<&>".repeat(30)),
            cores: vec![1],
        })
        .collect::<Vec<_>>();
    let mut seen = Vec::new();
    for index in 0..180 {
        let mut request = ReportRequest::new(Period::Today, false).in_view(ReportView::Groups);
        request.page = index;
        let page = super::read_page_with(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            moon_core::config::ReportLayout {
                columns: vec![
                    ReportColumn::Profit,
                    ReportColumn::Trades,
                    ReportColumn::Native,
                    ReportColumn::Average,
                ],
                ..Default::default()
            },
            &Default::default(),
            &groups,
            crate::HostKind::Station,
            |_| (Default::default(), super::TelegramReportAccess::Owner),
        )
        .unwrap();
        assert!(page.pages > 1);
        assert!(rich_message_fits(&report_html(&page)));
        assert_eq!((page.total.totals[0].profit, page.total.orders), (10.0, 1));
        seen.extend(page.rows.iter().map(|row| row.name().to_owned()));
        if index + 1 == page.pages {
            break;
        }
    }
    assert_eq!(
        seen,
        groups
            .iter()
            .map(|group| group.name.clone())
            .collect::<Vec<_>>()
    );
}

/// A page cut inside a group repeats the group's header, and a header that would end a page
/// without its cores moves to the next one.
#[test]
fn a_page_cut_inside_a_group_keeps_its_header() {
    use super::Row::{Group, Line};
    let total = QuoteBreakdown::default;
    let rows = vec![
        Group("a".into(), total()),
        Line(Some(1), "1".into(), total()),
        Line(Some(2), "2".into(), total()),
        Group("b".into(), total()),
        Line(Some(3), "3".into(), total()),
    ];
    let names = |page: Vec<super::Row>| {
        page.iter()
            .map(|row| row.name().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(super::page_rows(&rows, 0, 2)), ["a", "1"]);
    assert_eq!(names(super::page_rows(&rows, 1, 2)), ["a", "1", "2"]);
    // The page [2, b] would end on b's header; b opens the next page instead.
    assert_eq!(names(super::page_rows(&rows, 2, 2)), ["a", "2"]);
    assert_eq!(names(super::page_rows(&rows, 3, 2)), ["b", "3"]);
    assert_eq!(names(super::page_rows(&rows, 4, 2)), ["b", "3"]);
    assert_eq!(names(super::page_rows(&rows, 0, 5)), names(rows.clone()));
    let flat = vec![
        Line(Some(4), "x".into(), total()),
        Line(Some(5), "y".into(), total()),
    ];
    assert_eq!(names(super::page_rows(&flat, 1, 1)), ["y"]);
}

/// A core listed again on a page whose first listing of it is on another page is in that page's
/// details; listed twice on one page, it is there once.
#[test]
fn a_repeat_alone_on_its_page_keeps_its_details() {
    use super::Row::{Group, Line, Repeat};
    let _locale = crate::test_locale::force("en");
    let mut request = ReportRequest::new(Period::Today, false);
    request.by_exchange = false;
    let page = |rows| Page {
        request: request.clone(),
        from: 0,
        to: 1,
        zone: TimeZone::UTC,
        total: QuoteBreakdown::default(),
        rows,
        pages: 2,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let details = |rows| {
        let html = super::report_html(&page(rows));
        html[html.find("<details>").unwrap()..].to_string()
    };
    let alone = details(vec![
        Group("margo".into(), QuoteBreakdown::default()),
        Repeat(Some(6), "Bcore".into(), QuoteBreakdown::default()),
    ]);
    assert_eq!(alone.matches("<b>Bcore</b>").count(), 1, "{alone}");
    let both = details(vec![
        Group("main".into(), QuoteBreakdown::default()),
        Line(Some(6), "Bcore".into(), QuoteBreakdown::default()),
        Group("margo".into(), QuoteBreakdown::default()),
        Repeat(Some(6), "Bcore".into(), QuoteBreakdown::default()),
    ]);
    assert_eq!(both.matches("<b>Bcore</b>").count(), 1, "{both}");
}

/// The period names as little as stays unambiguous: no year inside the current one, no clock on a
/// bound that falls on a day's edge, a whole day as its date alone. Removing the same-day middle
/// dot would run the date into the clock in every report and builder preview.
#[test]
fn the_period_is_short() {
    let day = 86_400;
    // 05.10.2026 00:00 UTC.
    let midnight = 1_791_158_400;
    let page = |from: i64, to: i64| Page {
        request: ReportRequest::new(Period::Today, false),
        from,
        to,
        zone: TimeZone::UTC,
        total: QuoteBreakdown::default(),
        rows: Vec::new(),
        pages: 1,
        drilldowns: Vec::new(),
        scope_label: None,
        basis: ReportBasis::Close,
        layout: moon_core::config::ReportLayout::default(),
        cores: Vec::new(),
        caption: None,
        exchange: None,
        groups_missing: false,
    };
    let period = |from, to, year| super::render::period(&page(from, to), year);
    assert_eq!(
        period(midnight, midnight + 6 * 3600 - 1, 2026),
        "05.10 · 00:00—05:59"
    );
    assert_eq!(period(midnight, midnight + day - 1, 2026), "05.10");
    // Cut 30 s before the day ends, it is not the whole day.
    assert_eq!(
        period(midnight, midnight + day - 31, 2026),
        "05.10 · 00:00—23:59"
    );
    assert_eq!(
        period(midnight - 4 * day, midnight + 6 * 3600 - 1, 2026),
        "01.10 — 05.10 05:59"
    );
    assert_eq!(
        period(midnight - 4 * day, midnight - 1, 2026),
        "01.10 — 04.10"
    );
    assert_eq!(
        period(midnight + 3600, midnight + day + 3599, 2026),
        "05.10 01:00 — 06.10 00:59"
    );
    // A period outside the current year keeps its year.
    assert_eq!(
        period(midnight, midnight + 6 * 3600 - 1, 2027),
        "05.10.2026 · 00:00—05:59"
    );
}

/// Frozen per-row reader used to compare batching against the previous rendered output.
#[allow(clippy::too_many_arguments)]
fn per_row_page_with(
    conn: &rusqlite::Connection,
    mut request: ReportRequest,
    from: i64,
    to: i64,
    zone: TimeZone,
    basis: ReportBasis,
    layout: ReportLayout,
    names: &db::CoreNames,
    groups: &[CoreGroup],
    order: impl FnOnce(
        &mut [(u64, String)],
    ) -> (
        std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
        TelegramReportAccess,
    ),
) -> db::ReadResult<Page> {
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
        axis: db::ReportAxis::load(&snap, &zone)?,
        ..Default::default()
    };
    let total = db::query_totals(&snap, &filter)?.quotes;
    let by_core = !request.daily && !request.by_exchange;
    let mut rows_by = Vec::new();
    // The core of each row of the view by cores, by position.
    let mut row_cores = Vec::new();
    if request.daily {
        if let (Some(mut date), Some(end)) = (
            display_time::date(from, &zone),
            display_time::date(to, &zone),
        ) {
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
            for _ in 0..=days {
                let Ok(next) = date.tomorrow() else {
                    break;
                };
                if let (Some(start), Some(stop)) = (
                    display_time::day_start(date, &zone),
                    display_time::day_start(next, &zone),
                ) {
                    let mut day = filter.clone();
                    day.date_from = Some(start.max(from));
                    day.date_to = Some((stop - 1).min(to));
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
            let mut group = filter.clone();
            group.core_uids = members.iter().map(|&index| cores[index].0).collect();
            rows_by.push((section_label(venue), group));
        }
    } else {
        for (id, name) in cores {
            let mut core = filter.clone();
            core.core_uids = vec![id];
            rows_by.push((name, core));
            row_cores.push(id);
        }
    }
    // Filter by actual activity before paging, retaining zero-PnL trades and native-only money.
    let mut active = Vec::new();
    let mut active_cores = Vec::new();
    for (index, (name, filter)) in rows_by.into_iter().enumerate() {
        let total = db::query_totals(&snap, &filter)?.quotes;
        if total.orders > 0 {
            active.push(Row::Line(row_cores.get(index).copied(), name, total));
            active_cores.extend(row_cores.get(index).copied());
        }
    }
    let active = match sections::sections(&active_cores, groups).filter(|_| by_core) {
        Some(sections) => {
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
                    members => {
                        let mut read = filter.clone();
                        read.core_uids = members.iter().map(|&index| active_cores[index]).collect();
                        db::query_totals(&snap, &read)?.quotes
                    }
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
    let drilldowns = per_row_drilldowns(&snap, &accessible, &venues, &filter)?;
    // Every view shows all its rows while the message fits; an oversized one pages with the
    // largest ladder rung that fits (`paging`). A probe of a partial page carries the longest page
    // label it can show, so the page actually rendered is never longer than the one measured.
    // A partial page may open with its group's header repeated: measured with the longest one.
    let widest_header = active
        .iter()
        .filter(|row| matches!(row, Row::Group(..)))
        // Telegram counts characters of the escaped text.
        .max_by_key(|row| super::render::row_html(row, true, &layout).chars().count())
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
            groups_missing: false,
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
        zone,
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
        groups_missing: false,
    })
}

/// Exchange buttons always list every active venue the chat can see, including from a scoped view.
fn per_row_drilldowns(
    snap: &rusqlite::Transaction<'_>,
    cores: &[(u64, String)],
    venues: &std::collections::HashMap<u64, moon_core::venue::CoreVenue>,
    filter: &ReportFilter,
) -> db::ReadResult<Vec<(String, ReportScope)>> {
    let mut drilldowns = Vec::new();
    for (venue, members) in core_order::exchange_sections(
        cores
            .iter()
            .enumerate()
            .map(|(index, (id, _))| (index, venues.get(id))),
    ) {
        let mut group = filter.clone();
        group.core_uids = members.iter().map(|&index| cores[index].0).collect();
        let total = db::query_totals(snap, &group)?.quotes;
        if total.orders > 0 {
            drilldowns.push((section_label(venue), scope_of(venue)));
        }
    }
    Ok(drilldowns)
}

/// Dropping the empty-groups flag would silently render Cores and conceal the selected mode.
#[test]
fn groups_missing_shows_localized_note_and_total_without_core_rows() {
    use moon_core::config::{Language, telegram_menu::ReportView};
    let conn = sliced_fixture(2, 1);
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for access in [
            TelegramReportAccess::Owner,
            TelegramReportAccess::Viewer(vec![1]),
        ] {
            let page = super::read_page_with(
                &conn,
                ReportRequest::new(Period::Today, false).in_view(ReportView::Groups),
                0,
                1000,
                &TimeZone::UTC,
                ReportBasis::Close,
                ReportLayout::default(),
                &Default::default(),
                &[],
                crate::HostKind::Station,
                |_| (Default::default(), access.clone()),
            )
            .unwrap();
            assert!(page.request.by_group);
            assert!(page.groups_missing);
            assert!(page.rows.is_empty());
            assert_eq!(
                page.total.orders,
                if access == TelegramReportAccess::Owner {
                    2
                } else {
                    1
                }
            );
            let html = report_html(&page);
            let note = t!("telegram.report_groups_missing").to_string();
            assert_ne!(note, "telegram.report_groups_missing");
            assert!(html.find(&super::escape(&note)).unwrap() < html.find("<table").unwrap());
            assert!(html.contains(&*t!("telegram.report_total")));
            assert!(!html.contains("Core 1"));
            assert!(!html.contains("Core 2"));
            assert!(!html.contains("<details>"));
            let moon_core::telegram::api::ReplyMarkup::Inline(markup) =
                super::render::keyboard(&page)
            else {
                panic!("inline keyboard required")
            };
            let switch = &markup.inline_keyboard[0][0];
            assert_eq!(
                switch.text,
                format!(
                    "{} ▾",
                    t!(
                        "telegram.report_view_switch",
                        view = t!("telegram.report_groups")
                    )
                )
            );
        }
    }
}

/// An empty period must still explain missing groups, while Cores and Exchanges stay unchanged.
#[test]
fn groups_missing_empty_period_keeps_note_and_totals_table() {
    use moon_core::config::telegram_menu::ReportView;
    let _locale = crate::test_locale::force("en");
    let conn = sliced_fixture(0, 0);
    for view in [ReportView::Groups, ReportView::Cores, ReportView::Exchanges] {
        let page = super::read_page_with(
            &conn,
            ReportRequest::new(Period::Today, false).in_view(view),
            0,
            1000,
            &TimeZone::UTC,
            ReportBasis::Close,
            ReportLayout::default(),
            &Default::default(),
            &[],
            crate::HostKind::Station,
            |_| (Default::default(), TelegramReportAccess::Owner),
        )
        .unwrap();
        let html = report_html(&page);
        assert_eq!(
            html.contains(&*t!("telegram.report_groups_missing")),
            view == ReportView::Groups
        );
        assert_eq!(html.contains("<table"), view == ReportView::Groups);
    }
}

/// Populate both exchanges with partial-day trades, mixed quotes, and zero-profit activity.
fn sliced_fixture(cores: u64, days: i64) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);").unwrap();
    let mut insert = conn
        .prepare("INSERT INTO orders_rep VALUES (?1,?2,?3,?4,?5,100,?6)")
        .unwrap();
    for id in 1..=cores {
        for day in 0..days {
            insert
                .execute(rusqlite::params![
                    id as i64,
                    format!("Core {id}"),
                    day + 1,
                    day * 86400 + 150,
                    if id == 6 { 0.0 } else { id as f64 },
                    (id % 2) as i64
                ])
                .unwrap();
        }
    }
    drop(insert);
    conn
}

/// Compare complete rendered pages and exchange buttons with the frozen per-row reader.
#[test]
fn chat_report_sliced_reads_match_per_row_totals() {
    let _locale = crate::test_locale::force("en");
    let empty = rusqlite::Connection::open_in_memory().unwrap();
    let invalid = super::read_page_with(
        &empty,
        ReportRequest::new(Period::Today, true),
        0,
        370 * 86400,
        &TimeZone::UTC,
        ReportBasis::Close,
        ReportLayout::default(),
        &Default::default(),
        &[],
        crate::HostKind::Station,
        |_| panic!("invalid calendar range must return before database reads"),
    );
    assert!(format!("{:?}", invalid.err().unwrap()).contains("calendar range"));
    let conn = sliced_fixture(6, 4);
    let groups = vec![
        CoreGroup {
            name: "Alpha".into(),
            cores: vec![1, 2, 3],
        },
        CoreGroup {
            name: "Beta".into(),
            cores: vec![3, 4, 5],
        },
    ];
    let venues = (1..=6)
        .map(|id| {
            (
                id,
                moon_core::venue::CoreVenue::identify(if id <= 3 { 2 } else { 6 }, "", None),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    for access in [
        TelegramReportAccess::Owner,
        TelegramReportAccess::Viewer(vec![1, 2, 4, 5, 6]),
        TelegramReportAccess::Viewer(vec![]),
    ] {
        for scope in [
            ReportScope::All,
            scope_of(venues.get(&1)),
            scope_of(venues.get(&4)),
        ] {
            for basis in [ReportBasis::Close, ReportBasis::Open] {
                for (daily, by_exchange) in [(true, false), (false, true), (false, false)] {
                    // Scoped summary and ranked cores intentionally supersede the frozen reader.
                    if scope != ReportScope::All && !daily {
                        continue;
                    }
                    let mut request = ReportRequest::new(Period::Today, daily);
                    request.by_exchange = by_exchange;
                    request.scope = scope;
                    let order = |cores: &mut [(u64, String)]| {
                        cores.sort_by_key(|(id, _)| *id);
                        (venues.clone(), access.clone())
                    };
                    let page = super::read_page_with(
                        &conn,
                        request.clone(),
                        100,
                        3 * 86400 + 200,
                        &TimeZone::UTC,
                        basis,
                        ReportLayout::default(),
                        &Default::default(),
                        &groups,
                        crate::HostKind::Station,
                        order,
                    )
                    .unwrap();
                    let reference = per_row_page_with(
                        &conn,
                        request,
                        100,
                        3 * 86400 + 200,
                        TimeZone::UTC,
                        basis,
                        ReportLayout::default(),
                        &Default::default(),
                        &groups,
                        order,
                    )
                    .unwrap();
                    assert_eq!(report_html(&page), report_html(&reference));
                    assert_eq!(page.drilldowns, reference.drilldowns);
                    assert_eq!(
                        super::render::keyboard(&page),
                        super::render::keyboard(&reference)
                    );
                    assert_eq!(page.pages, reference.pages);
                }
            }
        }
    }
}

/// Measure full daily report reads over the same synthetic snapshot workload.
#[test]
#[ignore]
fn chat_report_sliced_bench() {
    let _locale = crate::test_locale::force("en");
    let conn = sliced_fixture(200, 120);
    let request = ReportRequest::new(Period::Today, true);
    let start = std::time::Instant::now();
    let old = per_row_page_with(
        &conn,
        request.clone(),
        100,
        119 * 86400 + 200,
        TimeZone::UTC,
        ReportBasis::Close,
        ReportLayout::default(),
        &Default::default(),
        &[],
        |_| (Default::default(), TelegramReportAccess::Owner),
    )
    .unwrap();
    let before = start.elapsed();
    let start = std::time::Instant::now();
    let new = super::read_page_with(
        &conn,
        request,
        100,
        119 * 86400 + 200,
        &TimeZone::UTC,
        ReportBasis::Close,
        ReportLayout::default(),
        &Default::default(),
        &[],
        crate::HostKind::Station,
        |_| (Default::default(), TelegramReportAccess::Owner),
    )
    .unwrap();
    let after = start.elapsed();
    assert_eq!(report_html(&old), report_html(&new));
    println!(
        "chat_report_sliced_bench before_ms={} after_ms={}",
        before.as_millis(),
        after.as_millis()
    );
}

/// Archived core names can be reused: each distinct uid on a page needs its own native details.
/// Core 1 earned 11 BTC and core 101 earned 41 BTC, independently inserted into the replica.
#[test]
fn paged_details_preserve_distinct_archived_cores_with_the_same_name() {
    let _locale = crate::test_locale::force("en");
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER,core_name TEXT,newrecid INTEGER,closedate INTEGER,profitbtc REAL,spentbtc REAL,basecurrency INTEGER);").unwrap();
    for id in 1..=200 {
        let name = if id == 1 || id == 101 {
            "Reused name".to_string()
        } else {
            format!("Core {id} {}", "x".repeat(180))
        };
        let profit = if id == 1 {
            11.0
        } else if id == 101 {
            41.0
        } else {
            1.0
        };
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,1,150,?3,100,0)",
            rusqlite::params![id, name, profit],
        )
        .unwrap();
    }
    let groups = vec![
        moon_core::config::CoreGroup {
            name: "A".into(),
            cores: (1..=100).collect(),
        },
        moon_core::config::CoreGroup {
            name: "B".into(),
            cores: std::iter::once(1).chain(101..=200).collect(),
        },
    ];
    let mut checked = false;
    for index in 0..200 {
        let mut request = ReportRequest::new(Period::Today, false);
        request.by_exchange = false;
        request.page = index;
        let page = super::read_page_with(
            &conn,
            request,
            100,
            200,
            &TimeZone::UTC,
            ReportBasis::Close,
            Default::default(),
            &Default::default(),
            &groups,
            crate::HostKind::Station,
            |cores| {
                cores.sort_by_key(|(id, _)| *id);
                (Default::default(), super::TelegramReportAccess::Owner)
            },
        )
        .unwrap();
        let repeated = page
            .rows
            .iter()
            .any(|row| matches!(row, super::Row::Repeat(_, name, _) if name == "Reused name"));
        let first = page
            .rows
            .iter()
            .any(|row| matches!(row, super::Row::Line(_, name, _) if name == "Reused name"));
        if repeated && first {
            checked = true;
            let html = super::render::report_html(&page);
            let details = &html[html.find("<details>").unwrap()..];
            assert_eq!(
                details.matches("<b>Reused name</b>").count(),
                2,
                "page {} of {} must include both archived core uids, not deduplicate their shared name",
                index + 1,
                page.pages
            );
            break;
        }
        if index + 1 >= page.pages {
            break;
        }
    }
    assert!(
        checked,
        "fixture must put the two distinct core uids on one production page"
    );
}

/// A fixed 25-row over-read is insufficient when 75 locally newer rows precede a newer-UTC peer.
/// Selecting the top 50 independently inside each core/offset segment keeps that peer without
/// sorting the whole replica on a corrected timestamp.
#[test]
fn mini_app_utc_top_n_segment_merge() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, id INTEGER, newrecid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL,
            basecurrency INTEGER, emulator INTEGER
        );
        CREATE TABLE core_time_offset (
            core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER,
            observed_at INTEGER, source TEXT
        );
        INSERT INTO core_time_offset VALUES
            (1,0,3600,0,'fixture'),(2,0,0,0,'fixture');
        INSERT INTO orders_rep VALUES
            (2,'CORE_B',100,100,'XALPHA',8900,9000,1,100,1,0);",
    )
    .unwrap();
    for index in 0..75_i64 {
        conn.execute(
            "INSERT INTO orders_rep VALUES
             (1,'CORE_A',?1,?1,'XALPHA',11000,?2,1,100,1,0)",
            (index + 1, 12000 + index),
        )
        .unwrap();
    }

    let trades = super::read_mini_trades_on(
        &conn,
        &TimeZone::UTC,
        super::TelegramReportAccess::Viewer(vec![1, 2]),
        Default::default(),
        50,
        None,
        &mut crate::mini_app::read_clock::ReadClock::start("test"),
    )
    .unwrap();

    assert_eq!(trades.len(), 50);
    assert_eq!((trades[0].core_uid, trades[0].close_utc), (2, 9000));
    assert_eq!(trades.last().unwrap().close_utc, 8426);
}

/// A terminal-hosted bot with no saved groups has no station to wait for: keep the core rows.
#[test]
fn groups_view_without_groups_on_the_terminal_host_promises_no_station_send() {
    use moon_core::config::telegram_menu::ReportView;
    let _locale = crate::test_locale::force("en");
    let conn = sliced_fixture(2, 1);
    let page = super::read_page_with(
        &conn,
        ReportRequest::new(Period::Today, false).in_view(ReportView::Groups),
        0,
        1000,
        &TimeZone::UTC,
        ReportBasis::Close,
        ReportLayout::default(),
        &Default::default(),
        &[],
        crate::HostKind::Terminal,
        |_| (Default::default(), TelegramReportAccess::Owner),
    )
    .unwrap();
    let Response::Rich { html, .. } = render(
        &page,
        crate::HostKind::Terminal,
        nav(crate::HostKind::Terminal, true),
    ) else {
        panic!("expected report")
    };
    assert!(!html.contains(&*t!("telegram.report_groups_missing")));
    assert!(html.contains("Core 1") && html.contains("Core 2"));
}
