//! Field vocabulary shared by the credential and ordinary value passes.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Key,
    Core,
    Strategy,
    Group,
    Preset,
    Name,
    Address,
    Path,
    Id,
    ClientOrder,
    Sum,
    OrderSize,
    Remainder,
    Volume,
    MarketVolume,
}

/// Field names are split into lower-case components before looking up their class.
pub(super) fn kind(part: &str) -> Option<Kind> {
    Some(match part {
        "key" | "token" | "secret" | "password" | "passwd" | "pass" | "pwd" | "auth"
        | "authorization" | "bearer" | "seed" | "cookie" | "пароль" | "ключ" | "токен"
        | "секрет" | "apikey" | "apisecret" | "passphrase" | "mnemonic" | "credential"
        | "credentials" | "privatekey" | "signature" | "sign" | "jwt" | "session" | "пасс"
        | "пассворд" | "пароля" | "паролем" | "паролю" | "пароли" | "паролей" | "ключа"
        | "ключом" | "ключу" | "ключи" | "ключей" | "секрета" | "секретом" | "секреты"
        | "секретов" | "токена" | "токеном" | "токены" | "токенов" => {
            Kind::Key
        }
        "core" | "server" | "srv" | "ядро" | "сервер" => Kind::Core,
        "strat" | "strategy" | "стратегия" => Kind::Strategy,
        "group" | "workspace" | "группа" => Kind::Group,
        "preset" | "пресет" => Kind::Preset,
        "name" | "login" | "account" | "acc" | "email" | "имя" | "логин" | "аккаунт" => {
            Kind::Name
        }
        "host" | "hostname" | "ip" | "addr" | "address" | "endpoint" | "url" | "адрес" | "хост" => {
            Kind::Address
        }
        "path" | "dir" | "folder" | "file" | "путь" | "папка" | "файл" => Kind::Path,
        "chat" | "user" | "username" | "usr" | "чат" => Kind::Id,
        "size" | "qty" | "quantity" | "amount" | "amt" | "sum" | "commission" | "fee" | "usd"
        | "usdt" | "balance" | "equity" | "pnl" | "profit" | "margin" | "notional" | "total"
        | "value" | "tp" | "размер" | "баланс" | "сумма" | "прибыль" | "объём" => {
            Kind::Sum
        }
        _ => return None,
    })
}

/// Wire abbreviations combine a source or total with a quantity or quote currency.
/// Match complete names so interval volumes and price fields cannot inherit the rule.
pub(super) fn trade_field(name: &str) -> Option<Kind> {
    Some(match name {
        "vol" | "turnover" => Kind::Volume,
        "24vol" | "hvol" | "vol_k" | "volk" | "strike_vol" | "strikevol" => Kind::MarketVolume,
        "actual_q" | "actualq" | "ws_q" | "wsq" | "ws_btc" | "wsbtc" | "t_btc" | "tbtc"
        | "btcvol" | "btc_vol" | "total_btc" | "totalbtc" | "order_vol" | "position_vol"
        | "order_volume" | "position_volume" | "ordersize" | "orderqty" | "executedqty"
        | "positionamt" | "filledqty" | "availablebalance" | "walletbalance" | "execvalue"
        | "cumexecvalue" | "cumexecqty" | "quoteorderqty" => Kind::Sum,
        "filled" | "executed" | "leaves" | "remaining" | "free" | "locked" | "available" => {
            Kind::OrderSize
        }
        "r_q" | "rq" => Kind::Remainder,
        "buy_order" | "sell_order" | "cancel_replace_order" => Kind::OrderSize,
        _ => return None,
    })
}

pub(super) const SUFFIXES: &[&str] = &[
    "id", "name", "label", "title", "value", "total", "base", "str",
];

/// Abbreviated monetary fields in market diagnostics.
pub(super) const TURNOVER: &[&str] = &["tp_b", "tp_l", "tp_s"];

/// Common prose, durations and diagnostics which also occur in ticker inventories.
pub(super) const ORDINARY_UNITS: &[&str] = &[
    "ms", "s", "m", "h", "d", "not", "one", "in", "id", "me", "on", "for", "any", "all", "open",
    "and", "the", "out", "now", "new", "off", "low", "high", "next", "over", "per", "day", "min",
    "sec", "time", "from", "with", "left", "sent", "last", "first", "more", "near", "back", "up",
    "link", "gas",
];

/// Report aliases and sink markers that angle brackets cannot turn into strategies.
pub(super) const PLACEHOLDER: &str = r"<(?:ключ|имя|адрес|путь|id|сумма|процент|скрыто|группа|свой пресет|addr|home|temp|data|стратегия \?|Стратегия [0-9]+|ордер [0-9]+)>";

