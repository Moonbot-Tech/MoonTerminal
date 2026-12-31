//! Privacy and diagnostic examples shared by all three export paths.

use super::*;

/// A detector's volume can follow long descriptions, span multiple fields or
/// share its label with a private name. A subsequent order starts a new context.
#[test]
fn order_report_volume_context() {
    let mut names = values();
    names.coins.push("BTC".into());
    let mut cleaner = Cleaner::new(names.clone()).unwrap();
    let long = format!(
        "Signal XALPHA {} Vol: 12.7 USD turnover: 5234 USD",
        "detail ".repeat(40)
    );
    for input in [
        &long[..],
        "MoonStrike LastBID: 0.0201 StrikeVol: 0.351 BTC",
        "DetectTime: 12:00:00 Depth: 3.2 Vol: 1420.52$",
    ] {
        check(&mut cleaner, input, input, &[]);
    }
    check(
        &mut cleaner,
        "Signal Vol: 45 OrderCheck: turnover:8345 vol: 454",
        "Signal Vol: 45 OrderCheck: turnover:<сумма> vol: <сумма>",
        &["8345", "454"],
    );
    // The reduction cap equals the placed size when an order is reduced.
    check(
        &mut cleaner,
        "Buy order reduced: 187$ => 67$ (Vol: 67$)",
        "Buy order reduced: <сумма> => <сумма> (Vol: <сумма>)",
        &["187", "67"],
    );
    names
        .panel_labels
        .extend(["Vol", "clientOrderId"].map(str::to_owned));
    cleaner.refresh(names).unwrap();
    let row = cleaner.log(
        "Signal Vol: 1.7 USD clientOrderId: AbcDefGhIjk1LmNoPq2Rs3\n",
        Source::Core,
    );
    assert_eq!(row.dropped, 0);
    assert!(row.text.contains("1.7 USD"), "{}", row.text);
    assert!(row.text.contains("<ордер 1>"), "{}", row.text);
}

/// Debug wrappers must neither expose a balance nor send a client id to the token check.
#[test]
fn order_report_wrapped_scalars() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    check(
        &mut cleaner,
        r#"free: Some(5.5) cID: Some("AbcDefGhIjk1LmNoPq2Rs3")"#,
        r#"free: Some(<сумма>) cID: Some("<ордер 1>")"#,
        &["5.5", "AbcDef"],
    );
}

/// A numeric order field must hide the entire size without swallowing a following rate.
#[test]
fn order_report_sizes_and_rates() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (input, expected) in [
        (
            "XALPHA<Short> : [1] (2004) OrderCheck: vol: 5000.00 ActualQ: 5000.00 BTCvol: 111.50 TotalBTC: 111.50 -- vols: wsQ: 5000.00 wsBTC: 111.50 tBTC: 111.50",
            "XALPHA<Short> : [1] (2004) OrderCheck: vol: <сумма> ActualQ: <сумма> BTCvol: <сумма> TotalBTC: <сумма> -- vols: wsQ: <сумма> wsBTC: <сумма> tBTC: <сумма>",
        ),
        (
            "XALPHA<Short> : [1] (2004) *** SELL order DONE ! *** Quantity: 5000.00 Sum: 111.50 Delta: 1.50 wsQ:5000.00 wsBTC: 111.50 rQ: 0.00000000",
            "XALPHA<Short> : [1] (2004) *** SELL order DONE ! *** Quantity: <сумма> Sum: <сумма> Delta: 1.50 wsQ:<сумма> wsBTC: <сумма> rQ: 0.00000000",
        ),
        (
            "USDT-XALPHA CancelReplace order: 5000.00 USDT-XALPHA rate: 0.02233 ID: 34415973794",
            "USDT-XALPHA CancelReplace order: <сумма> USDT-XALPHA rate: 0.02233 ID: 34415973794",
        ),
        (
            "XALPHA Buy order: 5000.5 XALPHA rate: 0.02095 ID: 1522470063393751040",
            "XALPHA Buy order: <сумма> XALPHA rate: 0.02095 ID: 1522470063393751040",
        ),
        (
            "XALPHA Sell order: 5000 XALPHA rate: 0.02233 rQ: 2.50",
            "XALPHA Sell order: <сумма> XALPHA rate: 0.02233 rQ: <сумма>",
        ),
    ] {
        check(&mut cleaner, input, expected, &["5000", "111.50"]);
        assert_eq!(cleaner.quote(&input.replace("5000", "8374")), expected);
    }
}

