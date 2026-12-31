//! Cross field syntax with value boundaries and dictionary collisions in each export mode.

use super::*;

/// A complete exchange record must survive both collection and the cached draft check.
#[test]
fn order_report_collector_rows() {
    use crate::problem_report::{compose::clean_record, logs};

    let mut cleaner = Cleaner::new(values()).unwrap();
    let id = "AbcDefGhIjk1LmNoPq2Rs3";
    for (line, expected) in [
        (
            "XALPHA: [5] (179) USDT-XALPHA CancelReplace order: 5000.0000 USDT-XALPHA rate: 0.02233 ID: 34415973794 cID: ",
            "XALPHA: [5] (179) USDT-XALPHA CancelReplace order: <сумма> USDT-XALPHA rate: 0.02233 ID: 34415973794 cID: <ордер 1>",
        ),
        (
            "XALPHA: [1] (1581) XALPHA Buy order: 5000.5 XALPHA rate: 0.02095 ID: 1522470063393751040 cID: ",
            "XALPHA: [1] (1581) XALPHA Buy order: <сумма> XALPHA rate: 0.02095 ID: 1522470063393751040 cID: <ордер 1>",
        ),
        (
            "*** SELL order DONE ! *** Quantity: 5000.0000 Avg.Price: 0.022330 Sum: 111.50 Delta: 1.50 wsQ:5000.0000 wsBTC: 111.50 rQ: 0.00000000 cID: ",
            "*** SELL order DONE ! *** Quantity: <сумма> Avg.Price: 0.022330 Sum: <сумма> Delta: 1.50 wsQ:<сумма> wsBTC: <сумма> rQ: 0.00000000 cID: <ордер 1>",
        ),
    ] {
        let row =
            clean_record(&mut cleaner, logs::Source::Core(2), &format!("{line}{id}")).unwrap();
        assert_eq!(row, expected);
        assert_eq!(
            cleaner.recheck_record(&row, Source::CoreUid(2)).as_deref(),
            Some(expected)
        );
    }
}

