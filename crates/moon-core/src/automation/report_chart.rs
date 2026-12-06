//! Bounded views of one core-owned saved chart. Only ActiveLib assembles the wire response.
use anyhow::{Context, Result, ensure};
use moonproto::{ReportChart, ReportChartSections as Sections};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Largest millisecond bound a JSON number carries exactly (2^53 - 1).
const MAX_EXACT_JSON_MS: i64 = 9_007_199_254_740_991;

/// Which part of a saved report chart one `report_chart` call returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Summary,
    Trades,
    MiniCandles,
    Segments,
    Figures,
    MovePoints,
    LastPrice,
    LastAvgPrice,
    MarkPrice,
}

impl View {
    /// The wire sections the core must send for this view.
    fn sections(self) -> Sections {
        match self {
            Self::Summary => Sections::ALL,
            Self::Trades => Sections::TRADES,
            Self::MiniCandles => Sections::MINI_CANDLES,
            Self::Segments | Self::Figures | Self::MovePoints => Sections::ORDER_LINES,
            Self::LastPrice | Self::LastAvgPrice | Self::MarkPrice => Sections::PRICES,
        }
    }

    /// Whether rows of this view carry a sample time that `from_ms`/`to_ms` can select on.
    fn has_sample_time(self) -> bool {
        matches!(
            self,
            Self::Trades
                | Self::MiniCandles
                | Self::MovePoints
                | Self::LastPrice
                | Self::LastAvgPrice
                | Self::MarkPrice
        )
    }
}

/// The arguments of one `report_chart` call.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub core: String,
    pub report_uid: String,
    #[serde(default)]
    pub view: View,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub figure_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tail: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_ms: Option<i64>,
}

impl Selection {
    /// Validate the selection and return the core, the signed report UID and the sections to request.
    pub fn keys(&self) -> Result<(u64, i64, Sections)> {
        let uid: i64 = self
            .report_uid
            .parse()
            .context("report_uid must fit signed 64 bits")?;
        ensure!(
            uid != 0 && uid.to_string() == self.report_uid,
            "use the exact signed decimal report_uid from reports_query"
        );
        ensure!(
            self.limit.is_none_or(|n| (1..=100).contains(&n)),
            "limit must be 1..100"
        );
        ensure!(
            self.offset.is_none() || self.tail != Some(true),
            "use tail or offset"
        );
        ensure!(
            (self.view == View::MovePoints) == self.figure_index.is_some(),
            "figure_index is required only for move_points"
        );
        ensure!(
            self.view != View::Summary
                || (self.offset.is_none() && self.limit.is_none() && self.tail.is_none()),
            "summary has no page controls; choose a series"
        );
        match (self.from_ms, self.to_ms) {
            (None, None) => {}
            (Some(from), Some(to)) => {
                ensure!(
                    0 <= from && from <= to && to <= MAX_EXACT_JSON_MS,
                    "supply ordered inclusive UTC milliseconds"
                );
                ensure!(
                    self.view.has_sample_time(),
                    "time selection is available for trades, mini_candles, move_points, last_price, last_avg_price and mark_price"
                );
            }
            _ => anyhow::bail!("supply from_ms and to_ms together"),
        }
        Ok((self.core.parse()?, uid, self.view.sections()))
    }

    /// The `report_chart` arguments that continue this selection at another view, figure or offset.
    fn call(&self, view: View, figure_index: Option<usize>, offset: Option<usize>) -> Value {
        let args = Self {
            view,
            figure_index,
            offset,
            tail: None,
            from_ms: self.from_ms.filter(|_| view == self.view),
            to_ms: self.to_ms.filter(|_| view == self.view),
            ..self.clone()
        };
        json!({"tool":"report_chart","arguments":args})
    }

    /// One summary row: a section's state, count, observed time range and the call that reads it.
    fn summary(&self, view: View, count: Option<usize>, bounds: Option<(i64, i64)>) -> Value {
        let mut row = json!({"view":view,"state":state(count),"count":count});
        if let Some((first, last)) = bounds {
            row["first_observed_ms"] = json!(first);
            row["last_observed_ms"] = json!(last);
        }
        if count.is_some_and(|n| n > 0) {
            row["read"] = self.call(view, None, None);
        }
        row
    }

