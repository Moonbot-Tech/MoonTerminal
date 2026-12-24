//! Grant-scoped reads of existing Station recordings. The owner resolves the native address,
//! then the ordinary bounded report worker reads local stores without asking any feed for data.
use anyhow::{Context, Result, ensure};
use moon_core::db::order_traces::{TraceEntry, read_one_bounded};
use moon_core::feed::{ArchivedLineKind, Side, Tick};
use moon_core::market::price_recorder::{PriceSample, PriceSpan, read_bounded};
use moon_core::market::trade_replay::trade_cache::{StoredSpan, TapeFile};
use moon_core::market::trade_replay::venue_caps::{tick_qty_is_contracts, trade_route};
use moon_core::market::trade_replay::{Coverage, TileSource};
use moon_core::venue::venue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The read-only tool over the Station's own recordings.
pub(super) const TOOL: &str = "recorded_archive";
/// Owner call that resolves the venue of a core's exact native market. Not in the catalog, so
/// no client can send it.
pub(super) const SCOPE: &str = "__recorded_archive_scope";
/// Longest time page one call decodes.
const PAGE_MS: i64 = 15 * 60 * 1000;
/// Most trace points one page returns.
const TRACE_POINTS: usize = 64;
/// Largest millisecond bound a JSON number carries exactly (2^53 - 1).
const MAX_EXACT_JSON_MS: i64 = 9_007_199_254_740_991;

/// Which recording one call reads.
#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub(super) enum Selection {
    Tape(Window),
    Prices(Window),
    Traces(Trace),
}

/// How a tape or price window is laid out.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum WindowView {
    #[default]
    Spans,
    Prints,
    States,
}

/// A tape or price window on one core's exact native market.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Window {
    #[serde(with = "moon_core::automation::ids")]
    core: u64,
    market: String,
    expected_exchange: Option<String>,
    from_ms: i64,
    to_ms: i64,
    #[serde(default)]
    view: WindowView,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

/// The archived chart geometry of one report.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trace {
    #[serde(with = "moon_core::automation::ids")]
    core: u64,
    report_uid: String,
    #[serde(default)]
    offset: usize,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
}

impl Selection {
    /// Parse and validate the call's arguments before any owner or store is touched.
    pub(super) fn parse(arguments: &Value) -> Result<Self> {
        let selection: Self = serde_json::from_value(arguments.clone())?;
        match &selection {
            Self::Tape(w) => w.validate(WindowView::Prints, "prints")?,
            Self::Prices(w) => w.validate(WindowView::States, "states")?,
            Self::Traces(t) => {
                t.uid()?;
                match (t.from_ms, t.to_ms) {
                    (None, None) => {}
                    (Some(from), Some(to)) => validate_bounds(from, to)?,
                    _ => anyhow::bail!("supply from_ms and to_ms together"),
                }
            }
        }
        Ok(selection)
    }

    /// Read the selected recording from `host`'s stores; `exchange` is the venue the owner resolved
    /// for the market.
    pub(super) fn read(&self, exchange: Option<&str>, host: &super::Host) -> Result<Value> {
        match self {
            Self::Traces(t) => Ok(t.project(read_one_bounded(t.core, t.uid()?)?.as_ref())),
            Self::Tape(w) => {
                let exchange = w.scoped_exchange(exchange)?;
                let spans = if host.tape.try_exists()? {
                    TapeFile::open(&host.tape)?.bounded_spans(
                        exchange,
                        &w.market,
                        w.from_ms,
                        w.end(),
                    )?
                } else {
                    Vec::new()
                };
                let mut answer = w.tape(exchange, spans)?;
                if let Some(source) = answer.pointer_mut("/lineage/Station") {
                    *source = json!(host.words.station_tape);
                }
                Ok(answer)
            }
            Self::Prices(w) => {
                let exchange = w.scoped_exchange(exchange)?;
                let spans = read_bounded(exchange, &w.market, w.from_ms, w.end())?;
                Ok(w.prices(exchange, spans))
            }
        }
    }
}

/// Ordered, nonnegative inclusive bounds a JSON number carries exactly.
fn validate_bounds(from_ms: i64, to_ms: i64) -> Result<()> {
    ensure!(
        0 <= from_ms && from_ms <= to_ms && to_ms <= MAX_EXACT_JSON_MS,
        "supply ordered inclusive UTC milliseconds"
    );
    Ok(())
}