/// A dot in an API verb or an average price is not sufficient evidence for a host.
#[test]
fn order_report_diagnostic_hosts() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for method in ["order.place", "order.modify", "order.create", "order.amend"] {
        for line in [
            format!("Prepare WS_API {method}"),
            format!("<WS_API/{method}> Timing: 42 ms"),
            format!(r#"{{\\\"op\\\":\\\"{method}\\\"}}"#),
            format!(r#"{{"op":"{method}","price":"0.593"}}"#),
            format!("{method}: Orders_17"),
            format!("{method}: wsAPI ws"),
        ] {
            assert_eq!(twice(&mut cleaner, &line, Some(Source::Core)), line);
        }
    }
    for line in [
        "Avg.Price: 0.022330",
        "Avg.Price:0.022330",
        r#"{"Avg.Price":"0.022330"}"#,
        "TimeSync api.binance.com Offset 7ms",
        "api.bybit.com: Orders_2",
        "fapi.binance.com: wsAPI ws",
    ] {
        assert_eq!(twice(&mut cleaner, line, Some(Source::Core)), line);
    }
    for host in [
        "private.example.net",
        "private.lan",
        "192.0.2.17:8543",
        "server-a:8543",
        "order.place:8543",
        "Avg.Price:8543",
        "rate:8543",
        "hvol:8543",
        "VolK:8543",
        "order.place/private",
        "wss://order.amend",
        "private.api.bybit.com",
        "api.bybit.com:8543",
        "order.create.example.org",
    ] {
        for line in [
            format!("Prepare WS_API {host}"),
            format!(r#"{{"op":"{host}"}}"#),
            format!("TimeSync {host} Offset"),
            format!("{host}: Orders_1"),
            format!("{host}: wsAPI ws"),
        ] {
            let result = cleaner.log(&format!("{line}\n"), Source::Core);
            assert!(result.text.contains("<адрес>"), "{line} -> {}", result.text);
            assert!(!result.text.contains("8543"), "{}", result.text);
        }
    }
}

/// A pending wire id must not consume the number of a strategy with the same spelling.
#[test]
fn core_worker_ids_keep_only_technical_values() {
    let line = "NewOrder worker created: Market=FIGHT CorrelationTag=<0> WorkerTag=<123> OrderID=<not assigned>";
    let mut cleaner = Cleaner::new(values()).unwrap();
    assert_eq!(twice(&mut cleaner, line, Some(Source::Core)), line);

    let mut names = values();
    names.strategies = vec![(1, 7, "not assigned".into()), (1, 8, "UNIT_01".into())];
    let mut cleaner = Cleaner::new(names).unwrap();
    let source = Some(Source::CoreUid(1));
    assert_eq!(twice(&mut cleaner, line, source), line);
    for field in ["OrderID", "CorrelationTag", "WorkerTag"] {
        for value in ["not assigned", "123"] {
            let input = format!("{field}=<{value}>");
            assert_eq!(twice(&mut cleaner, &input, source), input);
        }
        for value in ["Night Fox", " Night Fox", "not assigned extra", "SOL"] {
            let input = format!("{field}=<{value}>");
            assert_eq!(
                twice(&mut cleaner, &input, source),
                format!("{field}=<стратегия ?>")
            );
        }
    }
    assert_eq!(
        twice(&mut cleaner, "OrderID=<UNIT_01>", source),
        "OrderID=<Стратегия 1>"
    );
    assert_eq!(
        twice(&mut cleaner, "(strategy <not assigned>)", source),
        "(strategy <Стратегия 2>)"
    );
    assert_eq!(
        twice(&mut cleaner, "OtherOrderID=<not assigned>", source),
        "OtherOrderID=<Стратегия 2>"
    );
}

/// Deleted strategies no longer appear in the inventory when a report reads yesterday's file.
#[test]
fn strategy_angles() {
    let mut known = values();
    known.strategies.push((1, 7, "UNIT_01".into()));
    let mut cleaner = Cleaner::new(known).unwrap();
    for line in [
        "Task 678 started; USDT-SOL (strategy <Night Fox>) UseAsk: 1.2345  BUY 1.2 (signal price -2%)",
        "Strategy (strategy <Night Fox>) Second stop applied. Level: 0.99800000 …",
        "… Autodetected [ DropsDetection: <Night Fox> USDT-SOL … ] (strategy <Night Fox>)",
        "FALSE BV/SV: 1.2 is less then strategy <Night Fox> filter (1.1)",
        "Strategy (strategy <Night Fox>) Second stop applied. Level: 0.99800000 (SecondStopLoss=-0.2000) LastAsk: 1.0100 BuyPrice:1.0000",
        "Strategy (strategy <Night Fox>) StopLoss3 applied. Level: 1.0050",
        "Strategy (strategy <Night Fox>) StopAboveLiq Level changed: 1.0300",
        "10:00:01  COIN_A: [7] (345) StopLoss AutoActivated on price drop: BID = 0.9900 ASK: 0.9910 BidEMA: 0.9920 LastPrice = 0.9905 BuyPrice = 1.0000 (strategy <Night Fox>); StopLoss fixed: 0.9950 AllowedDrop: BUY -1% spread: 1%",
        "10:00:02  COIN_A: [8] (345) Using (strategy <Night Fox>) SELL price: 2% = 1.0200",
    ] {
        for source in [Source::Core, Source::Own] {
            assert_eq!(
                twice(&mut cleaner, line, Some(source)),
                line.replace("Night Fox", "стратегия ?")
            );
        }
    }
    for (input, expected) in [
        (
            "<Night Fox> <UNIT_01> <SOLUSDT> <42> <имя>",
            "<стратегия ?> <Стратегия 1> <SOLUSDT> <42> <имя>",
        ),
        ("<temp> <USDT-SOL> <1.25>", "<temp> <USDT-SOL> <1.25>"),
        ("lost <Night Fox\nnext", "lost <стратегия ?\nnext"),
    ] {
        assert_eq!(twice(&mut cleaner, input, Some(Source::Core)), expected);
    }
    assert_eq!(
        twice(&mut cleaner, "Vec<Result>", Some(Source::Own)),
        "Vec<Result>"
    );
}

/// Money under diagnostic field names must disappear even without a currency suffix.
#[test]
fn financial_diagnostics() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (input, expected) in [
        (
            "[assets_diag]   wallet-spot currency=USDT total=12480.5 amount=12480.5 value=12480.50",
            "[assets_diag]   wallet-spot currency=USDT total=<сумма> amount=<сумма> value=<сумма>",
        ),
        (
            "[assets_diag]   market=SOLUSDT coin=SOL pos_size=8 qty=8 qty_full=83.1 value=12480.50 …",
            "[assets_diag]   market=SOLUSDT coin=SOL pos_size=<сумма> qty=<сумма> qty_full=<сумма> value=<сумма> …",
        ),
        (
            "[market_diag] figures core=2 market=SOLUSDT tp_b=812.4 tp_l=0 tp_s=812.4 total=812.4 …",
            "[market_diag] figures core=Ядро 2 market=SOLUSDT tp_b=<сумма> tp_l=<сумма> tp_s=<сумма> total=<сумма> …",
        ),
        ("key_value=123 full=on", "key_value=<ключ> full=on"),
        (
            "size=2 remaining_size=1 min_lot_usd=5 price=10",
            "size=<сумма> remaining_size=<сумма> min_lot_usd=<сумма> price=10",
        ),
    ] {
        assert_eq!(twice(&mut cleaner, input, Some(Source::Own)), expected);
    }
}

/// An amount or an absent strategy must not turn a failed operation into an apparent success.
#[test]
fn failures_keep_the_reason() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (input, expected) in [
        (
            "core 2 «CORE_B» transfer qty=250 USDT Spot->Futures failed: insufficient balance",
            "Ядро 2 transfer qty=<сумма> Spot->Futures failed: insufficient balance",
        ),
        (
            "core 2 «CORE_B» place order SOLUSDT … size=0.5 not sent: the core does not trade this market",
            "Ядро 2 place order SOLUSDT … size=<сумма> not sent: the core does not trade this market",
        ),
        (
            "core 2 «CORE_B» place pending order SOLUSDT … size=0.5 manual failed: command channel closed",
            "Ядро 2 place pending order SOLUSDT … size=<сумма> manual failed: command channel closed",
        ),
        (
            "manual order refused: core=2 market=SOLUSDT usd=4.00 is below this market's minimum order value $5.00 (Coins, wire size=0.02666667)",
            "manual order refused: core=Ядро 2 market=SOLUSDT usd=<сумма> is below this market's minimum order value <сумма> (Coins, wire size=<сумма>)",
        ),
        (
            "ignore strat sell price failed: core 2 «CORE_B»: command channel closed",
            "ignore strat sell price failed: Ядро 2: command channel closed",
        ),
        (
            "ignore strat sell price: core 2 «CORE_B» has not reported its configuration",
            "ignore strat sell price: Ядро 2 has not reported its configuration",
        ),
        (
            "qty=-12 480.5 SOL refused: login=XALPHA",
            "qty=<сумма> refused: login=<имя>",
        ),
        ("qty=+2k USDT rejected", "qty=<сумма> rejected"),
        ("amount=731 XALPHA denied", "amount=<сумма> denied"),
        (
            "amount=1.5e-5 failed: retry",
            "amount=<сумма> failed: retry",
        ),
    ] {
        assert_eq!(
            twice(&mut cleaner, input, Some(Source::Own)),
            expected,
            "{input}"
        );
    }
}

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