    /// One page of a sampled section, filtered by the inclusive time bounds and paged in saved order.
    fn page<T>(
        &self,
        data: Option<&[T]>,
        columns: &[&str],
        time: impl Fn(&T) -> Option<i64>,
        project: impl Fn(usize, &T) -> Value,
    ) -> Value {
        let rows = data.unwrap_or_default();
        let requested = self.from_ms.zip(self.to_ms);
        let accepts = |at: Option<i64>| {
            requested.is_none_or(|(from, to)| at.is_some_and(|at| (from..=to).contains(&at)))
        };
        let mut stored_bounds = None;
        let mut selected_bounds = None;
        let count = if self.view.has_sample_time() {
            let mut selected = 0;
            for row in rows {
                let at = time(row);
                include_time(&mut stored_bounds, at);
                if accepts(at) {
                    selected += 1;
                    include_time(&mut selected_bounds, at);
                }
            }
            selected
        } else {
            rows.len()
        };
        let limit = self.limit.unwrap_or(25);
        let offset = if self.tail == Some(true) {
            count.saturating_sub(limit)
        } else {
            self.offset.unwrap_or(0)
        };
        let start = offset.min(count);
        let mut returned_bounds = None;
        let values: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| accepts(time(row)))
            .skip(start)
            .take(limit)
            .map(|(index, row)| {
                include_time(&mut returned_bounds, time(row));
                project(index, row)
            })
            .collect();
        let end = start + values.len();
        let selected_count = data.map(|_| count);
        let mut page = json!({"state":state(selected_count),"count":selected_count,"offset":start,
            "columns":columns,"rows":values,"has_more":end < count});
        if self.view.has_sample_time() {
            page["coverage"] = json!({
                "bounds":"inclusive",
                "requested_utc_ms":requested,
                "stored_count":data.map(<[T]>::len),
                "stored_observed_utc_ms":stored_bounds,
                "selected_observed_utc_ms":selected_bounds,
                "returned_observed_utc_ms":returned_bounds,
                "continuous_market_coverage":null,
                "time_basis":match self.view {
                    View::MiniCandles => "Stored candle timestamp. Constituent print times are unavailable.",
                    View::MovePoints => "Saved drawing point timestamp. A time filter excludes points with unset time.",
                    _ => "Stored sample timestamp.",
                },
            });
        }
        if end < count {
            page["next_page"] = self.call(self.view, self.figure_index, Some(end));
        }
        page
    }
}

/// Widen `bounds` to cover `time`, when there is one.
fn include_time(bounds: &mut Option<(i64, i64)>, time: Option<i64>) {
    if let Some(time) = time {
        let (first, last) = bounds.get_or_insert((time, time));
        *first = (*first).min(time);
        *last = (*last).max(time);
    }
}

/// A section as the reply names it: omitted, empty or present.
fn state(count: Option<usize>) -> &'static str {
    match count {
        None => "omitted_or_unsupported",
        Some(0) => "empty",
        Some(_) => "present",
    }
}

/// First and last sample time of rows kept in saved order.
fn bounds<T>(rows: Option<&[T]>, time: impl Fn(&T) -> i64) -> Option<(i64, i64)> {
    let rows = rows?;
    Some((time(rows.first()?), time(rows.last()?)))
}

/// The answer for a chart request the core did not fulfil, keeping each failure kind distinct.
pub fn failure(args: &Selection, error: moonproto::ReportChartError) -> Value {
    use moonproto::ReportChartError::*;
    let status = match &error {
        FileUnavailable => "file_unavailable",
        TimedOut => "timed_out",
        Interrupted => "interrupted",
        InvalidResponse => "invalid_response",
        Core(_) => "core_refused",
    };
    json!({"core":args.core,"report_uid":args.report_uid,"view":args.view,
        "source":"core_saved_report_chart","status":status,
        "requested_utc_ms":args.from_ms.zip(args.to_ms),
        "detail":error.to_string().chars().take(500).collect::<String>(),
        "coverage":"Unknown. No partial chart was returned. A timeout alone cannot identify a legacy core."})
}

/// The answer for a core that was not asked at all: its build or mode does not serve saved charts
/// (`status` from `SessionManager::automation_core_read_unsupported`).
pub fn unsupported(args: &Selection, status: &str) -> Value {
    json!({"core":args.core,"report_uid":args.report_uid,"view":args.view,
        "source":"core_saved_report_chart","status":status,
        "requested_utc_ms":args.from_ms.zip(args.to_ms),
        "detail":"Not requested: saved charts need MoonBot 7.73 N12 or later and a core that is not in Compact mode. build_unknown passes once the core reports its build.",
        "coverage":"Unknown. Nothing was asked of the core."})
}

