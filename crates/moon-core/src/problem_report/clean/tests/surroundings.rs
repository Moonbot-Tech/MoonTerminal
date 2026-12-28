//! Cross field syntax with value boundaries and dictionary collisions in each export mode.

use super::*;

/// A missing log record must not count as a successful redaction by a named rule.
fn twice(cleaner: &mut Cleaner, input: &str, mode: Option<Source>) -> String {
    if let Some(source) = mode {
        let clean = cleaner.log(&format!("{input}\n"), source);
        assert_eq!(clean.dropped, 0, "{input:?}");
        assert_eq!(cleaner.log(&clean.text, source), clean, "{input:?}");
        clean.text.strip_suffix('\n').unwrap().to_owned()
    } else {
        let clean = cleaner.words(input);
        assert_eq!(cleaner.words(&clean), clean, "{input:?}");
        clean
    }
}

/// A header-like final word or a numeric prefix must never split a private value.
#[test]
fn private_fields() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for field in [
        "account", "name", "group", "core", "strategy", "preset", "host", "folder", "chat_id",
        "amount", "password",
    ] {
        for value in [
            "XALPHA",
            "XALPHA YDELTA",
            "XALPHA-YDELTA",
            "XALPHA.YDELTA",
            "731-XALPHA",
            "731 XALPHA",
            "Иван Петров",
            "XALPHA'YDELTA",
        ] {
            for body in [
                format!("{field}={value}"),
                format!("{field}: {value}"),
                format!("{field}='{value}'"),
                format!("State {{ {field}: {value:?} }}"),
                format!(r#"{{"{field}":"{value}"}}"#),
                format!(r#"{{"{field}":"XROOT\\{value}\\XLEAF"}}"#),
            ] {
                for tail in ["", ": error", ", next=1", ")", ".", "\"", "\nnext"] {
                    let input = format!("{body}{tail}");
                    for mode in [None, Some(Source::Own), Some(Source::Core)] {
                        let result = twice(&mut cleaner, &input, mode);
                        for part in value.split([' ', '-', '.', '\'']).chain(["XROOT", "XLEAF"]) {
                            assert!(!result.contains(part), "{input:?} -> {result:?}");
                        }
                    }
                }
            }
        }
    }
}

/// Compare complete records so a rule that also eats the error cannot pass.
#[test]
fn private_shapes_and_diagnostics() {
    let mut known = values();
    known.strategies.push((1, 9, "UNIT_01".into()));
    let mut cleaner = Cleaner::new(known).unwrap();
    let mut failures = Vec::new();
    for (input, expected) in [
        ("account=Main Desk: denied", "account=<имя>"),
        ("group=MY DESK: moved", "group=группа"),
        ("core=12-MAIN: lost", "core=Ядро ?"),
        ("name: Иван Петров: ошибка", "name: <имя>"),
        ("account=Main Desk, code: 5", "account=<имя> code: 5"),
        ("login=Name; status: 429", "login=<имя> status: 429"),
        ("login=\"Name\" code: 5", "login=<имя> code: 5"),
        (r"C:\\Users\\A.Smith Jr\\file.log ok", "<путь> ok"),
        (r#""D:\\UNIT 7.73 NIGHT\\UNIT.exe""#, "\"<путь>\""),
        ("C:/Users/A.Smith Jr", "<путь>"),
        ("C:/Users/A.Beta Jr", "<путь>"),
        (
            "C:/x/a.txt: os error 5 at crates/a/mod.rs:3",
            "<путь>: os error 5 at crates/a/mod.rs:3",
        ),
        ("C:/x/a.txt, D:/two/x.log; failed", "<путь>, <путь>; failed"),
        ("ivan@my-box: Permission denied", "<id>: Permission denied"),
        ("ivan@mybox", "<id>"),
        ("ivan@10.0.0.7:22 refused", "<id> refused"),
        ("ivan@<addr> refused", "<id> refused"),
        ("ivan@[2001:db8::1]:22 refused", "<id> refused"),
        ("vps.ivan.host: timeout", "<адрес>: timeout"),
        ("vps.ivan.name: timeout", "<адрес>: timeout"),
        (
            "my-box:3000: connection refused",
            "<адрес>: connection refused",
        ),
        ("connect my-box:3000.", "connect <адрес>."),
        ("folder: Ivan Petrov", "folder: <путь>"),
        ("core=CORE_A lost connection", "core=Ядро 1 lost connection"),
        (
            "core=CORE_A lost login: YDELTA",
            "core=Ядро 1 lost login: <имя>",
        ),
        ("strategy=UNIT_01 failed", "strategy=Стратегия 9 failed"),
        ("strategy=UNIT_01 YDELTA: failed", "strategy=Стратегия 9"),
        ("core=Ядро 1 Петров lost", "core=Ядро ?"),
        (
            "login=Name\ncontinuation login: YDELTA",
            "login=<имя>\ncontinuation login: <имя>",
        ),
        (
            "пароль: don't know\nnext\nmore",
            "пароль: <ключ>\nnext\nmore",
        ),
        ("session: can't open\nnext", "session: <ключ>\nnext"),
        ("strategy=none failed", "strategy=none failed"),
    ] {
        for mode in [None, Some(Source::Core), Some(Source::Own)] {
            let actual = twice(&mut cleaner, input, mode);
            if actual != expected {
                failures.push(format!("{input:?} -> {actual:?}, expected {expected:?}"));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Only the terminal can vouch for a numeric id followed directly by prose.
#[test]
fn numbers_in_names() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for mode in [None, Some(Source::Core)] {
        for (input, expected) in [
            ("strategy=5 MIN PUMP failed", "strategy=стратегия ?"),
            ("core=5 MIN PUMP failed", "core=Ядро ?"),
            ("core=Ядро 1 Петров lost", "core=Ядро ?"),
            ("strategy=5 next=1", "strategy=стратегия 5 next=1"),
        ] {
            assert_eq!(twice(&mut cleaner, input, mode), expected, "{input}");
        }
    }
    assert_eq!(
        twice(&mut cleaner, "core=3 lost connection", Some(Source::Own)),
        "core=Ядро 3 lost connection"
    );
}

/// A padded key can appear before another run or a footer without a separating space.
#[test]
fn key_before_equals() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for token in ["QWxhZGRpbjpvcGVuIHNlc2FtZQ+/ab12", "Xalpha123Ydelta456"] {
        for tail in [
            "==-----END PRIVATE KEY-----",
            "=next",
            "=OtherKey123456789xyz",
        ] {
            let input = format!("{token}{tail}");
            let clean = cleaner.words(&input);
            assert!(
                !clean.contains(token) && !clean.contains("OtherKey"),
                "{clean}"
            );
            assert_eq!(cleaner.words(&clean), clean);
            for source in [Source::Core, Source::Own] {
                let log = cleaner.log(&format!("{input}\n"), source);
                assert!(
                    !log.text.contains(token) && !log.text.contains("OtherKey"),
                    "{log:?}"
                );
            }
        }
    }
}

/// Ordinary log words with a different case and every module segment remain diagnostic.
#[test]
fn trading_facts() {
    let facts = [
        "side=long",
        "side=short",
        "buy order",
        "sell stop",
        "live",
        "status:429",
        "error:5",
        "line:245:13",
        "moon_core::feed::live",
        "live::order::Long",
        "48190@3",
        "SOLUSDT@37.2",
        "USDT 5m candle",
        "Srv: insufficient balance",
    ];
    let mut failures = Vec::new();
    for name in [
        "Long", "Short", "BUY", "SELL", "STOP", "ORDER", "LIVE", "Status", "Error", "Line",
    ] {
        let mut cleaner = Cleaner::new(KnownValues {
            strategies: vec![(1, 9, name.into())],
            ..Default::default()
        })
        .unwrap();
        for input in facts {
            for mode in [None, Some(Source::Own), Some(Source::Core)] {
                let actual = twice(&mut cleaner, input, mode);
                if actual != input {
                    failures.push(format!("{name}: {input} -> {actual}"));
                    break;
                }
            }
        }
        assert_eq!(cleaner.words(name), "Стратегия 9");
        assert_eq!(
            cleaner.words(&format!("strategy={}", name.to_lowercase())),
            "strategy=Стратегия 9"
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
