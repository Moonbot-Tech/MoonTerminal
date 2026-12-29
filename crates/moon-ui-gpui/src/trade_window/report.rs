//! Public replay facts. The editor's translated overlay and transport diagnostics stay local.
use super::{
    TickStatus, TradeReplayEmpty, TradeReplayFailure, TradeReplaySource, TradeWindowState,
};
use crate::controls::coin_menu::ReportDetails;
use moon_core::{
    db::{ChartTradeRecord, ReportAxis, ReportStamp},
    problem_report::input::{DealDisplay, Order, PanelCopy, Side, Trade},
};

/// Keep unmeasured stamps on the core's own clock, without replay's instant-trade alignment.
fn local(stamp: ReportStamp) -> Option<i64> {
    match stamp {
        ReportStamp::Seconds(s) => s.checked_mul(1000),
        ReportStamp::Millis(ms) => Some(ms),
    }
    .filter(|ms| *ms > 0)
}

/// The Report's published task and replica discriminator survive the asynchronous chart read.
pub(super) fn trade(
    record: &ChartTradeRecord,
    published: Option<ReportDetails>,
    axis: &ReportAxis,
) -> Trade {
    let details = published.unwrap_or_else(|| {
        let start = local(record.buy_stamp());
        let end = local(record.close_stamp());
        let offset_secs = end
            .or(start)
            .and_then(|ms| axis.offset_secs(record.core_uid, ms.div_euclid(1000)));
        let (opened, closed) = if offset_secs.is_some() {
            let (entry, exit) = super::utc_stamps_ms(record, axis);
            (start.map(|_| entry), end.map(|_| exit))
        } else {
            (start, end)
        };
        ReportDetails {
            short: Some(record.is_short),
            opened,
            closed,
            offset_secs,
            ..Default::default()
        }
    });
    Trade {
        newrecid: details.newrecid,
        report_uid: details
            .report_uid
            .or(record.report_uid)
            .filter(|id| *id != 0),
        order: Order {
            chart_market: None,
            copy: details.copy.map(PanelCopy::Report),
            uid: record.core_uid,
            coin: Some(record.coin.clone()),
            task: details.task,
            side: details
                .short
                .map(|short| if short { Side::Short } else { Side::Long }),
            strategy: record.strategy_id.map(|id| id as u64),
        },
        opened: details.opened,
        closed: details.closed,
        offset_secs: details.offset_secs,
    }
}

/// State the actual tick attempt separately from what was drawn.
fn ticks(status: TickStatus) -> String {
    match status {
        TickStatus::Pending => "ожидается загрузка".into(),
        TickStatus::Streaming => "загрузка продолжается".into(),
        TickStatus::AwaitingCore => "ожидается ответ ядра".into(),
        TickStatus::ContextUnavailable => "тики есть, свечи не загрузились".into(),
        TickStatus::NoRoute => "источник недоступен".into(),
        TickStatus::ArchivePending { retry_at_ms } => format!(
            "архив ещё не опубликован, следующая проверка в {} UTC",
            moon_core::applog::split_unix_ms(retry_at_ms).1
        ),
        TickStatus::Disabled => "загрузка выключена".into(),
        TickStatus::OutOfRetention { retention_ms } => {
            format!("за пределами срока хранения {} ч", retention_ms / 3_600_000)
        }
        TickStatus::NoTrades => "за этот период сделок нет".into(),
        TickStatus::RateLimited { retry_in_s } => {
            format!("лимит биржи, повтор через {retry_in_s} с")
        }
        TickStatus::Failed => "не загрузились".into(),
        TickStatus::Served => "получены".into(),
    }
}

/// File wording is Russian even when the editor uses another language.
pub(super) fn display(state: &TradeWindowState) -> DealDisplay {
    let mut display = DealDisplay::default();
    let failure = match state {
        TradeWindowState::Loading => {
            display.screen = Some("загрузка данных".into());
            return display;
        }
        TradeWindowState::Ready {
            source,
            tf_min,
            tick_status,
            partial,
            ..
        } => {
            let series = match source {
                TradeReplaySource::Klines1m => "свечи биржи",
                TradeReplaySource::Ticks => "тики биржи",
                TradeReplaySource::CoreTicks => "тики из архива ядра",
            };
            let coverage = if *partial {
                ", частичное покрытие"
            } else {
                ""
            };
            display.screen = Some(format!("график: {series}{coverage}"));
            if *source == TradeReplaySource::Klines1m || *partial {
                display.candles = Some(format!("интервал {tf_min} мин"));
            }
            display.ticks = Some(ticks(*tick_status));
            return display;
        }
        TradeWindowState::Empty(reason) => {
            display.screen = Some("график пуст".into());
            match reason {
                TradeReplayEmpty::NoDataInWindow => "за это время по рынку нет данных".to_owned(),
                TradeReplayEmpty::NoEndpoint { brand } => {
                    format!("для {} нет источника данных", brand.display())
                }
                TradeReplayEmpty::CoreNotConnected => "ядро не подключено".into(),
                TradeReplayEmpty::DegenerateWindow => {
                    "некорректное время открытия или закрытия сделки".into()
                }
            }
        }
        TradeWindowState::Failed(reason) => {
            display.screen = Some("не удалось загрузить график".into());
            match reason {
                TradeReplayFailure::RateLimited { retry_in_s } => {
                    format!("биржа ограничила запросы, повтор через {retry_in_s} с")
                }
                TradeReplayFailure::Transient { .. } => {
                    "не удалось получить данные с биржи, можно повторить".into()
                }
                TradeReplayFailure::UnknownSymbol => "биржа не распознала рынок".into(),
            }
        }
    };
    display.failure = Some(failure.clone());
    display.reason = Some(failure);
    display
}

#[cfg(test)]
mod tests;