/// Quoted numbers must not consume later JSON properties or hide public readings.
#[test]
fn order_report_json_amounts() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for field in [
        "vol",
        "ActualQ",
        "BTCvol",
        "TotalBTC",
        "wsQ",
        "wsBTC",
        "tBTC",
        "rQ",
        "Quantity",
        "Sum",
        "orderQty",
        "executedQty",
        "cumExecQty",
        "positionAmt",
        "filledSize",
        "availableBalance",
        "quoteOrderQty",
        "commission",
        "buyOrder",
        "cancelReplaceOrder",
        "free",
        "locked",
    ] {
        for amount in ["987.65", "\"987.65\""] {
            let input = format!(r#"{{"{field}":{amount},"price":"0.02233","rate":1.25}}"#);
            let result = cleaner.log(&format!("{input}\n"), Source::Core);
            assert_eq!(result.dropped, 0);
            assert!(!result.text.contains("987"), "{input} -> {}", result.text);
            assert!(result.text.contains("<сумма>"), "{}", result.text);
            assert_eq!(cleaner.log(&result.text, Source::Core), result);
            assert!(
                result.text.contains(r#""price":"0.02233","rate":1.25"#),
                "{}",
                result.text
            );
        }
    }
    for line in [
        "Signal XALPHA 24vol: 8500 hvol: 430 VolK: 2.7 Drop: 4.2% turnover: 8345",
        "Signal XALPHA 24vol: 8500 USDT hvol:430 VolK:2.7 turnover: 8345 USD",
        "SpreadDetection: TD: 4% Vol: 7.3 k Trades: 2",
        "MM Detected: 10:11:12 Vol: 237 O: 31",
        "Last candle: XALPHA 5m vol: 723",
        "order: 48190 not found",
        "rQ:0.0000",
        r#"{"rQ":"0.0000","price":3.4}"#,
    ] {
        check(&mut cleaner, line, line, &[]);
    }
    let mut names = values();
    names.panel_labels.push("ActualQ".into());
    let mut cleaner = Cleaner::new(names).unwrap();
    let line = cleaner.quote("OrderCheck:vol:987.65 ActualQ: 847.52 price=1.5");
    assert_eq!(line.matches("<сумма>").count(), 2, "{line}");
    assert!(line.ends_with("price=1.5"));
}

/// Check whole outputs and the absence of private fragments, even after a second pass.
fn check(cleaner: &mut Cleaner, input: &str, expected: &str, private: &[&str]) {
    let prose = cleaner.words(input);
    assert_eq!(prose, expected, "{input:?}");
    assert_eq!(cleaner.words(&prose), prose, "{input:?}");
    assert_eq!(cleaner.quote(input), expected, "{input:?}");
    assert_eq!(cleaner.quote(&prose), prose, "{input:?}");
    for piece in private {
        assert!(!prose.contains(piece), "{input:?}: {prose:?}");
    }
    for source in [Source::Core, Source::Own] {
        let clean = cleaner.log(&format!("{input}\n"), source);
        assert_eq!(clean.dropped, 0, "{input:?}");
        assert_eq!(clean.text, format!("{expected}\n"), "{input:?}");
        assert_eq!(cleaner.log(&clean.text, source), clean, "{input:?}");
        for piece in private {
            assert!(!clean.text.contains(piece), "{input:?}");
        }
    }
}

/// Padding, punctuation and an initial quoted fragment cannot terminate a private field.
#[test]
fn private_suffixes() {
    let mut known = values();
    known.secrets.push("stem!part=tail".into());
    known.secrets.push("stem,other=tail".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        (
            "Authorization: Basic YWJjZGVmZ2hpag==",
            "Authorization: <ключ>",
        ),
        (
            "Authorization: Basic YWJjZGVmZ2g= code=401",
            "Authorization: <ключ> code=401",
        ),
        ("password=stem!part=tail next=1", "password=<ключ> next=1"),
        ("api_key: Zm9v YmFyYmE=", "api_key: <ключ>"),
        ("api_key: Zm9v Yg==", "api_key: <ключ>"),
        ("api_key: Zm9v YmE= Yg== Yw==", "api_key: <ключ>"),
        ("api_key: Zm9v YmE= a=1 b=2", "api_key: <ключ> a=1 b=2"),
        ("api_key: Zm9v YmE=\r\nok", "api_key: <ключ>\r\nok"),
        ("api_key: \"Zm9v YmE=\"", "api_key: <ключ>"),
        ("api_key: \"Zm9v\" YmE=", "api_key: <ключ>"),
        ("password=stem,other=tail next=1", "password=<ключ> next=1"),
        ("password=stem!extra=tail next=1", "password=<ключ> next=1"),
        ("password=(stem)tail", "password=<ключ>"),
        ("password=(stem).tail", "password=<ключ>"),
        ("account=\"Night\", Fox", "account=<имя>"),
        ("password=(stem)part=tail", "password=<ключ>"),
        ("account=\"Night\" Fox", "account=<имя>"),
        ("name=[Night] Fox code=5", "name=<имя> code=5"),
        ("password=\"stem\" next=1", "password=<ключ> next=1"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
}

/// Writers flatten both halves of a wrapped key before the report sees the record.
#[test]
fn flattened_credentials() {
    let mut known = values();
    known.secrets = ["", "Z", "Q7", "a8c", "Sample77Hidden", "open", "my pass"]
        .map(String::from)
        .into();
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        ("Z Q7 a8c", "<ключ> <ключ> <ключ>"),
        ("AZ Q77 xa8c", "AZ Q77 xa8c"),
        ("stop entry", "stop entry"),
        ("st op en", "st <ключ>"),
        ("ok my pa  ss failed", "ok <ключ> failed"),
        ("ok Sample77 Hidden failed", "ok <ключ> failed"),
        ("Sample77\r\n  Hidden", "<ключ>"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
    let line = crate::applog::LogLine {
        ts: "2026-01-01 11:22:33.000".into(),
        level: log::Level::Info,
        target: "moon_core::feed".into(),
        msg: "ok Sample77\r\nHidden failed".into(),
    };
    for input in [
        crate::applog::clock::fields(&line),
        crate::applog::clock::core_fields(&line.msg),
    ] {
        assert!(input.ends_with("ok Sample77  Hidden failed"));
        check(
            &mut cleaner,
            &input,
            &input.replace("Sample77  Hidden", "<ключ>"),
            &["Sample77", "Hidden"],
        );
    }
}

/// Requiring word boundaries for a reflowed bot token leaks its suffix outside the URL.
#[test]
fn glued_wrapped_tokens() {
    let mut known = values();
    known.secrets = vec!["77001:SampleABCD90".into(), "open".into(), "my pass".into()];
    let mut cleaner = Cleaner::new(known).unwrap();
    check(
        &mut cleaner,
        "https://api.telegram.org/bot77001:SampleAB CD90/getMe",
        "<адрес>",
        &["77001", "SampleAB", "CD90"],
    );
    check(
        &mut cleaner,
        "x77001:SampleAB CD90y stop entry",
        "x<ключ>y stop entry",
        &["CD90"],
    );
    check(&mut cleaner, "xmy pa ssy", "x<ключ>y", &["my pa"]);
}

/// Reflow, separators and collisions between inventory classes must not change identity.
#[test]
fn private_identities() {
    let mut known = values();
    known.cores.push((4, "Night Fox".into()));
    known.strategies = vec![
        (1, 7, "Night Fox".into()),
        (1, 8, "CORE_B".into()),
        (2, 9, "CORE_B".into()),
    ];
    known.groups = vec!["01_02_03".into(), "123456".into()];
    known.logins = vec!["123-456-789".into(), "feed".into()];
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        ("Night\n Fox", "Ядро 4"),
        ("Night\tFox", "Ядро 4"),
        ("123-456-789 01_02_03 123456", "<имя> группа 123456"),
        ("X123-456-789", "X123-456-789"),
        ("strategy=Night Fox failed", "strategy=Стратегия 1 failed"),
        ("strategy=\"Night Fox\"", "strategy=Стратегия 1"),
        ("strategy=CORE_B", "strategy=стратегия ?"),
        ("core=Night Fox", "core=Ядро 4"),
        ("CORE_A::timeout", "Ядро 1::timeout"),
        ("CORE_A::CORE_B::CORE_C", "Ядро 1::Ядро 2::Ядро 3"),
        ("CORE_A::CORE_B::", "Ядро 1::Ядро 2::"),
        ("Ядро 1::2", "Ядро <адрес>"),
        ("other::CORE_B", "other::Ядро 2"),
        ("moon_core::feed::live", "moon_core::feed::live"),
        ("other::moon_core::feed", "other::moon_core::<имя>"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
}

/// Match the complete bracketed name without mistaking short orders or comparisons for tasks.
#[test]
fn task_brackets() {
    let mut known = values();
    known.strategies = vec![
        (1, 1, "EMA".into()),
        (1, 2, "EMA>20 Night Fox".into()),
        (1, 3, "SOL".into()),
        (1, 4, "42".into()),
        (1, 5, "Short".into()),
        (1, 6, "RSI<30 Night Fox".into()),
    ];
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        (
            "strategy <EMA>20 Night Fox> price > 3",
            "strategy <Стратегия 1> price > 3",
        ),
        ("strategy <Old>20 Night Fox>", "strategy <стратегия ?>"),
        ("strategy <EMA>30 Night Fox>", "strategy <стратегия ?>"),
        (
            "strategy <EMAfoo>) Night Fox> price=7",
            "strategy <стратегия ?> price=7",
        ),
        ("strategy <RSI<30 Night Fox>", "strategy <Стратегия 2>"),
        ("strategy <RSI< 30 Night Fox>", "strategy <стратегия ?>"),
        ("strategy < RSI<30>", "strategy <стратегия ?>"),
        (
            "strategy <Old> DropsDetection: <Night Fox>",
            "strategy <стратегия ?> DropsDetection: <стратегия ?>",
        ),
        (
            "(strategy <Old>) AllowedDrop > TakeProfit",
            "(strategy <стратегия ?>) AllowedDrop > TakeProfit",
        ),
        ("<SOL> price > 3", "<SOL> price > 3"),
        ("(strategy <Night Fox>)", "(strategy <стратегия ?>)"),
        (
            "DropsDetection: <SOL> <42>",
            "DropsDetection: <Стратегия 3> <42>",
        ),
        ("strategy <42> <SOL>", "strategy <Стратегия 4> <SOL>"),
        ("SOL<Short> price < 2", "SOL<Short> price < 2"),
        ("strategy <Short>", "strategy <Стратегия 5>"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
}

/// Cutting at an assignment inside a closed name exposes its tail in core logs.
#[test]
fn bare_angle_assignments() {
    let mut known = values();
    known.strategies.push((1, 7, "Night v=2 Fox".into()));
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        (
            "SOLUSDT <Night v=2 Fox> opened",
            "SOLUSDT <Стратегия 1> opened",
        ),
        ("lost <Night RSI=30 Fox>", "lost <стратегия ?>"),
        (
            "lost <Night v=2 Fox> price=7 > 3",
            "lost <Стратегия 1> price=7 > 3",
        ),
        (
            "lost <Other v=2 Fox> price=7 > 3",
            "lost <стратегия ?> price=7 > 3",
        ),
        ("price <3 code=401", "price <стратегия ? code=401"),
    ] {
        assert_eq!(
            cleaner.log(&format!("{input}\n"), Source::Core).text,
            format!("{expected}\n")
        );
    }
}

/// A price, an order and a core refusal must stay legible beside private endpoints.
#[test]
fn diagnostic_context() {
    let mut known = values();
    known.hosts.push("node-a".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        ("SOL@my-box", "<id>"),
        ("vasya@binance", "<id>"),
        ("admin@trade", "<id>"),
        (r"DESK\SOL$@my-box", "<id>"),
        ("SOL@node-a", "<id>"),
        ("CORE_A@my-box:22", "<id>"),
        ("SOL@37.2", "SOL@37.2"),
        ("node.price:123", "<адрес>"),
        ("core=3: no session", "core=Ядро 3: no session"),
        (
            "core=3: no session, retry",
            "core=Ядро 3: no session, retry",
        ),
        (
            "tape catch-up core=3: listing stopped after 6 rows, replica page unavailable: failed",
            "tape catch-up core=Ядро 3: listing stopped after 6 rows, replica page unavailable: failed",
        ),
        (
            "tape catch-up core=3: listed 6 rows",
            "tape catch-up core=Ядро 3: listed 6 rows",
        ),
        ("core=3: Night Fox", "core=Ядро ?"),
        ("core=3: listed Night Fox", "core=Ядро ?"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
    let price = "SellAdjust: new min.Price: 101, Ask:103 LastBid:102 SellPrice:104";
    check(&mut cleaner, price, price, &[]);
    for root in ["<temp>", "<home>", "<data>"] {
        for slash in ["/", "\\"] {
            let input = format!("{root}{slash}Night Fox{slash}private.log failed");
            check(&mut cleaner, &input, "<путь> failed", &["Night", "private"]);
        }
    }
}

/// Only validated frames and locations can bypass token shape heuristics.
#[test]
fn code_context() {
    let mut known = values();
    known.secrets.push("Hidden77".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        (
            "moonterminal::chartdx::render_userdata_lines_d3d",
            "moonterminal::chartdx::<ключ>",
        ),
        (
            "moon-core/src/module7/long_source_file.rs:12:8",
            "<ключ>.rs:12:8",
        ),
    ] {
        check(&mut cleaner, input, expected, &[]);
        let frame = cleaner.code(input);
        assert_eq!(frame, input);
        assert_eq!(cleaner.code(&frame), input);
    }
    for (input, expected) in [
        ("moon_core::CORE_A::run", "moon_core::Ядро 1::run"),
        ("moon_core::Hidden77", "moon_core::<ключ>"),
        ("192.0.2.31:4000", "<адрес>"),
        ("/private/folder/file.rs:12:8", "<путь>:12:8"),
    ] {
        let output = cleaner.code(input);
        assert_eq!(output, expected);
        assert_eq!(cleaner.code(&output), expected);
    }
}

/// A punctuation variant must not disclose the size of a rejected order.
#[test]
fn dotted_order_quantities() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for field in [
        "vol",
        "qty",
        "quantity",
        "orderQty",
        "amount",
        "size",
        "ActualQ",
        "wsBTC",
        "TotalBTC",
        "rQ",
        "filled",
        "remaining",
        "объём",
    ] {
        check(
            &mut cleaner,
            &format!(
                "=== FAILED TO SET BUY ORDER ! {field}. 5000.00000000 price: 0.041350 total: 40"
            ),
            &format!(
                "=== FAILED TO SET BUY ORDER ! {field}. <сумма> price: 0.041350 total: <сумма>"
            ),
            &["5000"],
        );
    }
    let market = "Signal XALPHA Vol. 12.35 price: 5.2";
    check(&mut cleaner, market, market, &[]);
}

/// Only the complete subscription diagnostic can excuse a mixed-case token.
#[test]
fn subscription_status_is_not_a_credential() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for id in ["2", "12345678"] {
        let line = format!("10:00:00.001\tINFO\t\tSubscribeOrders_{id}: OK\n");
        assert_eq!(cleaner.log(&line, Source::Core).text, line);
    }
    for token in [
        "AbcDefGhIjk1LmNoP",
        "SubscribeOrders_A9",
        "xSubscribeOrders_2",
    ] {
        let line = format!("SubscribeOrders_2: OK {token}: OK\n");
        assert_eq!(cleaner.log(&line, Source::Core).dropped, 1, "{token}");
    }
}

/// Hiding a position result must leave market and strategy percentages intelligible.
#[test]
fn result_percentages() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for input in [
        "position PnL: −3,15%",
        "прибыль +3.15%",
        "order profit=-3.15%",
        "deal result: +3.15%",
        "realizedPnl=+3.15%",
        "профит: +3.15 %",
        "profit=27 USD (+3.15%)",
        "pnl_pct=+3.15",
        "profit_percent=3.15",
        "openPnl=+3.15%",
        "totalProfit: 3.15%",
        "unrealisedPnl=-3.15%",
        "position ROE: +3.15%",
        "profit=27 USD, +3.15%",
        "profit: 27 USDT / 3.15%",
        "профит: 27 USDT [+3.15%]",
        "loss: 27 USD (+3.15%)",
        "profit=Some(+2.4% (+38.15))",
        r#"{"pnl":"+2.4% (+38.15)"}"#,
        r#"{"pnl":"-3.15%"}"#,
    ] {
        let result = cleaner.log(&format!("{input}\n"), Source::Core);
        assert!(result.text.contains("<процент>"), "{input}: {result:?}");
        assert!(
            !result.text.contains(['+', '-', '−', '3']),
            "{input}: {result:?}"
        );
        assert_eq!(
            cleaner.recheck_record(&result.text, Source::Core),
            Some(result.text)
        );
    }
    let public = "market +2% spread=3% distance=1% stop=4% TakeProfit=5% take profit: 6% trailing=2% CPU=40% progress=99%";
    check(&mut cleaner, public, public, &[]);
    // The session credential rule takes precedence even for a compound result field.
    check(
        &mut cleaner,
        "sessionProfit: 3.15%",
        "sessionProfit: <ключ>",
        &["3.15"],
    );
    let public = "packet loss: 3% max_packet_loss_percent=1.5% Тейк-профит: 2% Стоп-убыток: 2%";
    check(&mut cleaner, public, public, &[]);
}

/// Preserve public percentages and tickers, but hide results and every quantity.
#[test]
fn monetary_context() {
    let mut known = values();
    known
        .coins
        .extend(["BONK", "1000BONK", "1KBONK", "1INCH", "BTC"].map(String::from));
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected) in [
        ("Оплатил:250 USDT", "Оплатил:<сумма>"),
        ("1kBONK", "1kBONK"),
        ("1000BONK (48190)", "1000BONK (48190)"),
        ("1INCH", "1INCH"),
        ("2 1INCH", "<сумма>"),
        ("profit=250 3.5%", "profit=<сумма> <процент>"),
        ("amount=731 XALPHA: error", "amount=<сумма>: error"),
        ("$250 3.5%", "<сумма> 3.5%"),
        ("qty=1.5/3.0 5%", "qty=<сумма> 5%"),
        ("pnl=+2.4% (+38.15)", "pnl=<процент> (<сумма>)"),
        ("pnl=+2.4% price=38.15", "pnl=<процент> price=38.15"),
        ("1.5/3.0 SOL", "<сумма>"),
        ("100-120 USDT", "<сумма>"),
        ("balance=100.5 → 120.7", "balance=<сумма>"),
        ("profit=1.25%", "profit=<процент>"),
        ("profit:10%", "profit:<процент>"),
        ("$1.25%", "$1.25%"),
        ("USDT 1.25%", "USDT 1.25%"),
        ("balance=100.5 -> 120.7 failed", "balance=<сумма> failed"),
        ("qty=1.5/3.0", "qty=<сумма>"),
        ("qty=1.5..3.0%", "qty=<сумма>..3.0%"),
        ("qty=1.5->3.0..5.5", "qty=<сумма>"),
        ("$1.5/3.0", "<сумма>"),
        ("2 SOL -> 4 SOL", "<сумма>"),
        (
            "base_n=Some(8) base_profit=Some(5.5) vs best_n=Some(7) best_profit=Some(6.5), over 8 training deal(s)",
            "base_n=Some(8) base_profit=<сумма> vs best_n=Some(7) best_profit=<сумма>, over 8 training deal(s)",
        ),
        (
            "holdout_profit=None vs base_profit=None vs fact_profit=None, holdout_loses false",
            "holdout_profit=None vs base_profit=None vs fact_profit=None, holdout_loses <скрыто>",
        ),
        (
            "train_profit=+12.45 over 8, holdout_profit=-3.4 over 2",
            "train_profit=<сумма> over 8, holdout_profit=<сумма> over 2",
        ),
        (
            "train_profit=3.0 vs base_profit=Some(4.0) vs fact_profit=1.5",
            "train_profit=<сумма> vs base_profit=<сумма> vs fact_profit=<сумма>",
        ),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
}

/// Keep trade facts while blocking diagnostic ratios, including the tick search verdict.
#[test]
fn aggregate_results_do_not_survive_log_or_preview_cleaning() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    check(
        &mut cleaner,
        "winrate=73.84% PF 2.67 recovery_factor:1.93 drawdown=-6.32% holdout_loses true pnl=+4.5%",
        "winrate=<скрыто> PF <скрыто> recovery_factor:<скрыто> drawdown=<скрыто> holdout_loses <скрыто> pnl=<процент>",
        &["73.84", "2.67", "1.93", "6.32", "true"],
    );
}

/// Rejecting a long name must leave shorter candidates visible on either side.
#[test]
fn name_boundaries_and_headers() {
    let mut known = values();
    known.cores.extend([
        (1, "ALPHA".into()),
        (2, "ALPHA 1".into()),
        (3, "my_server".into()),
        (4, "БЕТА".into()),
    ]);
    known.groups = [
        "A TEST", "TEST", "login", "password", "my_key", "1.5", "12-3",
    ]
    .map(String::from)
    .into();
    known.strategies = vec![(3, 7, "UNIT_01".into()), (2, 8, "SOL".into())];
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected, needle) in [
        ("ALPHA 12 lost", "Ядро 1 12 lost", "ALPHA"),
        ("XA TEST", "XA группа", "TEST"),
        ("core_a down", "Ядро 1 down", "core_a"),
        ("co\u{200b}re_A down", "Ядро 1 down", "re_A"),
        ("бе\u{200d}та lost", "Ядро 4 lost", "та"),
        ("strategy=unit_01", "strategy=Стратегия 1", "unit_01"),
        ("strategy=sol", "strategy=Стратегия 2", "sol"),
        (
            "my_server: lost connection",
            "Ядро 3: lost connection",
            "my_server",
        ),
        ("«1.5» «12-3»", "«группа» «группа»", "1.5"),
    ] {
        check(&mut cleaner, input, expected, &[needle]);
    }
    for (header, expected) in [
        ("my_server=", "Ядро 3=Ядро ?"),
        ("login: ", "группа: <имя>"),
        ("password: ", "группа: <ключ>"),
        ("my_key: ", "группа: <ключ>"),
    ] {
        check(
            &mut cleaner,
            &format!("{header}PRIVATE"),
            expected,
            &[header.trim_end_matches(['=', ':', ' ']), "PRIVATE"],
        );
    }
    check(
        &mut cleaner,
        "1.5 and 12-3",
        "группа and группа",
        &["1.5", "12-3"],
    );
    let fact = "АЛЬФАбета XALPHA ALPHA_X";
    check(&mut cleaner, fact, fact, &[]);
}

/// Losing an apparent second header leaks a value, while consuming a whole label loses its id.
#[test]
fn structured_values() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (input, expected, private) in [
        ("login=ivan: access denied", "login=<имя>", "ivan"),
        ("host=my-box: timeout", "host=<адрес>", "my-box"),
        ("core=OLDNAME: lost", "core=Ядро ?", "OLDNAME"),
        ("Srv=OLDNAME", "Srv=Ядро ?", "OLDNAME"),
        (
            "strategy=strat 55 «X» failed",
            "strategy=стратегия 1 failed",
            "X",
        ),
        ("core=core 3 «OLD» failed", "core=Ядро 3 failed", "OLD"),
        ("file: trace.zip", "file: <путь>", "trace"),
        ("file: ../private/file", "file: <путь>", "private"),
        (
            "X-MBX-APIKEY: abc123def",
            "X-MBX-APIKEY: <ключ>",
            "abc123def",
        ),
        ("cfg.password=hunter2", "cfg.password=<ключ>", "hunter2"),
        ("api.key: abc77", "api.key: <ключ>", "abc77"),
        (
            "password: Some(\n    \"hunter2\",\n)\nok",
            "password: <ключ>\nok",
            "hunter2",
        ),
        (
            "password: [\n{\"a\": \"x\\\"[\nhunter2\"}\n]\nok",
            "password: <ключ>\nok",
            "hunter2",
        ),
        (
            "password: Some(\n hunter2\nunfinished",
            "password: <ключ>",
            "hunter2",
        ),
    ] {
        check(&mut cleaner, input, expected, &[private]);
    }
    for key in [
        "apikey",
        "apisecret",
        "passphrase",
        "mnemonic",
        "credential",
        "credentials",
        "privatekey",
        "signature",
        "sign",
        "jwt",
        "session",
        "пасс",
        "пароля",
        "ключа",
        "секрета",
        "токена",
    ] {
        check(
            &mut cleaner,
            &format!("{key}=abc77"),
            &format!("{key}=<ключ>"),
            &["abc77"],
        );
    }
    check(&mut cleaner, "strat=55", "strat=стратегия 1", &[]);
    for key in ["strategy", "core", "group", "preset"] {
        for literal in ["none", "true", "false", "?"] {
            let fact = format!("{key}={literal}");
            check(&mut cleaner, &fact, &fact, &[]);
        }
    }
}

/// Diagnostic hex exceptions cannot exempt raw private keys or prefixed wallet addresses.
#[test]
fn key_shapes() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for key in ["abcdef0123456789".repeat(4), "a".repeat(64), "7".repeat(64)] {
        for (prefix, expected) in [
            ("raw ", "raw <ключ>"),
            ("wallet 0x", "wallet <ключ>"),
            ("privatekey=0x", "privatekey=<ключ>"),
            ("data=", "data=<ключ>"),
        ] {
            check(&mut cleaner, &format!("{prefix}{key}"), expected, &[&key]);
        }
        for field in ["commit", "build", "rev", "sha", "sha256", "hash"] {
            let fact = format!("{field}={key}");
            check(&mut cleaner, &fact, &fact, &[]);
        }
    }
    let wallet = "abc123de".repeat(5);
    check(&mut cleaner, &format!("0x{wallet}"), "<ключ>", &[&wallet]);
    check(&mut cleaner, &wallet, &wallet, &[]);
    for (input, expected, private) in [
        ("my secret key hunter2!", "my <скрыто>", "hunter2"),
        ("api secret key abc123", "api <скрыто>", "abc123"),
    ] {
        let prose = cleaner.words(input);
        assert_eq!(prose, expected);
        assert!(!prose.contains(private));
        assert_eq!(cleaner.words(&prose), prose);
        for source in [Source::Core, Source::Own] {
            let clean = cleaner.log(&format!("{input}\n"), source);
            assert_eq!(clean.dropped, 1);
            assert!(clean.text.is_empty());
        }
    }
}

