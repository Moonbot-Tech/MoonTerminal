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
    Sum,
}

/// Field names are split into lower-case components before looking up their class.
pub(super) fn kind(part: &str) -> Option<Kind> {
    Some(match part {
        "key" | "token" | "secret" | "password" | "passwd" | "pass" | "pwd" | "auth"
        | "authorization" | "bearer" | "seed" | "cookie" | "пароль" | "ключ" | "токен"
        | "секрет" => Kind::Key,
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
        "size" | "qty" | "amount" | "usd" | "usdt" | "balance" | "equity" | "pnl" | "profit"
        | "margin" | "notional" | "размер" | "баланс" | "сумма" | "прибыль" | "объём" => {
            Kind::Sum
        }
        _ => return None,
    })
}

pub(super) const SUFFIXES: &[&str] = &[
    "id", "name", "label", "title", "value", "total", "base", "str",
];