/// Only an entire client-id header can give an opaque token an order number.
pub(super) const CLIENT_ORDER_FIELDS: &[&str] = &[
    "cID",
    "clientOid",
    "clientOrderId",
    "orderLinkId",
    "newClientOrderId",
];

// The unbracketed forms are shared by the writers, resolved fields and cached log rows.
pub(super) const CORE_WORD: &str = "Ядро";
pub(super) const STRATEGY_WORD: &str = "Стратегия";
pub(super) const STRATEGY_LABEL: &str = "стратегия";
pub(super) const GROUP_ALIAS: &str = "группа";
pub(super) const PRESET_ALIAS: &str = "свой пресет";

/// Include ambiguous and report-local numbers as well as configured identities.
pub(super) fn bare_aliases() -> String {
    format!(
        r"(?:(?:{CORE_WORD}|{STRATEGY_WORD}|{STRATEGY_LABEL}) (?:\?[0-9]*|[0-9]+)|{GROUP_ALIAS}|{PRESET_ALIAS})"
    )
}

/// Only paths rooted at workspace crates have diagnostic provenance in ordinary text.
pub(super) const CRATES: &[&str] = &[
    "moonterminal",
    "moon_core",
    "moon_app",
    "moon_chart",
    "moon_ai",
    "moon_backtest",
    "moon_core_settings",
    "moon_market_record",
    "moon_remote",
    "moon_report_model",
    "moon_strategy_ops",
    "moon_tape_model",
    "moon_tg",
    "moon_station",
];

/// File suffixes that would otherwise look like top-level domains.
pub(super) const EXTENSIONS: &[&str] = &[
    "txt", "log", "dll", "exe", "toml", "png", "dmp", "rs", "sqlite", "json", "enc", "db", "yml",
    "yaml", "zip", "html",
];

/// Diagnostic counters that use the same colon separator as a port.
pub(super) const COUNTERS: &[&str] = &[
    "code", "line", "column", "col", "status", "error", "errno", "http", "pid", "tid", "order",
    "id",
];

/// Exact stream names in subscription diagnostics.
pub(super) const STREAMS: &[&str] = &[
    "aggtrade",
    "trade",
    "bookticker",
    "ticker",
    "miniticker",
    "depth",
    "markprice",
    "forceorder",
];

/// Wire operations can look exactly like domain names, including a real ".place" suffix.
pub(super) const ORDER_METHODS: &[&str] = &[
    "order.place",
    "order.modify",
    "order.create",
    "order.amend",
    "order.cancel",
    "order.status",
    "order.cancelReplace",
    "order.test",
];

/// Exchange API endpoints printed by the core. Never trust arbitrary subdomains or ports.
pub(super) const EXCHANGE_HOSTS: &[&str] = &[
    "api.binance.com",
    "fapi.binance.com",
    "dapi.binance.com",
    "ws-api.binance.com",
    "ws-fapi.binance.com",
    "stream.binance.com",
    "fstream.binance.com",
    "api.bybit.com",
    "stream.bybit.com",
    "api.bitget.com",
    "ws.bitget.com",
    "api.gateio.ws",
    "www.okx.com",
    "ws.okx.com",
];

/// The entire suffix of a resolved value must consist of errors. Trading terms can be names.
pub(super) fn error_word(word: &str) -> bool {
    matches!(
        word,
        "lost"
            | "failed"
            | "timeout"
            | "denied"
            | "refused"
            | "reset"
            | "closed"
            | "connection"
            | "connected"
            | "disconnected"
            | "stopped"
            | "not"
            | "found"
            | "unknown"
            | "error"
            | "code"
            | "os"
            | "busy"
            | "missing"
            | "unavailable"
            | "offline"
            | "rejected"
            | "ошибка"
            | "отказ"
            | "отключено"
            | "недоступно"
            | "недоступна"
            | "остановлена"
    )
}

/// A case-folded collision with a trading term or log heading alone is weak evidence of a name.
pub(super) fn diagnostic_word(word: &str) -> bool {
    COUNTERS.contains(&word)
        || error_word(word)
        || matches!(
            word,
            "long"
                | "short"
                | "buy"
                | "sell"
                | "stop"
                | "live"
                | "side"
                | "limit"
                | "market"
                | "price"
                | "position"
                | "trade"
                | "cancel"
                | "open"
                | "close"
                | "fill"
                | "filled"
                | "pending"
                | "started"
                | "restarted"
                | "sent"
                | "opened"
                | "online"
                | "запущена"
                | "info"
                | "warn"
                | "warning"
                | "debug"
                | "trace"
                | "panic"
                | "feed"
                | "candle"
                | "true"
                | "false"
                | "none"
        )
}