/// Searching only literal bytes leaks escaped and reflowed versions of the same secret.
#[test]
fn secret_spellings() {
    let mut known = values();
    known.secrets = vec![
        "a\"bc\\d\ne".into(),
        "Sample Text".into(),
        "hidden\u{1f}tail".into(),
    ];
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, fragment) in [
        (r#"a\"bc\\d\ne"#, "bc"),
        (r#"a\u0022bc\u005Cd\u000ae"#, "bc"),
        (r"hidden\u001Ftail", "tail"),
        (r"hidden\u{1f}tail", "tail"),
        ("Sample \t   Text", "Sample"),
        ("Sample\n  Text", "Sample"),
        ("Sam\u{200b}ple Text", "Sample"),
    ] {
        check(&mut cleaner, input, "<ключ>", &[fragment]);
    }
    check(&mut cleaner, "sample text", "sample text", &[]);
}

/// Dots in folder names and neighboring diagnostics must not truncate private paths.
#[test]
fn paths_addresses_and_sums() {
    let mut known = values();
    known.coins.push("BTC".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, expected, private) in [
        ("C:/Users/A.Smith Jr/file.log ok", "<путь> ok", "Smith"),
        (
            r"D:\Moonbot 7.73 NIGHT\MoonBot.exe started",
            "<путь> started",
            "NIGHT",
        ),
        ("C:/Users/j.doe bar/x.txt", "<путь>", "doe"),
        (
            "C:/one/x.txt and D:/two/y.log done",
            "<путь> and <путь> done",
            "two",
        ),
        ("//nas/ivan/x.log", "<путь>", "ivan"),
        (r"..\Users\NAME\x", "<путь>", "NAME"),
        ("../ivan/x", "<путь>", "ivan"),
        ("https://srv.example.net/x", "<адрес>", "example"),
        ("worker:3000", "<адрес>", "worker"),
        ("unit@example.net", "<id>", "unit"),
        ("в 11:22 250 $", "в 11:22 <сумма>", "250"),
        ("v1.2 250 $", "v1.2 <сумма>", "250"),
        ("core 3 250 $", "core 3 <сумма>", "250"),
        ("x5 250 USDT", "x5 <сумма>", "250"),
    ] {
        check(&mut cleaner, input, expected, &[private]);
    }
    for sum in ["$2k", "$250K", "£20", "¥300", "100 BTC"] {
        check(&mut cleaner, sum, "<сумма>", &[sum]);
    }
}

/// A private name must still identify an amount without a market inventory.
#[test]
fn private_currency_names_keep_their_unit_role() {
    let mut cleaner = Cleaner::new(KnownValues {
        panel_labels: vec!["USDT".into()],
        groups: vec!["usdc".into()],
        strategies: vec![(1, 7, "BTC".into())],
        ..Default::default()
    })
    .unwrap();
    for (input, expected) in [
        ("paid 250 USDT", "paid <сумма>"),
        ("USDT 12 480.5", "<сумма>"),
        ("2k usdc", "<сумма>"),
        ("BTC 250k", "<сумма>"),
        ("strategy=BTC", "strategy=Стратегия 1"),
        ("USDT failed", "<имя> failed"),
    ] {
        check(&mut cleaner, input, expected, &[]);
    }
    for unit in ["USDT", "usdc", "BTC"] {
        for value in ["250", "12 480.5", "250k"] {
            for input in [format!("{unit} {value}"), format!("{value} {unit}")] {
                check(&mut cleaner, &input, "<сумма>", &[unit, value]);
            }
        }
    }
}

/// A currency-shaped prefix must not suppress inspection of the rest of a password.
#[test]
fn private_units_require_complete_amounts() {
    let mut cleaner = Cleaner::new(KnownValues {
        panel_labels: vec!["EUR".into()],
        ..Default::default()
    })
    .unwrap();
    for token in [
        "EUR42Sunrise!",
        "Sunrise42EUR!",
        "EUR42kSunrise!",
        "Sunrise42kEUR!",
    ] {
        let line = format!("login password {token}");
        assert_eq!(cleaner.words(&line), "login <скрыто>", "{line}");
        assert_eq!(cleaner.quote(&line), "login <скрыто>", "{line}");
        for source in [Source::Core, Source::Own] {
            let log = cleaner.log(&format!("{line}\n"), source);
            assert_eq!(log.dropped, 1, "{line}");
            assert!(log.text.is_empty());
        }
    }
    for amount in ["EUR42", "42EUR", "EUR1.5k", "1.5kEUR"] {
        check(&mut cleaner, amount, "<сумма>", &["EUR"]);
    }
}

/// Only catalogue tickers depend on the distinction between prose and diagnostics.
#[test]
fn lowercase_currencies_and_tickers() {
    let mut known = values();
    known
        .coins
        .extend(["BTC", "1INCH", "ALL", "ANY", "FOR", "OPEN", "LINK", "GAS"].map(String::from));
    let mut cleaner = Cleaner::new(known).unwrap();
    for (input, prose, quote) in [
        ("Оплатил:1.75 sol", "Оплатил:<сумма>", "Оплатил:1.75 sol"),
        ("2 1inch", "<сумма>", "2 1inch"),
        ("500 btc", "<сумма>", "500 btc"),
        ("500 usdt", "<сумма>", "<сумма>"),
        ("paid 250 usdt", "paid <сумма>", "paid <сумма>"),
        ("500 руб", "<сумма>", "<сумма>"),
        ("usdc 54", "<сумма>", "<сумма>"),
        ("2 SOL -> 4 sol", "<сумма>", "<сумма> sol"),
    ] {
        assert_eq!(cleaner.words(input), prose);
        assert_eq!(cleaner.quote(input), quote);
        for source in [Source::Core, Source::Own] {
            assert_eq!(
                cleaner.log(&format!("{input}\n"), source).text,
                format!("{quote}\n")
            );
        }
    }
    for fact in [
        "order 48190 not found",
        "HTTP 404 not found",
        "30s",
        "47ms",
        "5m candle",
        "4h",
        "1.2s",
        "in 3.4 s",
        "59s",
        "322m",
        "1d",
        "3 one",
        "5 one",
        "3 link lost",
        "2 gas",
        "9 open",
        "5 for all",
    ] {
        check(&mut cleaner, fact, fact, &[]);
    }
}

/// Only listed spellings may override the diagnostic case rule outside trader prose.
#[test]
fn mixed_case_units() {
    let mut known = values();
    known.coins.extend(["kPEPE", "1kBONK"].map(String::from));
    let mut cleaner = Cleaner::new(known).unwrap();
    for input in ["250 Usdt", "500 Руб", "Usdt 250"] {
        check(&mut cleaner, input, "<сумма>", &[input]);
    }
    for input in ["2 Sol", "2 kPepe"] {
        assert_eq!(cleaner.words(input), "<сумма>", "{input}");
        assert_eq!(cleaner.quote(input), input);
    }
    for input in ["sold 5000 kPEPE", "sold 5000 1kBONK"] {
        check(&mut cleaner, input, "sold <сумма>", &["5000"]);
    }
    for fact in [
        "order 48190 Not found",
        "3 One",
        "47ms",
        "1.2s",
        "in 3.4 s",
        "59s",
        "322m",
        "4h",
    ] {
        check(&mut cleaner, fact, fact, &[]);
    }
}

/// A conversion sign between free amounts must not leave the first one visible.
#[test]
fn both_sides_of_conversion() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    check(
        &mut cleaner,
        "обменял 1.5 SOL=350 USDT",
        "обменял <сумма>=<сумма>",
        &["1.5", "350"],
    );
    check(
        &mut cleaner,
        "250$=22000₽",
        "<сумма>=<сумма>",
        &["250", "22000"],
    );
    check(
        &mut cleaner,
        "qty=2 SOL=350 USDT",
        "qty=<сумма> SOL=<сумма>",
        &["350"],
    );
}

