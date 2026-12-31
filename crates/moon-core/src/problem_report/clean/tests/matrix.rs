//! Cross the value grammars with the writers and verify the surviving facts independently.

use super::*;

/// Independent input inventory, including inflections and abbreviated market diagnostics.
const PRIVATE: &str = "key token secret password passwd pass pwd auth authorization bearer seed cookie пароль ключ токен секрет apikey apisecret passphrase mnemonic credential credentials privatekey signature sign jwt session пасс пассворд пароля паролем паролю пароли паролей ключа ключом ключу ключи ключей секрета секретом секреты секретов токена токеном токены токенов core server srv ядро сервер strat strategy стратегия group workspace группа preset пресет name login account acc email имя логин аккаунт host hostname ip addr address endpoint url адрес хост path dir folder file путь папка файл chat user username usr чат";
const MONEY: &str = "size qty amount usd usdt balance equity pnl profit margin notional total value tp размер баланс сумма прибыль объём tp_b tp_l tp_s";
const FACTS: &str = "BTC<Short> price=46.91 +3.7% 47ms order 48190 not found";
const NAMES: &[&str] = &[
    "VX QZ",
    "VX<82 QZ",
    "VX< 82 QZ",
    "VX>82 QZ",
    "VX>) QZ",
    "VX, QZ",
    "VX\" QZ",
    "[VX] QZ",
    "VX::QZ",
    "VX% QZ",
    "82 VX",
    "82_63_75",
    "VX ЖЩ",
    "SOL",
    "OPEN",
    "8263",
];

/// Mode zero allows unambiguous lowercase catalogue tickers in trader prose.
fn export(cleaner: &mut Cleaner, text: &str, mode: usize) -> String {
    match mode {
        0 => cleaner.words(text),
        1 => cleaner.quote(text),
        _ => {
            let source = if mode == 2 { Source::Own } else { Source::Core };
            let mut log = cleaner.log(&format!("{text}\n"), source);
            assert_eq!(log.dropped, 0, "{text:?}");
            assert_eq!(log.text.pop(), Some('\n'));
            log.text
        }
    }
}

/// Check fragments as short as two letters or digits without counting the public surroundings.
fn verify(cleaner: &mut Cleaner, body: &str, private: &str, mode: usize, suffix: &str) {
    let input = format!("{FACTS}\n{body}{suffix}");
    let result = export(cleaner, &input, mode);
    assert_eq!(export(cleaner, &result, mode), result, "{input:?}");
    let rest = result
        .strip_prefix(FACTS)
        .unwrap_or_else(|| panic!("{input:?} -> {result:?}"));
    for token in private.split(|c: char| !c.is_alphanumeric()) {
        for pair in token.chars().collect::<Vec<_>>().windows(2) {
            let fragment = pair.iter().collect::<String>();
            assert!(!rest.contains(&fragment), "{input:?} -> {result:?}");
        }
    }
    assert!(!rest.ends_with("=QZ"), "{input:?} -> {result:?}");
    for fact in ["price=46.91", "3.7%", "failed", " > 9", "code=401"] {
        if suffix.contains(fact) {
            let result_pct = fact == "3.7%"
                && ["pnl=", "profit=", "прибыль="]
                    .iter()
                    .any(|key| body.starts_with(key));
            assert!(
                rest.contains(if result_pct { "<процент>" } else { fact }),
                "{input:?} -> {result:?}"
            );
        }
    }
}

