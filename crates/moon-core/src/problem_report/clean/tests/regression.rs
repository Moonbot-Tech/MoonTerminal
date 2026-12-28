//! Privacy and diagnostic examples shared by all three export paths.

use super::*;

/// Check whole outputs and the absence of private fragments, even after a second pass.
fn check(cleaner: &mut Cleaner, input: &str, expected: &str, private: &[&str]) {
    let prose = cleaner.words(input);
    assert_eq!(prose, expected, "{input:?}");
    assert_eq!(cleaner.words(&prose), prose, "{input:?}");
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
        ("strategy=unit_01", "strategy=Стратегия 7", "unit_01"),
        ("strategy=sol", "strategy=Стратегия 8", "sol"),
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
    for fact in ["1.5 and 12-3", "АЛЬФАбета XALPHA ALPHA_X"] {
        check(&mut cleaner, fact, fact, &[]);
    }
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
            "strategy=стратегия 55 failed",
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
    check(&mut cleaner, "strat=55", "strat=стратегия 55", &[]);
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
    for sum in [
        "$2k",
        "$250K",
        "500 usdt",
        "500 руб",
        "£20",
        "¥300",
        "100 BTC",
        "usdc 54",
    ] {
        check(&mut cleaner, sum, "<сумма>", &[sum]);
    }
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
        "500 btc",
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