/// The same projection serves every caller, including a direct tail request without a summary round trip.
pub fn project(args: &Selection, chart: &ReportChart) -> Result<Value> {
    use View::*;
    ensure!(
        chart.report_uid.to_string() == args.report_uid,
        "chart identity mismatch"
    );
    let trades = chart.trades.as_deref();
    let candles = chart.mini_candles.as_deref();
    let orders = chart.order_lines.as_ref();
    let prices = chart.prices.as_ref();
    let series = |view| {
        prices.map(|p| match view {
            LastPrice => p.last_price.as_slice(),
            LastAvgPrice => p.last_avg_price.as_slice(),
            MarkPrice => p.mark_price.as_slice(),
            _ => unreachable!("not a price view"),
        })
    };
    let mut result = match args.view {
        Summary => {
            // The producer preserves trade file order; only candles and price samples are sorted.
            let trade_bounds = trades.and_then(|rows| {
                let first = rows.first()?.unix_millis();
                Some(rows.iter().fold((first, first), |(min, max), row| {
                    let at = row.unix_millis();
                    (min.min(at), max.max(at))
                }))
            });
            let mut sections = vec![
                args.summary(Trades, trades.map(<[_]>::len), trade_bounds),
                args.summary(
                    MiniCandles,
                    candles.map(<[_]>::len),
                    bounds(candles, |c| c.unix_millis()),
                ),
                args.summary(Segments, orders.map(|o| o.segments.len()), None),
                args.summary(Figures, orders.map(|o| o.figures.len()), None),
            ];
            for view in [LastPrice, LastAvgPrice, MarkPrice] {
                let rows = series(view);
                sections.push(args.summary(
                    view,
                    rows.map(<[_]>::len),
                    bounds(rows, |p| p.time.unix_millis()),
                ));
            }
            json!({"sections":sections,"coverage":"First/last are returned samples only. Continuous market coverage, fills and worker identity cannot be inferred."})
        }
        Trades => args.page(
            trades,
            &["time_ms", "price", "side", "quantity"],
            |t| Some(t.unix_millis()),
            |_, t| {
                json!([
                    t.unix_millis(),
                    t.price,
                    if t.is_buy() { "buy" } else { "sell" },
                    t.quantity()
                ])
            },
        ),
        MiniCandles => args.page(
            candles,
            &[
                "time_ms",
                "trade_count",
                "min_price",
                "max_price",
                "buy_volume",
                "sell_volume",
            ],
            |c| Some(c.unix_millis()),
            |_, c| {
                json!([
                    c.unix_millis(),
                    c.cnt,
                    c.min_price,
                    c.max_price,
                    c.buy_vol,
                    c.sell_vol
                ])
            },
        ),
        Segments => args.page(
            orders.map(|o| o.segments.as_slice()),
            &[
                "chart_order_id",
                "order_type",
                "create_ms",
                "close_ms",
                "mean_price",
                "closed",
                "canceled",
                "short",
                "own_leg",
                "emulator",
            ],
            |_| None,
            |_, o| {
                json!([
                    o.native_order_id.map(|id| id.to_string()),
                    format!("{:?}", o.order_type),
                    o.create_time.unix_millis(),
                    o.close_time.map(|t| t.unix_millis()),
                    o.mean_price,
                    o.is_closed,
                    o.canceled,
                    o.is_short,
                    o.own_leg,
                    o.emulator
                ])
            },
        ),
        Figures => args.page(
            orders.map(|o| o.figures.as_slice()),
            &[
                "figure_index",
                "chart_order_id",
                "order_type",
                "stop_ms",
                "stop_price",
                "point_count",
                "points_read",
            ],
            |_| None,
            |i, f| {
                json!([
                    i,
                    f.native_order_id.map(|id| id.to_string()),
                    format!("{:?}", f.order_type),
                    (f.stop_time != moonproto::MoonTime::ZERO).then(|| f.stop_time.unix_millis()),
                    f.stop_price,
                    f.points.len(),
                    args.call(MovePoints, Some(i), None)
                ])
            },
        ),
        MovePoints => {
            let index = args
                .figure_index
                .context("select a figure_index from figures")?;
            let points = orders
                .map(|o| {
                    o.figures
                        .get(index)
                        .context("figure_index is outside this chart")
                })
                .transpose()?
                .map(|f| f.points.as_slice());
            let point_time = |p: &moonproto::OrderLinePoint| {
                (p.time != moonproto::MoonTime::ZERO).then(|| p.time.unix_millis())
            };
            let mut page = args.page(points, &["time_ms", "price"], point_time, |_, p| {
                json!([point_time(p), p.price])
            });
            page["figure_index"] = json!(index);
            page
        }
        view @ (LastPrice | LastAvgPrice | MarkPrice) => args.page(
            series(view),
            &["time_ms", "price"],
            |p| Some(p.time.unix_millis()),
            |_, p| json!([p.time.unix_millis(), p.price]),
        ),
    };
    result["core"] = json!(args.core);
    result["report_uid"] = json!(args.report_uid);
    result["view"] = json!(args.view);
    result["source"] = json!("core_saved_report_chart");
    result["status"] = json!("ready");
    result["units"] = json!(
        "Unix UTC milliseconds; trade/candle/price values are stored f32, geometry is f64. Chart trades are market prints with stored quantities. Quote notional and contract normalization are unavailable. Geometry IDs are chart-local with order_type."
    );
    Ok(result)
}

#[cfg(test)]
mod tests;