/// Rotate line wrapping and writers across the full name, heading and suffix product.
fn identities() {
    for configured in [true, false] {
        let mut known = values();
        known.coins.push("BTC".into());
        if configured {
            known.strategies = NAMES
                .iter()
                .enumerate()
                .map(|(i, name)| (1, i as u64 + 1, (*name).into()))
                .collect();
        }
        let mut cleaner = Cleaner::new(known).unwrap();
        for (index, &name) in NAMES.iter().enumerate() {
            for (place, heading) in PRIVATE
                .split_whitespace()
                .chain(["strategy <", "Kind: <", "strat 7 «", "other::", ""])
                .enumerate()
            {
                let prose = matches!(heading, "" | "other::");
                // Closed exceptions in free prose: no inventory for a deleted value,
                // or an ambiguous bare coin / number. Numeric ids are also public in id slots.
                let public = prose && (!configured || matches!(name, "SOL" | "8263"))
                    || name == "8263"
                        && matches!(
                            heading,
                            "core"
                                | "server"
                                | "srv"
                                | "ядро"
                                | "сервер"
                                | "strat"
                                | "strategy"
                                | "стратегия"
                        );
                let private = if public { "" } else { name };
                for (n, suffix) in [
                    "",
                    " code=401 failed",
                    " price=46.91",
                    " price=46.91 > 9",
                    " rate=3.7%",
                    " login=QZ",
                ]
                .iter()
                .enumerate()
                {
                    let rotation = index + place + n;
                    let value = name.replace(' ', ["\n  ", "\t", "  "][rotation % 3]);
                    let body = match heading {
                        "strategy <" | "Kind: <" => format!("({heading}{value}>)"),
                        "strat 7 «" => format!("{heading}{value}»"),
                        "" | "other::" => format!("{heading}{value}"),
                        _ => format!("{heading}={value}"),
                    };
                    let mode = rotation % 4;
                    verify(&mut cleaner, &body, private, mode, suffix);
                }
            }
        }
    }
}

/// A range is private under a heading, or when its last endpoint has a recognized unit.
fn amounts() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (i, key) in MONEY.split_whitespace().chain([""]).enumerate() {
        let heading = if key.is_empty() {
            String::new()
        } else {
            format!("{key}=")
        };
        for (j, number) in ["82 635.75", "-826.75", "+826e-5", "826k"]
            .iter()
            .enumerate()
        {
            for (k, unit) in ["", " SOL", " USD", " sol"].iter().enumerate() {
                for (r, range) in ["", "->753", "/753", "..753", "→753", "-753", "–753"]
                    .iter()
                    .enumerate()
                {
                    for before in [true, false] {
                        let mode = (i + j + k + r + usize::from(before)) % 4;
                        // Without a heading, a bare number or a non-unit in a quote is public.
                        let public =
                            key.is_empty() && (unit.is_empty() || *unit == " sol" && mode != 0);
                        let percent = if before { "+3.7% " } else { "" };
                        let after = if before {
                            " code=401"
                        } else {
                            " 3.7% code=401"
                        };
                        let body = format!("{heading}{percent}{number}{range}{unit}");
                        let private = if public { "" } else { "82 63 75 53 26" };
                        verify(&mut cleaner, &body, private, mode, after);
                        let result = export(&mut cleaner, &body, mode);
                        let hidden = matches!(key, "pnl" | "profit" | "прибыль");
                        assert_eq!(
                            result.contains("3.7%"),
                            before && !hidden,
                            "{body:?} -> {result:?}"
                        );
                        assert_eq!(
                            result.contains("<процент>"),
                            before && hidden,
                            "{body:?} -> {result:?}"
                        );
                        assert_eq!(result.contains(number), public, "{body:?} -> {result:?}");
                    }
                }
            }
        }
    }
}

/// Exercise both sides of conversions across every writer and listed case variant.
fn conversions() {
    let mut known = values();
    known.coins.extend(["kPEPE", "1kBONK"].map(String::from));
    let mut cleaner = Cleaner::new(known).unwrap();
    for mode in 0..4 {
        for unit in ["SOL", "kPEPE", "1kBONK", "Usdt", "Sol"] {
            let public = mode != 0 && unit == "Sol";
            let left = format!("826 {unit}");
            for suffix in ["", "=753 USDT"] {
                let input = format!("{left}{suffix}");
                let first = if public {
                    left.as_str()
                } else {
                    "<сумма>"
                };
                let last = if suffix.is_empty() {
                    ""
                } else {
                    "=<сумма>"
                };
                let result = export(&mut cleaner, &input, mode);
                assert_eq!(result, format!("{first}{last}"), "{input}");
                assert_eq!(export(&mut cleaner, &result, mode), result);
            }
        }
    }
}