/// A header spelling or a plausible prefix must never expose any word of a longer name.
#[test]
fn private_fields() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for field in [
        "account",
        "name",
        "group",
        "core",
        "strategy",
        "preset",
        "host",
        "folder",
        "chat_id",
        "amount",
        "password",
        "core.name",
        "user.login",
        "settings.host",
        "cfg.password",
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
            "CORE_A Long NIGHT",
            "CORE_A failed XALPHA",
            "CORE_A YDELTA",
            "XROOT.XALPHA, YDELTA",
        ] {
            for body in [
                format!("{field}={value}"),
                format!("{field}: {value}"),
                format!("{field}='{value}'"),
                format!("State {{ {field}: {value:?} }}"),
                format!(r#"{{"{field}":"{value}"}}"#),
                format!(r#"{{"{field}":"XROOT\\{value}\\XLEAF"}}"#),
                format!(r#"{{\"{field}\":\"{value}\"}}"#),
                format!(r#"{{\\\"{field}\\\":\\\"{value}\\\"}}"#),
                format!(r#"map["{field}"] = "{value}""#),
                format!("{field}\x1b[0m={value}"),
                format!("{field}：{value}"),
                format!("{field}＝{value}"),
                format!("{field}=[{value}]"),
            ] {
                for tail in ["", ": error", ", next=1", ")", ".", "\"", "\nnext"] {
                    let input = format!("{body}{tail}");
                    for mode in [None, Some(Source::Own), Some(Source::Core)] {
                        let result = twice(&mut cleaner, &input, mode);
                        for part in value
                            .split([' ', '-', '.', '\'', ','])
                            .filter(|p| !p.is_empty())
                            .chain(["XROOT", "XLEAF"])
                        {
                            assert!(!result.contains(part), "{input:?} -> {result:?}");
                        }
                    }
                }
            }
        }
    }
}

/// Escaping, syntax highlighting or a credential wrapper must not bypass field recognition.
#[test]
fn private_wrappers() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let mut leaks = Vec::new();
    for (input, needles) in [
        (
            r#"body: "{\"password\":\"hunter2!\",\"login\":\"petrov\",\"host\":\"my-box\"}""#,
            "hunter2 petrov my-box",
        ),
        (r#"map["password"] = "hunter2x""#, "hunter2x"),
        (r#"Password("hunter2x")"#, "hunter2x"),
        ("<password>hunter2x</password>", "hunter2x"),
        ("password\x1b[0m=hunter2x", "hunter2x"),
        ("pass\x1b[1;31mword=hunter2x", "hunter2x"),
        ("пароль：hunter2x", "hunter2x"),
        (
            r#"{\"field\":\"C:\\Users\\St.Petrov, Ivan\\bot.log\"}"#,
            "Users Petrov Ivan bot.log",
        ),
        (r#"{\\\"field\\\":\\\"vps1.petrov.net\\\"}"#, "vps1 petrov"),
        (
            r#"{\"password\":\"before\\\"middle\\\"after\"}"#,
            "before middle after",
        ),
        (
            r#"password={"nested": ["XALPHA", "YDELTA"]} code=5"#,
            "XALPHA YDELTA",
        ),
    ] {
        for mode in [None, Some(Source::Own), Some(Source::Core)] {
            let result = twice(&mut cleaner, input, mode);
            if needles.split_whitespace().any(|part| result.contains(part)) {
                leaks.push(format!("{input:?} -> {result:?}"));
                break;
            }
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

/// Compare complete records so a rule that also eats the error cannot pass.
#[test]
fn private_shapes_and_diagnostics() {
    let mut known = values();
    known.strategies.push((1, 9, "UNIT_01".into()));
    known.strategies.push((1, 8, "PUMP".into()));
    known.cores.push((1, "ALPHA".into()));
    known.exchanges.push("XALPHA".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    let mut failures = Vec::new();
    for (input, expected) in [
        ("account=Main Desk: denied", "account=<имя>"),
        ("account=Main Binance: denied", "account=<имя>"),
        ("account=Main, Desk: denied", "account=<имя>"),
        ("password=hunter2==", "password=<ключ>"),
        ("password=hunter2=YDELTA", "password=<ключ>"),
        ("password=before next=1", "password=<ключ> next=1"),
        ("size=2 core 1 «TEST» ok", "size=<сумма> Ядро 1 ok"),
        (
            "size=2 core 1 «TEST» login: XALPHA",
            "size=<сумма> Ядро 1 login: <имя>",
        ),
        ("login=CORE_A, code: 5", "login=Ядро 1, code: 5"),
        ("strategy=5 failed XALPHA", "strategy=стратегия ?"),
        ("core=CORE_A failed code 503", "core=Ядро 1 failed code 503"),
        ("core=CORE_A lost not found", "core=Ядро 1 lost not found"),
        ("core=CORE_A lost error 5 NIGHT", "core=Ядро ?"),
        ("core.name: OLDNAME stopped", "<адрес>: <имя>"),
        ("user.login: petrov failed", "<адрес>: <имя>"),
        ("settings.host: my-box", "<адрес>: <адрес>"),
        ("settings.host=my-box", "settings.host=<адрес>"),
        ("vps1.petrov.net=timeout", "<адрес>=timeout"),
        ("petrov.net = refused", "<адрес> = refused"),
        ("C:/Users/St.Petrov, Ivan/bot.log", "<путь>"),
        ("C:/Users/J.O'Brien", "<путь>"),
        (r#""D:\\Moonbot 7.73 NIGHT\\MoonBot.exe""#, "\"<путь>\""),
        ("strategy=PUMP failed", "strategy=Стратегия 1 failed"),
        ("strategy=PUMP Long NIGHT failed", "strategy=стратегия ?"),
        ("strategy=PUMP NIGHT failed", "strategy=стратегия ?"),
        ("core=ALPHA lost connection", "core=Ядро 1 lost connection"),
        (
            "core=CORE_A failed os error 5",
            "core=Ядро 1 failed os error 5",
        ),
        ("core=CORE_A failed 5", "core=Ядро ?"),
        ("strategy=none failed XALPHA", "strategy=стратегия ?"),
        ("login=<имя> lost XALPHA", "login=<имя>"),
        ("core=3 timeout, code: 5", "core=Ядро 3 timeout, code: 5"),
        ("core=3 отказ", "core=Ядро 3 отказ"),
        ("core=3 lost connection", "core=Ядро 3 lost connection"),
        ("ivan@3", "<id>"),
        ("ivan@37.2", "<id>"),
        ("ivan@aggTrade.net", "<id>"),
        ("ivan@Binance.local", "<id>"),
        ("ivanUSDT@my-box", "<id>"),
        ("sol_usdt@book", "sol_usdt@book"),
        ("UNIT_01X@XALPHA", "<id>"),
        ("SOL@XALPHA", "SOL@XALPHA"),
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
        ("vps.ivan.host: timeout", "<адрес>: <адрес>"),
        ("vps.ivan.name: timeout", "<адрес>: <имя>"),
        (
            "my-box:3000: connection refused",
            "<адрес>: connection refused",
        ),
        ("connect my-box:3000.", "connect <адрес>."),
        ("folder: Ivan Petrov", "folder: <путь>"),
        ("core=CORE_A lost connection", "core=Ядро 1 lost connection"),
        ("core=CORE_A lost login: YDELTA", "core=Ядро ?"),
        ("strategy=UNIT_01 failed", "strategy=Стратегия 2 failed"),
        ("strategy=UNIT_01 YDELTA: failed", "strategy=стратегия ?"),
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

/// A leading number or a trading term cannot establish an identity in any source.
#[test]
fn numbers_in_names() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for mode in [None, Some(Source::Core), Some(Source::Own)] {
        for word in [
            "long", "short", "buy", "sell", "stop", "limit", "live", "order", "take",
        ] {
            for start in ["CORE_A", "Ядро 1", "1", "true"] {
                let input = format!("core={start} {word} failed");
                assert_eq!(twice(&mut cleaner, &input, mode), "core=Ядро ?", "{input}");
            }
        }
        for (input, expected) in [
            ("strategy=5 MIN PUMP failed", "strategy=стратегия ?"),
            ("core=5 MIN PUMP failed", "core=Ядро ?"),
            ("core=Ядро 1 Петров lost", "core=Ядро ?"),
            ("strategy=5 next=1", "strategy=стратегия 1 next=1"),
        ] {
            assert_eq!(twice(&mut cleaner, input, mode), expected, "{input}");
        }
    }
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

/// Only workspace module paths protect exact names. Case-distinct log words remain diagnostic.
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
        "48190@3",
        "SOLUSDT@37.2",
        "subscribe btcusdt@aggTrade failed",
        "SOLUSDT@Binance",
        "CORE_A::error",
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
        assert_eq!(cleaner.words(name), "Стратегия 1");
        let expected = if name == "Long" {
            "live::order::Стратегия 1"
        } else {
            "live::order::Long"
        };
        for mode in [None, Some(Source::Own), Some(Source::Core)] {
            assert_eq!(twice(&mut cleaner, "live::order::Long", mode), expected);
        }
        assert_eq!(
            cleaner.words(&format!("strategy={}", name.to_lowercase())),
            "strategy=Стратегия 1"
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
