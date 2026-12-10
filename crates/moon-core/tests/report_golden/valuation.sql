CREATE TABLE rates (
    algorithm_version INTEGER, quote_ordinal INTEGER, minute_utc INTEGER, resolved_minute_utc INTEGER,
    rate_usdt REAL, price_basis INTEGER, provider TEXT, symbol TEXT, orientation INTEGER,
    candle_open_ms INTEGER, candle_close_ms INTEGER, leg1_rate REAL,
    leg2_provider TEXT, leg2_symbol TEXT, leg2_orientation INTEGER, leg2_rate REAL,
    PRIMARY KEY (algorithm_version, quote_ordinal, minute_utc)
);
CREATE TABLE rate_searches (
    algorithm_version INTEGER, quote_ordinal INTEGER, minute_utc INTEGER, searched_through_minute INTEGER,
    next_retry_at_ms INTEGER, attempts INTEGER, updated_at_ms INTEGER,
    PRIMARY KEY (algorithm_version, quote_ordinal, minute_utc)
);
CREATE TABLE trade_values (
    source_kind INTEGER, core_uid INTEGER, row_id INTEGER, algorithm_version INTEGER, closedate INTEGER,
    quote_ordinal INTEGER, profit_quote REAL, spent_quote REAL, rate_minute_utc INTEGER, rate_usdt REAL,
    profit_usdt REAL, spent_usdt REAL, valued_at_ms INTEGER,
    PRIMARY KEY (source_kind, core_uid, row_id)
);