impl Window {
    /// Check the bounds, market, expected venue and view, and that offset and limit come only with
    /// the detailed view.
    fn validate(&self, detail: WindowView, name: &str) -> Result<()> {
        validate_bounds(self.from_ms, self.to_ms)?;
        ensure!(
            !self.market.is_empty() && self.market.len() <= 128,
            "supply the exact native market"
        );
        ensure!(
            self.expected_exchange
                .as_deref()
                .is_none_or(|exchange| (10..=12).contains(&exchange.len())),
            "expected_exchange must be the exchange key returned by recorded_archive"
        );
        ensure!(
            self.view == WindowView::Spans || self.view == detail,
            "allowed views for this source: spans, {name}"
        );
        ensure!(
            self.view != WindowView::Spans || (self.offset == 0 && self.limit.is_none()),
            "offset and limit select detail rows; use view={name}"
        );
        ensure!(
            self.limit.is_none_or(|limit| (1..=100).contains(&limit)),
            "limit must be 1..100"
        );
        Ok(())
    }

    /// The resolved venue, refused when it differs from the one a continuation expects.
    fn scoped_exchange<'a>(&self, exchange: Option<&'a str>) -> Result<&'a str> {
        let exchange = exchange.context("no scoped native venue")?;
        ensure!(
            self.expected_exchange
                .as_deref()
                .is_none_or(|expected| expected == exchange),
            "archive venue differs from expected_exchange; start a new window on the intended core"
        );
        Ok(exchange)
    }

    /// Inclusive end of this call's time page.
    fn end(&self) -> i64 {
        self.to_ms.min(self.from_ms + PAGE_MS - 1)
    }

    /// A span clipped to this page, `None` when they do not meet.
    fn clip(&self, from: i64, to: i64) -> Option<(i64, i64)> {
        let from = self.from_ms.max(from);
        let to = self.end().min(to);
        (from <= to).then_some((from, to))
    }

    /// The arguments that continue this window at another page or row offset.
    fn call(&self, source: &str, exchange: &str, from_ms: i64, offset: usize) -> Value {
        let mut arguments = json!({
            "core":self.core.to_string(),"source":source,"market":self.market,
            "expected_exchange":exchange,
            "from_ms":from_ms,"to_ms":self.to_ms,
        });
        if self.view != WindowView::Spans {
            arguments["view"] = json!(self.view);
            arguments["offset"] = json!(offset);
            if let Some(limit) = self.limit {
                arguments["limit"] = json!(limit);
            }
        }
        json!({"tool":TOOL,"arguments":arguments})
    }

    /// The common answer of a window: page, coverage, gaps and decoded spans.
    fn result(&self, source: &str, exchange: &str, spans: Vec<Value>, covered: &Coverage) -> Value {
        let end = self.end();
        let wanted = Coverage::one((self.from_ms, end));
        let gaps = wanted.minus(covered);
        let mut value = json!({"source":source,"view":self.view,"core":self.core.to_string(),"exchange":exchange,
            "market":self.market,"page_utc_ms":[self.from_ms,end],"bounds":"inclusive",
            "market_key":{"exchange":exchange,"market":self.market},
            "requested_to_ms":self.to_ms,"covered_utc_ms":covered.spans(),"gaps_utc_ms":gaps.spans(),
            "coverage":"Only decoded Station recorder spans. Gaps may include missing, expired or unreadable data. Each page is a new archive read. Observations are venue/market-wide."});
        if self.view == WindowView::Spans {
            value["spans"] = json!(spans);
        }
        if end < self.to_ms {
            value["next_page"] = self.call(source, exchange, end + 1, 0);
        }
        value
    }

    /// Add one bounded page of detailed rows and its continuation to `result`.
    fn detail<T>(
        &self,
        result: &mut Value,
        source: &str,
        exchange: &str,
        columns: &[&str],
        rows: impl Iterator<Item = T>,
        project: impl Fn(T) -> Value,
    ) {
        let limit = self.limit.unwrap_or(25);
        let mut values = Vec::with_capacity(limit);
        let mut count = 0;
        for (index, row) in rows.enumerate() {
            count = index + 1;
            if index >= self.offset && values.len() < limit {
                values.push(project(row));
            }
        }
        let offset = self.offset.min(count);
        let end = offset + values.len();
        result["row_offset"] = json!(offset);
        result["selected_rows_in_time_page"] = json!(count);
        result["columns"] = json!(columns);
        result["rows"] = json!(values);
        result["row_paging"] = json!(
            "Offsets preserve stored order including equal-time rows. Each call rereads this archive; backfill or retention can change offsets."
        );
        if end < count {
            result["next_page"] = self.call(source, exchange, self.from_ms, end);
        }
    }

    /// Answer a tape window from the filed spans.
    fn tape(&self, exchange: &str, spans: Vec<StoredSpan>) -> Result<Value> {
        let mut covered = Coverage::none();
        let mut rows = Vec::new();
        let mut slices = Vec::new();
        let mut previous_end = None;
        for span in &spans {
            let Some((from, to)) = self.clip(span.from_ms, span.to_ms) else {
                continue;
            };
            ensure!(
                previous_end.is_none_or(|end| end < from),
                "overlapping stored tape spans; narrow the interval to disjoint recorded spans"
            );
            ensure!(
                span.ticks.iter().all(|t| {
                    (span.from_ms as f64..=span.to_ms as f64).contains(&t.time_ms)
                        && t.time_ms.fract() == 0.0
                }) && span
                    .ticks
                    .windows(2)
                    .all(|pair| pair[0].time_ms <= pair[1].time_ms),
                "invalid stored tape times; coverage is unknown for this read"
            );
            previous_end = Some(to);
            let start = span.ticks.partition_point(|t| t.time_ms < from as f64);
            let finish = span.ticks.partition_point(|t| t.time_ms <= to as f64);
            let ticks = &span.ticks[start..finish];
            if self.view == WindowView::Spans {
                rows.push(tape_summary(from, to, ticks, span.source));
            } else {
                slices.push((ticks, span.source));
            }
            covered.add((from, to));
        }
        let mut value = self.result("tape", exchange, rows, &covered);
        value["precision"] = json!(
            "Stored print times are UTC milliseconds; prices are f32. Price ranges use finite observations in this clipped span."
        );
        if self.view == WindowView::Prints {
            let venue_quantity_unit = venue_quantity_unit(exchange);
            let prints = slices
                .into_iter()
                .flat_map(|(ticks, source)| ticks.iter().map(move |tick| (tick, source)));
            self.detail(
                &mut value,
                "tape",
                exchange,
                &[
                    "time_ms",
                    "price",
                    "quantity",
                    "side",
                    "filed_source",
                    "quantity_unit",
                ],
                prints,
                |(tick, source)| {
                    let side = match tick.side {
                        Side::Buy => "buy",
                        Side::Sell => "sell",
                    };
                    let unit = match source {
                        // A core counts coins on every exchange, the contract ones included.
                        // So does a file.
                        TileSource::Core | TileSource::File => Some("base_asset"),
                        TileSource::Venue => venue_quantity_unit,
                        _ => None,
                    };
                    json!([
                        tick.time_ms as i64,
                        tick.price,
                        tick.qty,
                        side,
                        format!("{source:?}"),
                        unit
                    ])
                },
            );
            value["precision"] = json!(
                "Tape stores whole UTC milliseconds and f32 price and quantity. Source resolution may be coarser; rows with the same timestamp are in filed order. Nonfinite numeric values serialize as null."
            );
            value["lineage"] = json!({
                "Venue":"Venue public trade route or archive, which can publish aggregated prints.",
                "Core":"A matching core's retained market trades or live ring recorded by Station. The donor core is unavailable per row.",
                "Station":super::Words::STATION.station_tape,
                "File":"A tape file the user put in, made by another terminal or by Moonbot. Quantities are coins on every venue.",
                "Unknown(code)":"Unrecognized source code preserved from the file.",
            });
            value["units"] = json!(
                "Price is the recorded native market price. Quantity is the stored wire size, and quantity_unit says what it counts: a core's prints count the base asset on every exchange, a venue's public route counts contracts on some. One tape can hold both, so never sum quantities across units; null means the unit is unknown. Side is the stored trade direction, independent of quantity sign. Quote notional, contract multipliers and account executions are unavailable."
            );
        }
        Ok(value)
    }

    /// Answer a price window from the recorded spans.
    fn prices(&self, exchange: &str, spans: Vec<PriceSpan>) -> Value {
        let mut covered = Coverage::none();
        let mut rows = Vec::new();
        let mut slices = Vec::new();
        for span in &spans {
            let Some((from, to)) = self.clip(span.from_ms, span.to_ms) else {
                continue;
            };
            // The state before the cut contributes only inside its own filed span.
            let start = span.samples.partition_point(|s| s.t_ms < from);
            let finish = span.samples.partition_point(|s| s.t_ms <= to);
            let has_carry = start > 0 && span.samples.get(start).is_none_or(|s| s.t_ms > from);
            let states = &span.samples[start - usize::from(has_carry)..finish];
            // An empty/broken record cannot establish a held price.
            let Some(first) = states.first() else {
                continue;
            };
            let start_ms = from.max(first.t_ms);
            if self.view == WindowView::Spans {
                rows.push(price_summary(start_ms, to, states));
            } else {
                slices.push((start_ms, to, states));
            }
            covered.add((start_ms, to));
        }
        let mut value = self.result("prices", exchange, rows, &covered);
        value["precision"] = json!(
            "Bid, ask and mark are f64. UTC millisecond bounds describe where the replay state applies. Coverage clipping, segment seams and preferred/legacy overlap can move a carried state to a boundary. The legacy effective_state_rows count and finite-value ranges include the carried state and decoded records superseded within the same millisecond. Use view=states for states that apply for at least one millisecond. Original update times, raw update counts and exchange event times are unknown."
        );
        if self.view == WindowView::States {
            let states = slices.into_iter().flat_map(|(from, to, samples)| {
                samples
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, state)| {
                        let from = from.max(state.t_ms);
                        let to = samples
                            .get(index + 1)
                            .map_or(to, |next| next.t_ms.saturating_sub(1));
                        (from <= to).then_some((from, to, state))
                    })
            });
            self.detail(
                &mut value,
                "prices",
                exchange,
                &["effective_from_ms", "effective_to_ms", "bid", "ask", "mark"],
                states,
                |(from, to, state)| json!([from, to, state.bid, state.ask, state.mark]),
            );
            value["precision"] = json!(
                "Bid, ask and mark are f64 recorded replay values. Inclusive UTC millisecond bounds denote where a state applies inside decoded coverage. A carried state can start at the requested or preferred/legacy boundary. Original quote updates, exchange event times and raw update counts are unavailable."
            );
            value["raw_update_count"] = Value::Null;
        }
        value
    }
}