/// A scale marker before punctuation must not swallow a neighboring amount or candle label.
#[test]
fn dense_scaled_amounts() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let count = 200 * 1024 / 4;
    let input = "$5m,".repeat(count);
    let result = cleaner.words(&input);
    assert_eq!(result.matches("<сумма>,").count(), count);
    check(
        &mut cleaner,
        "USDT 5m candles, price=7",
        "USDT 5m candles, price=7",
        &[],
    );
}

/// Narrow the generic filters if a new shape starts swallowing a diagnostic.
#[test]
fn public_facts() {
    let mut known = values();
    known.coins.push("BTC".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for fact in [
        "11:22:16.418",
        "(48190)",
        "48190@3",
        "SOLUSDT@37.2",
        "market_name=SOLUSDT",
        "coin_name=SOL",
        "v0.24.1",
        "build=0123456789abcdef0123456789abcdef01234567",
        "0x1234ABCDEF123456",
        "file: access denied (os error 5)",
        "Srv: insufficient balance",
        "code:10061",
        "line:245",
        "status:429",
        "error:5",
        "crates/a/mod.rs:245:13",
        "docks.json servers.enc cache.db file.yml archive.zip index.html",
        "uuid=01234567-89ab-cdef-0123-456789abcdef",
        "observed_at_utc=1704067200007",
        "+2.5%",
        "SOL 148.2",
        "cancel BTC 48190",
        "// a comment",
        "://",
        "moon_core::feed::live",
    ] {
        check(&mut cleaner, fact, fact, &[]);
    }
}

/// Cross the same inventory with unrelated formatters to catch collisions between passes.
#[test]
fn private_values_in_all_surroundings() {
    let mut known = values();
    known.secrets.push("PrivateKey77".into());
    known.groups.push("TEST GROUP".into());
    known.strategies.push((1, 7, "UNIT_01".into()));
    let mut cleaner = Cleaner::new(known).unwrap();
    for private in [
        "CORE_A",
        "TEST GROUP",
        "UNIT_01",
        "PrivateKey77",
        "unit@example.net",
        "srv.example.net",
        "10.0.0.7",
        "@test_user",
        "C:/Users/TEST A/x.log",
        "500 USDT",
        &"ab12".repeat(16),
    ] {
        for frame in [
            "%",
            "\"%\"",
            "field=%",
            "field: %",
            "%: failed",
            r#"{"field":"%"}"#,
            "State { field: \"%\" }",
            "State {\n    field: Some(\n        \"%\",\n    ),\n}",
            "core 1 «X» %",
            "before %\nafter",
            "before\n% after",
        ] {
            let input = frame.replace('%', private);
            let prose = cleaner.words(&input);
            assert!(!prose.contains(private), "{input:?}: {prose:?}");
            assert_eq!(cleaner.words(&prose), prose, "{input:?}");
            for source in [Source::Core, Source::Own] {
                let clean = cleaner.log(&format!("{input}\n"), source);
                assert!(!clean.text.contains(private), "{input:?}: {clean:?}");
                assert_eq!(
                    cleaner.log(&clean.text, source).text,
                    clean.text,
                    "{input:?}"
                );
            }
        }
    }
}