/// A wrapped key owns every block on its line, even after a padded or quoted block.
#[test]
fn private_key_blocks_never_escape() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for heading in ["api_key: ", "password=", "token: "] {
        for first in ["Zm9v", "\"Zm9v\"", "Zm8=", "Wg=="] {
            for gap in [" ", "\t", "  "] {
                for tail in ["YmFyYmE=", "Yg==", "YmE= Qw==", "YmE= XALPHA YDELTA"] {
                    let input = format!("{heading}{first}{gap}{tail}\nok");
                    for mode in 0..4 {
                        assert_eq!(
                            export(&mut cleaner, &input, mode),
                            format!("{heading}<ключ>\nok"),
                            "{input:?}"
                        );
                    }
                }
            }
        }
    }
}

/// All punctuation classes after '=' belong to the key, even next to a real assignment.
#[test]
fn padded_blocks_before_diagnostics() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for sep in ['=', '＝'] {
        for punctuation in ".,!?)];:'\"»。…—¡¿_+/$#= ".chars() {
            for first in ["Zm9v", "\"Zm9v\"", "\"Zm9v\")"] {
                let input = format!("api_key: {first} YmFyYmE{sep}{punctuation} code=401");
                for mode in 0..4 {
                    assert_eq!(
                        export(&mut cleaner, &input, mode),
                        "api_key: <ключ> code=401",
                        "{input:?}"
                    );
                }
            }
        }
    }
}

/// Cross every amount spelling and boundary, rotating the writer without rebuilding a dictionary.
#[test]
fn amounts_at_unit_boundaries() {
    let mut cleaner = Cleaner::new(KnownValues {
        panel_labels: ["EUR", "USD Wallet", "Wallet GBP", "EUR250Private"]
            .map(String::from)
            .into(),
        ..values()
    })
    .unwrap();
    assert_eq!(cleaner.words("EUR250Private"), "<имя>");
    let mut mode = 0;
    for number in [
        "250",
        "250.75",
        "12 480",
        "12\u{a0}480",
        "12\u{202f}480",
        "12\u{2009}480",
        "12,480.75",
        "12.480,75",
        "-250",
        "+250",
        "−250",
        "250k",
    ] {
        for unit in [
            "usdt",
            "USDT",
            "Usdc",
            "$",
            "EUR",
            "USD Wallet",
            "Wallet GBP",
        ] {
            for gap in ["", " ", "\u{a0}", "\u{202f}", "\u{2009}"] {
                for amount in [
                    format!("{unit}{gap}{number}"),
                    format!("{number}{gap}{unit}"),
                ] {
                    for input in [
                        format!("{amount} paid"),
                        format!("paid {amount}"),
                        format!("paid,{amount}"),
                        format!("[{amount}]"),
                        format!("{amount},{amount},{amount}"),
                    ] {
                        let output = export(&mut cleaner, &input, mode);
                        assert!(
                            !output.contains(char::is_numeric),
                            "{input:?} -> {output:?}"
                        );
                        assert!(!output.contains("Wallet"), "{input:?} -> {output:?}");
                        mode = (mode + 1) % 4;
                    }
                }
            }
        }
    }
    for fact in [
        "price=46.91",
        "SOL 148.2",
        "USDT 1.25%",
        "USDT 5m candles",
        "count=250",
        "order 48190",
        "11:22:16.418",
        "v0.24.1",
        "3.5%",
        "47ms",
    ] {
        for mode in 0..4 {
            for input in [
                fact.to_owned(),
                format!("[{fact}]"),
                format!("ok,{fact}"),
                format!("{fact} failed"),
            ] {
                assert_eq!(export(&mut cleaner, &input, mode), input);
            }
        }
    }
}

/// A changed delimiter or writer must not expose fragments, consume evidence or change a repeat export.
#[test]
fn export_properties() {
    identities();
    amounts();
    conversions();
}