/// The quantity unit a venue's tape is filed in, when the venue table knows it.
fn venue_quantity_unit(exchange: &str) -> Option<&'static str> {
    let (platform, _) = exchange.split_once(':')?;
    let venue = venue(platform.parse().ok()?)?;
    // Archive-only Bybit data can come from CSV fields with different evidence for units.
    // Its stored source tag does not carry the CSV field, so leave those units unknown.
    trade_route(venue)?;
    Some(if tick_qty_is_contracts(venue) {
        "contracts"
    } else {
        "base_asset"
    })
}

/// Count, price range and time range of the prints of one span.
fn tape_summary(from: i64, to: i64, ticks: &[Tick], source: TileSource) -> Value {
    let buy = ticks.iter().filter(|t| t.side == Side::Buy).count();
    let mut prices = Range::default();
    for tick in ticks {
        prices.include(f64::from(tick.price));
    }
    json!({"from_ms":from,"to_ms":to,"buy_prints":buy,"sell_prints":ticks.len()-buy,
        "quiet":ticks.is_empty(),"first_print_ms":ticks.first().map(|t| t.time_ms as i64),
        "last_print_ms":ticks.last().map(|t| t.time_ms as i64),
        "price_range":prices.0,"filed_source":format!("{source:?}")})
}

/// Count and bid/ask/mark ranges of the states of one span.
fn price_summary(from: i64, to: i64, states: &[PriceSample]) -> Value {
    let mut bid = Range::default();
    let mut ask = Range::default();
    let mut mark = Range::default();
    for state in states {
        bid.include(state.bid);
        ask.include(state.ask);
        mark.include(state.mark);
    }
    json!({"from_ms":from,"to_ms":to,"effective_state_rows":states.len(),
        "raw_update_count":null,"bid_range":bid.0,"ask_range":ask.0,"mark_range":mark.0})
}

/// Minimum and maximum of the finite values seen.
#[derive(Default)]
struct Range(Option<[f64; 2]>);
impl Range {
    /// Widen the range to `value` when it is finite.
    fn include(&mut self, value: f64) {
        if value.is_finite() {
            let bounds = self.0.get_or_insert([value, value]);
            bounds[0] = bounds[0].min(value);
            bounds[1] = bounds[1].max(value);
        }
    }
}

impl Trace {
    /// The exact signed report UID.
    fn uid(&self) -> Result<i64> {
        let uid: i64 = self
            .report_uid
            .parse()
            .context("report_uid must fit signed 64 bits")?;
        ensure!(
            uid != 0 && self.report_uid == uid.to_string(),
            "use the exact signed decimal report_uid from reports_query"
        );
        Ok(uid)
    }

    /// Answer a trace read from the archived entry, if any.
    fn project(&self, entry: Option<&TraceEntry>) -> Value {
        let requested = self.from_ms.zip(self.to_ms);
        let mut value = json!({"source":"traces","core":self.core.to_string(),"report_uid":self.report_uid,
            "requested_utc_ms":requested,"bounds":"inclusive","continuous_market_coverage":null,
            "provenance":"Station archived core chart geometry. Unreadable lines or partial trailing coordinates may be omitted. Drawing order, UTC ms and f64 prices are retained; geometry can be inherited."});
        match entry {
            None => value["status"] = json!("not_filed"),
            Some(TraceEntry::Empty { checked_at_ms }) => {
                value["status"] = json!("filed_empty");
                value["checked_at_ms"] = json!(checked_at_ms);
            }
            Some(TraceEntry::Lines(lines)) => {
                let total: usize = lines.iter().map(|line| line.points.len()).sum();
                value["status"] = json!(if total == 0 {
                    "no_decodable_points"
                } else {
                    "geometry"
                });
                value["decodable_lines"] = json!(lines.len());
                value["decodable_points"] = json!(total);
                value["columns"] = json!([
                    "line_index",
                    "point_index",
                    "own",
                    "kind",
                    "utc_ms",
                    "price",
                    "stop_time_ms",
                    "stop_price"
                ]);
                let mut stored_observed = Range::default();
                let mut selected_observed = Range::default();
                let mut returned_observed = Range::default();
                let mut selected = 0;
                let mut rows = Vec::new();
                let points = lines.iter().enumerate().flat_map(|(i, line)| {
                    line.points
                        .iter()
                        .enumerate()
                        .map(move |(j, point)| (i, line, j, point))
                });
                for (i, line, j, &(t, p)) in points {
                    stored_observed.include(t);
                    if requested.is_some_and(|(from, to)| !(from as f64..=to as f64).contains(&t)) {
                        continue;
                    }
                    selected_observed.include(t);
                    selected += 1;
                    if selected <= self.offset || rows.len() == TRACE_POINTS {
                        continue;
                    }
                    let kind = match line.kind {
                        ArchivedLineKind::Entry => "entry",
                        ArchivedLineKind::Exit => "exit",
                    };
                    rows.push(json!([
                        i,
                        j,
                        line.own,
                        kind,
                        t,
                        p,
                        line.stop_time_ms,
                        line.stop_price
                    ]));
                    returned_observed.include(t);
                }
                let offset = self.offset.min(selected);
                let next = offset + rows.len();
                value["selected_points"] = json!(selected);
                value["row_offset"] = json!(offset);
                value["stored_observed_utc_ms"] = json!(stored_observed.0);
                value["selected_observed_utc_ms"] = json!(selected_observed.0);
                value["returned_observed_utc_ms"] = json!(returned_observed.0);
                value["rows"] = json!(rows);
                if next < selected {
                    let mut arguments = json!({"source":"traces",
                        "core":self.core.to_string(),"report_uid":self.report_uid,"offset":next});
                    if let Some((from, to)) = requested {
                        arguments["from_ms"] = json!(from);
                        arguments["to_ms"] = json!(to);
                    }
                    value["next_page"] = json!({"tool":TOOL,"arguments":arguments});
                }
            }
        }
        value
    }
}

#[cfg(test)]
mod tests;
