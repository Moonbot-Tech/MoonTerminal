//! Public export examples and collisions between the independent privacy rules.

use std::time::Instant;

use super::*;
use crate::feed::{core_snapshot_label, strat_label};

mod matrix;
mod regression;
mod surroundings;

/// Alias the entire client id before the secret heuristics, retaining all other evidence.
#[test]
fn order_report_client_ids() {
    let history = MaskHistory::default().for_report();
    let mut cleaner = Cleaner::with_history(values(), history.clone()).unwrap();
    let first = "AbcDefGhIjk1LmNoPq2Rs3";
    let second = "AbCdeFghIjKl1MnOpQr2StUv3-_";
    for field in [
        "cID",
        "clientOid",
        "clientOrderId",
        "orderLinkId",
        "newClientOrderId",
    ] {
        let input =
            format!("10:00:00 ID: 123 {field}: {first} done\n10:00:01 {field}={second} failed\n");
        let log = cleaner.log(&input, Source::CoreUid(4));
        assert_eq!(log.dropped, 0, "{field}");
        assert_eq!(
            log.text,
            format!(
                "10:00:00 ID: 123 {field}: <ордер 1> done\n10:00:01 {field}=<ордер 2> failed\n"
            )
        );
        cleaner.refresh(values()).unwrap();
        assert_eq!(cleaner.log(&log.text, Source::CoreUid(4)), log);
        assert_eq!(
            cleaner.recheck_record(&log.text, Source::CoreUid(4)),
            Some(log.text)
        );
        let json = format!(r#"{{"{field}":"{first}","status":"ok"}}"#);
        assert_eq!(cleaner.quote(&json), json.replace(first, "<ордер 1>"));
    }
    let mut other = Cleaner::with_history(values(), history.clone()).unwrap();
    assert_eq!(other.quote(&format!("cID:{second}")), "cID:<ордер 2>");
    let mut fresh = Cleaner::with_history(values(), history.for_report()).unwrap();
    assert_eq!(fresh.quote(&format!("cID:{second}")), "cID:<ордер 1>");
}

/// Checking the entire key loses dotted rows. Substring matches would admit unrelated secrets.
#[test]
fn dotted_client_order_fields() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let id = "AbcDefGhIjk1LmNoPq2Rs3";
    let input = format!("order.clientOrderId={id} done\norder.cID: {id} failed\n");
    let log = cleaner.log(&input, Source::Core);
    assert_eq!(
        log.text,
        "order.clientOrderId=<ордер 1> done\norder.cID: <ордер 1> failed\n"
    );
    assert_eq!(cleaner.log(&log.text, Source::Core), log);
    for key in ["order.otherCID", "order.clientOrderIdExtra"] {
        let log = cleaner.log(&format!("{key}={id}\n"), Source::Core);
        assert_eq!(log.dropped, 1, "{key}");
    }
}

/// A client-id field must not authorize the rest of the line or a lookalike key.
#[test]
fn order_report_unrelated_secrets() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let id = "AbcDefGhIjk1LmNoPq2Rs3";
    for key in ["password", "apiKey"] {
        let log = cleaner.log(&format!("cID: {id} {key}=SampleHidden42\n"), Source::Core);
        assert_eq!(log.text, format!("cID: <ордер 1> {key}=<ключ>\n"));
    }
    for prefix in [
        "",
        "otherCID: ",
        "clientOrderIdExtra=",
        "cID: AbcDefGhIjk1LmNoPq2Rs3 ",
    ] {
        assert_eq!(
            cleaner
                .log(&format!("{prefix}{id}\n"), Source::Core)
                .dropped,
            1
        );
    }
}

/// Display numbers in prose refer to the plates, but the same digits on the
/// wire are a distinct identity. Neither form can consume the other's number.
#[test]
fn descriptions_keep_displayed_numbers_while_logs_resolve_ids() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    assert_eq!(cleaner.strategy(3, 900), "Стратегия 1");
    assert_eq!(cleaner.strategy(3, 901), "Стратегия 2");
    assert_eq!(cleaner.words("strat 1 failed"), "стратегия 1 failed");
    assert_eq!(cleaner.words("strategy=2"), "strategy=стратегия 2");
    assert_eq!(
        cleaner.log("strat 1 failed\n", Source::CoreUid(3)).text,
        "стратегия 3 failed\n"
    );
    assert_eq!(cleaner.words("strat 1 failed"), "стратегия 1 failed");
}

/// Copies on different cores may have the same spelling. A local collision
/// or missing source must stay anonymous even if another core has one match.
#[test]
fn core_records_resolve_shared_strategy_spellings_within_their_owner() {
    let mut names = values();
    names.strategies = vec![
        (1, 42, "UNIT_01".into()),
        (2, 53, "UNIT_01".into()),
        (3, 64, "UNIT_01".into()),
        (3, 75, "UNIT_01".into()),
    ];
    let mut cleaner = Cleaner::new(names).unwrap();
    assert_eq!(cleaner.strategy(2, 53), "Стратегия 1");
    assert_eq!(cleaner.strategy(1, 42), "Стратегия 2");
    for (source, expected) in [
        (Source::CoreUid(1), "Стратегия 2"),
        (Source::CoreUid(2), "Стратегия 1"),
        (Source::CoreUid(3), "стратегия ?"),
        (Source::Own, "стратегия ?"),
    ] {
        assert_eq!(
            cleaner.log("strategy <UNIT_01>\n", source).text,
            format!("strategy <{expected}>\n")
        );
        assert_eq!(
            cleaner.log("strategy=UNIT_01\n", source).text,
            format!("strategy={expected}\n")
        );
        assert_eq!(
            cleaner.log("UNIT_01 failed\n", source).text,
            format!("{expected} failed\n")
        );
    }
}

/// A refresh must not renumber pictures, nor let another report inherit their sequence.
#[test]
fn strategy_numbers_survive_refresh_and_restart_per_report() {
    let masks = MaskHistory::default();
    let history = masks.for_report();
    let mut names = values();
    names.strategies = vec![(3, 42, "UNIT_01".into()), (3, 99, "UNIT_02".into())];
    let mut cleaner = Cleaner::with_history(names.clone(), history.clone()).unwrap();
    assert_eq!(history.strategy_number(Some(3), 99), Some(1));
    assert_eq!(cleaner.words("strategy=42"), "strategy=стратегия 2");
    names.strategies.push((3, 42, "UNIT_03".into()));
    cleaner.refresh(names).unwrap();
    assert_eq!(cleaner.quote("UNIT_03 UNIT_02"), "Стратегия 2 Стратегия 1");
    assert_eq!(
        cleaner.log("strat 42 «OLD»\n", Source::Own).text,
        "стратегия 2\n"
    );
    assert_eq!(
        cleaner.log("edit strategy 42 failed\n", Source::Own).text,
        "edit стратегия 2 failed\n"
    );
    assert_eq!(history.strategy_number(Some(3), 42), Some(2));
    assert_eq!(masks.for_report().strategy_number(Some(3), 42), Some(1));
}

/// Manual orders cannot reserve a number. A repeated wire id needs its core
/// even if a command was dropped or a log arrived without a strategy name.
#[test]
fn strategy_labels_respect_core_and_manual_orders() {
    let mut names = values();
    names.strategies = vec![(1, 42, "UNIT_01".into()), (2, 42, "UNIT_02".into())];
    let mut cleaner = Cleaner::new(names).unwrap();
    assert_eq!(
        cleaner.quote("strat_id=0 eff_strat=0"),
        "strat_id=стратегия ? eff_strat=стратегия ?"
    );
    assert_eq!(cleaner.strategy(2, 0), "стратегия ?");
    assert_eq!(cleaner.words("UNIT_02 UNIT_01"), "Стратегия 1 Стратегия 2");
    assert_eq!(
        cleaner.log("strat 42 «UNIT_02»\n", Source::Own).text,
        "стратегия 1\n"
    );
    assert_eq!(
        cleaner
            .log(
                "core 1 «CORE_A» DisableRunningStrategy id=42\n",
                Source::Own
            )
            .text,
        "Ядро 1 DisableRunningStrategy id=стратегия 2\n"
    );
    assert_eq!(
        cleaner.log("strat 42\n", Source::CoreUid(1)).text,
        "стратегия 2\n"
    );
    assert_eq!(cleaner.log("strat 42\n", Source::Own).text, "стратегия ?\n");
}

/// Consuming only the leading digits would leak a private suffix and would
/// rewrite a number copied from a picture into the description.
#[test]
fn numeric_prefixes_stay_inside_private_names() {
    let mut names = values();
    names.strategies.push((1, 42, "5 MIN PUMP".into()));
    let mut cleaner = Cleaner::new(names).unwrap();
    assert_eq!(
        cleaner.words("strategy 5 MIN PUMP failed"),
        "strategy Стратегия 1 failed"
    );
    assert_eq!(
        cleaner.words("my strategy 1 failed"),
        "my strategy 1 failed"
    );
    assert_eq!(
        cleaner
            .log("strategy 5 MIN PUMP failed\n", Source::Own)
            .text,
        "strategy Стратегия 1 failed\n"
    );
}

/// Use the same inventory for prose, quotes and log expectations.
fn values() -> KnownValues {
    KnownValues {
        cores: vec![
            (1, "CORE_A".into()),
            (2, "CORE_B".into()),
            (3, "CORE_C".into()),
        ],
        shipped_presets: vec!["Скальпинг".into(), "Scalping".into()],
        coins: ["SOL", "NOT", "S", "M", "H", "D", "ONE", "ID", "MS"]
            .map(String::from)
            .into(),
        ..Default::default()
    }
}

/// A cached label belongs to the event even when a new name has the same spelling.
#[test]
fn cached_aliases_survive_a_rename_but_raw_names_do_not() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let first = cleaner.log("core 2 «CORE_B» lost connection SilverFinch\n", Source::Own);
    assert_eq!(first.text, "Ядро 2 lost connection SilverFinch\n");
    let aliases = [
        "Ядро 2",
        "Ядро ?",
        "Ядро ?1",
        "Стратегия 55",
        "стратегия 55",
        "стратегия ?",
        "группа",
        "свой пресет",
        "<адрес>",
        "<сумма>",
        "<Стратегия 55>",
    ];
    let mut changed = values();
    changed.cores[0].1 = "Ядро 2".into();
    changed.panel_labels = aliases[1..].iter().map(|s| s.to_string()).collect();
    changed.strategies.push((1, 7, "SilverFinch".into()));
    cleaner.refresh(changed).unwrap();
    assert_eq!(cleaner.log("Ядро 2\n", Source::Own).text, "Ядро 1\n");
    assert_eq!(
        cleaner
            .recheck_record(first.text.trim_end(), Source::Own)
            .as_deref(),
        Some("Ядро 2 lost connection Стратегия 1")
    );
    for source in [Source::Own, Source::Core] {
        for alias in aliases {
            let row = format!("{alias} | SilverFinch");
            let expected = format!("{alias} | Стратегия 1");
            let checked = cleaner.recheck_record(&row, source).unwrap();
            assert_eq!(checked, expected);
            assert_eq!(cleaner.recheck_record(&checked, source).unwrap(), expected);
        }
    }
}

/// A second pass must never reinterpret the aliases or consume extra diagnostics.
fn words(cleaner: &mut Cleaner, examples: &[(&str, &str)]) {
    for &(input, expected) in examples {
        assert_eq!(cleaner.words(input), expected, "{input}");
        assert_eq!(cleaner.quote(expected), expected, "{expected}");
    }
}

/// A separate caption cleaner and a refreshed draft must never reuse another core's number.
#[test]
fn shared_removed_cores_survive_refresh_and_poison() {
    let removed = MaskHistory::default();
    let mut caption = Cleaner::with_history(values(), removed.clone()).unwrap();
    let mut draft = Cleaner::with_history(values(), removed.clone()).unwrap();
    assert_eq!(caption.words("core 19 «CORE_A»"), "Ядро ?1");
    assert_eq!(draft.quote("core=20"), "core=Ядро ?2");
    draft.refresh(values()).unwrap();
    assert_eq!(
        draft.log("core 19 «CORE_B»\n", Source::Own).text,
        "Ядро ?1\n"
    );
    assert!(
        std::panic::catch_unwind(|| {
            let _guard = removed.removed.lock().unwrap();
            panic!("interrupted numbering");
        })
        .is_err()
    );
    assert_eq!(draft.words("core=21"), "core=Ядро ?3");
    assert_eq!(caption.words("core=20"), "core=Ядро ?2");
    assert_eq!(
        Cleaner::new(values()).unwrap().words("core=21"),
        "core=Ядро ?1"
    );
}

/// History masks removed spellings and keeps their aliases distinct from configured ids.
#[test]
fn historical_spellings_cannot_restore_a_uid_or_weaken_a_mask() {
    let history = MaskHistory::default();
    let mut first = Cleaner::with_history(
        KnownValues {
            groups: vec!["XALPHA".into(), "YDELTA".into()],
            cores: vec![(19, "CORE_A".into())],
            ..Default::default()
        },
        history.clone(),
    )
    .unwrap();
    assert_eq!(first.words("XALPHA YDELTA CORE_A"), "группа группа Ядро 19");
    let later = KnownValues {
        historical_cores: vec![(19, "CORE_A".into())],
        cores: vec![(20, "CORE_B".into())],
        groups: vec!["XALPHA".into(), "YDELTA".into()],
        coins: vec!["XALPHA".into()],
        strategy_kinds: vec!["YDELTA".into()],
        ..Default::default()
    };
    assert_eq!(
        Cleaner::new(later.clone()).unwrap().words("XALPHA YDELTA"),
        "XALPHA YDELTA"
    );
    let mut next = Cleaner::with_history(later, history).unwrap();
    assert_eq!(
        next.words("XALPHA YDELTA CORE_A CORE_B"),
        "группа группа Ядро ?1 Ядро 20"
    );
    assert_eq!(
        next.quote("core 19 «CORE_A» core=19"),
        "Ядро ?1 core=Ядро ?1"
    );
}

/// A renamed core must not inherit another's history in either prose or a labelled field.
#[test]
fn swapped_core_names_have_no_public_number() {
    let mut known = values();
    known.cores.extend([
        (2, "CORE_A".into()),
        (1, "CORE_B".into()),
        (3, "CORE_C".into()),
    ]);
    let mut cleaner = Cleaner::new(known).unwrap();
    assert_eq!(cleaner.words("CORE_A and CORE_B"), "Ядро ? and Ядро ?");
    assert_eq!(cleaner.known.core("CORE_A"), "Ядро ?");
    assert_eq!(cleaner.known.core("CORE_C"), "Ядро 3");
}

/// Match whole names, retain shipped presets and number removed cores consistently.
#[test]
fn golden_names() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    words(
        &mut cleaner,
        &[
            ("CORE_A here", "Ядро 1 here"),
            ("CORE_AB here", "CORE_AB here"),
            (
                "core 3 «ЛЮБОЕ» lost its connection",
                "Ядро 3 lost its connection",
            ),
            (
                "core 19 «OLD NAME» x core 19 «OTHER» y core 20 «Z»",
                "Ядро ?1 x Ядро ?1 y Ядро ?2",
            ),
            ("strategy=\"Night Fox 7\"", "strategy=стратегия ?"),
            ("group: DESK 9", "group: группа"),
            ("preset=NIGHT DESK", "preset=свой пресет"),
            ("preset=Скальпинг", "preset=Скальпинг"),
        ],
    );
    assert_eq!(
        cleaner.log("core 20 «TEST»\n", Source::Core).text,
        "Ядро ?2\n"
    );
}

/// Altering label bounds must not erase the explanation next to the identity.
#[test]
fn golden_own_log() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for (input, expected) in [
        (
            "live connect core 3 «CORE_C» market=Futures",
            "live connect Ядро 3 market=Futures",
        ),
        (
            "manual order refused: core 1 «DESK 1» selects the Manual strategy strat 55 «OLD FOX», which is not in its retained snapshot",
            "manual order refused: Ядро 1 selects the Manual strategy стратегия 1, which is not in its retained snapshot",
        ),
        (
            "live backend core 19 «OLD CORE» failed: no route; planned",
            "live backend Ядро ?1 failed: no route; planned",
        ),
        (
            "стратегии(db): core 1 «DESK 1» strat 55 «OLD FOX» → версия 7",
            "стратегии(db): Ядро 1 стратегия 1 → версия 7",
        ),
        (
            "core restart not sent to core 19 «OLD CORE»: busy",
            "core restart not sent to Ядро ?1: busy",
        ),
        ("group «DESK 9»", "группа"),
        ("preset «NIGHT DESK»", "свой пресет"),
        ("preset «Скальпинг»", "пресет «Скальпинг»"),
        ("size=1.37, order sent", "size=<сумма>, order sent"),
        (
            "ignore strat sell price failed: core=3: no session",
            "ignore strat sell price failed: core=Ядро 3: no session",
        ),
        ("core 1 done", "core 1 done"),
    ] {
        let clean = cleaner.log(&format!("{input}\n"), Source::Own);
        assert_eq!(clean.text, format!("{expected}\n"), "{input}");
        assert_eq!(clean.dropped, 0);
        assert_eq!(cleaner.log(&clean.text, Source::Own), clean);
    }
}

/// A coin, venue, kind or numeral in prose cannot identify a private object.
#[test]
fn golden_weak_names() {
    let mut cleaner = Cleaner::new(KnownValues {
        cores: vec![(1, "Binance".into()), (2, "1".into())],
        strategies: vec![(1, 1, "BTC".into()), (1, 2, "MoonShot".into())],
        groups: vec!["default".into()],
        exchanges: vec!["BINANCE".into()],
        coins: vec!["BTC".into()],
        strategy_kinds: vec!["moonshot".into()],
        ..Default::default()
    })
    .unwrap();
    words(
        &mut cleaner,
        &[
            (
                "на Binance вырос BTC, MoonShot молчит, 1 раз",
                "на Binance вырос BTC, MoonShot молчит, 1 раз",
            ),
            ("core=Binance", "core=Ядро 1"),
            ("strategy=BTC", "strategy=Стратегия 1"),
            ("strat: MoonShot", "strat: Стратегия 2"),
            ("group=default", "group=группа"),
            ("«Binance»", "«Ядро 1»"),
            ("core=1", "core=Ядро 1"),
            ("core 1", "core 1"),
            ("«1»", "«Ядро 2»"),
        ],
    );
}

/// Both currency orders are private, but trading symbols, prices and clocks remain useful.
#[test]
fn golden_sums() {
    words(
        &mut Cleaner::new(values()).unwrap(),
        &[
            (
                "size=1.37 usd=250 at (10, 20)",
                "size=<сумма> usd=<сумма> at (10, 20)",
            ),
            ("250 $", "<сумма>"),
            ("$250", "<сумма>"),
            ("USDT 12 480.5", "<сумма>"),
            ("1.37 SOL", "<сумма>"),
            ("balance: 5 000", "balance: <сумма>"),
            ("11:22:16.418", "11:22:16.418"),
            ("SOLUSDT", "SOLUSDT"),
            ("price=1.37 +2.5% (48190)", "price=1.37 +2.5% (48190)"),
        ],
    );
}

/// A suspicious line is omitted from a log while its prose equivalent has a visible gap.
#[test]
fn golden_keys() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    words(
        &mut cleaner,
        &[
            ("password=\"two words\"", "password=<ключ>"),
            (
                "QWxhZGRpbjpvcGVuIHNlc2FtZQ+/ab12 Zm9vYmFyQUJDRA== tail",
                "<ключ> tail",
            ),
            ("api_key: a b c", "api_key: <ключ>"),
            ("login password hunter2!", "login <скрыто>"),
        ],
    );
    let result = cleaner.log("login password hunter2!\n", Source::Own);
    assert_eq!(result.dropped, 1);
    assert!(result.text.is_empty());
}

/// Stopping at the first space or at the sink's marker would reveal the tail of a path.
#[test]
fn golden_paths() {
    words(
        &mut Cleaner::new(values()).unwrap(),
        &[
            (r"C:\Users\TEST NAME\account\t.log", "<путь>"),
            (r"\\nas\my share\x.db", "<путь>"),
            ("/home/test name/a.txt", "<путь>"),
            (r"path=D:\My Files", "path=<путь>"),
            (r"<data>\TEST NAME\a.txt failed", "<путь> failed"),
            ("<home>/TEST NAME", "<путь>"),
            ("<addr>", "<адрес>"),
        ],
    );
}

/// Address rules must distinguish module separators and timestamps from IPv6.
#[test]
fn golden_addresses() {
    words(
        &mut Cleaner::new(values()).unwrap(),
        &[
            ("host:3000", "host:<адрес>"),
            ("::1", "<адрес>"),
            ("fe80::1%12", "<адрес>"),
            ("[2001:db8::1]:3000", "<адрес>"),
            ("srv.example.net", "<адрес>"),
            ("host=my box", "host=<адрес>"),
            ("10.0.0.7:3000", "<адрес>"),
            ("moon_core::feed::live", "moon_core::feed::live"),
            ("11:22:16", "11:22:16"),
        ],
    );
}

/// Chat identifiers appear both as compound fields and as prose.
#[test]
fn golden_people() {
    words(
        &mut Cleaner::new(values()).unwrap(),
        &[
            ("chat_id=100200300", "chat_id=<id>"),
            ("chat 100200300", "chat <id>"),
            ("chatId: -100200300", "chatId: <id>"),
            ("@somebody", "<id>"),
            ("user=Test Name", "user=<id>"),
        ],
    );
}

/// A label is indivisible even if a private name looks like a delimiter or a field.
#[test]
fn writer_labels() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let core = core_snapshot_label(3, "TEST» NAME");
    let name = "X".repeat(64);
    let strat = strat_label(None, &name);
    assert_eq!(
        cleaner.words(&format!("{core} {strat}")),
        "Ядро 3 стратегия ?"
    );
    words(
        &mut cleaner,
        &[
            ("strat ? strat 77", "стратегия ? стратегия 1"),
            ("19 «TEST NAME» strat 19 «TEST NAME»", "Ядро ?1 стратегия 2"),
            ("core 1 «TEST NAME\nPRIVATE", "<скрыто>"),
            ("password=before core 1 «NAME» after", "password=<ключ>"),
            (
                "login=before core 1 «NAME» after price=2",
                "login=<имя> price=2",
            ),
        ],
    );
}

/// Collisions cannot expose a suffix, guess a strategy id, or turn a generated alias into a name.
#[test]
fn inventory() {
    let mut known = values();
    known.cores.push((4, "CORE_A TEST".into()));
    known.strategies = vec![(1, 7, "UNIT_01".into()), (2, 8, "UNIT_01".into())];
    known.groups.push("TEST GROUP".into());
    known.servers.push("TEST SERVER".into());
    known.logins.push("TEST LOGIN".into());
    known.hosts.push("TEST HOST".into());
    known.own_presets.push("MY SET".into());
    known.workspaces.push("TEST DESK".into());
    known.secrets.push("TEST KEY".into());
    assert!(!format!("{known:?}").contains("TEST"));
    let mut cleaner = Cleaner::new(known).unwrap();
    words(
        &mut cleaner,
        &[
            ("CORE_A TEST CORE_A", "Ядро 4 Ядро 1"),
            (
                "UNIT_01 strategy=UNIT_01",
                "стратегия ? strategy=стратегия ?",
            ),
            (
                "TEST GROUP TEST SERVER TEST LOGIN TEST HOST MY SET TEST DESK TEST KEY",
                "группа <адрес> <имя> <адрес> свой пресет группа <ключ>",
            ),
        ],
    );
}

/// The same name must disappear regardless of the emitting formatter.
#[test]
fn formats() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for text in [
        "CORE_A",
        "\"CORE_A\"",
        "core=CORE_A",
        "core 1 «CORE_A»",
        r#"{"core":"CORE_A"}"#,
        "State { core: \"CORE_A\" }",
        "first\n  CORE_A\n  last",
    ] {
        let result = cleaner.quote(text);
        assert!(!result.contains("CORE_A"), "{result}");
        assert!(result.contains("Ядро 1"), "{result}");
    }
}

/// A wrapped key, a word-like secret and a quoted multi-line credential must all disappear.
#[test]
fn credentials_before_splitting() {
    let mut known = values();
    known.secrets = vec!["USDT".into(), "sample1234".into(), "abc".into()];
    known.coins.push("USDT".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    words(
        &mut cleaner,
        &[
            ("sample\n1234", "<ключ>"),
            ("password=sample\r\n    1234\nok", "password=<ключ>\nok"),
            ("samplecore 1 «NAME»1234", "<ключ>"),
            ("abc SOLUSDT", "<ключ> SOL<ключ>"),
            ("api_key:    a b c core 1 «TEST» tail", "api_key:    <ключ>"),
            (
                "password=\"first\\\" core 1 «TEST»\nsecond\" other=tail\nok",
                "password=<ключ> other=tail\nok",
            ),
        ],
    );
    let result = cleaner.log(
        "11:22:16 password=sample\n  1234\n11:22:17 ok\n",
        Source::Core,
    );
    assert_eq!(result.text, "11:22:16 password=<ключ>\n11:22:17 ok\n");
}

/// An adjacent clock and a multiplier-like first letter must not hide a monetary match.
#[test]
fn clock_then_amount() {
    let mut known = values();
    known.coins.push("MATIC".into());
    words(
        &mut Cleaner::new(known).unwrap(),
        &[
            ("11:22:16.418 250 $", "11:22:16.418 <сумма>"),
            ("1.37 MATIC", "<сумма>"),
            ("2k USDT", "<сумма>"),
        ],
    );
}

/// Hiding a private spelling must not disable the grammar that hides the following value.
#[test]
fn private_syntax_collisions() {
    let mut known = values();
    known.secrets = vec!["1234".into(), "token".into()];
    known.groups.push("login".into());
    let mut cleaner = Cleaner::new(known).unwrap();
    for text in [
        "core 1234 «PRIVATE»",
        "strat 1234 «PRIVATE»",
        "login=PRIVATE",
        "token=PRIVATE",
    ] {
        assert!(!cleaner.words(text).contains("PRIVATE"), "{text}");
    }
}

/// Commas may separate parts of a private name even in the terminal's own diagnostics.
#[test]
fn field_boundaries() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    for source in [Source::Core, Source::Own] {
        let result = cleaner.log("login=TEST, NAME price=5\n", source);
        assert_eq!(result.text, "login=<имя> price=5\n");
    }
    assert_eq!(
        cleaner.log("size=2 core 1 «TEST» ok\n", Source::Own).text,
        "size=<сумма> Ядро 1 ok\n"
    );
    assert_eq!(
        cleaner.log("size=2, sent\n", Source::Core).text,
        "size=<сумма>, sent\n"
    );
}

/// A bad continuation drops its record but leaves both neighboring clocks and their tasks intact.
#[test]
fn whole_records() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let result = cleaner.log(
        "11:22:15.000\tINFO\tfeed\t(48190)\r\n11:22:16.418\tWARN\tfeed\terror\n  password hunter2!\n11:22:17 ok\n11:22:18 torn",
        Source::Core,
    );
    assert_eq!(
        result.text,
        "11:22:15.000\tINFO\tfeed\t(48190)\r\n11:22:17 ok\n"
    );
    assert_eq!(result.dropped, 2);
}

/// Version and revision identifiers must survive the opaque-token heuristic.
#[test]
fn builds() {
    let line =
        "v8.1.2.3 v0.24.1 commit=0123456789abcdef0123456789abcdef01234567 0x1234ABCDEF123456";
    assert_eq!(Cleaner::new(values()).unwrap().words(line), line);
}

/// Scanning to whitespace for every scale marker makes comma-separated amounts quadratic.
#[test]
#[ignore = "timing on a dense 200 KiB amount line"]
fn dense_amount_timing() {
    let mut cleaner = Cleaner::new(values()).unwrap();
    let count = 200 * 1024 / 4;
    let input = "$5m,".repeat(count);
    let start = Instant::now();
    let result = cleaner.words(&input);
    let elapsed = start.elapsed();
    eprintln!("{} bytes in {elapsed:?}", input.len());
    assert_eq!(result.matches("<сумма>,").count(), count);
    assert!(elapsed.as_millis() < 500, "dense amounts took {elapsed:?}");
}

thread_local! {
    pub(super) static SKIPPED_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A short credential in a large dictionary must not force every Unicode row
/// through all escaped alternatives. Split and encoded matches still need the full grammar.
#[test]
fn ordinary_rows_skip_escaped_searches_without_missing_reflowed_secrets() {
    let mut names = KnownValues {
        secrets: vec![
            "p7".into(),
            "Sample\u{200b}77Hidden".into(),
            "word phrase".into(),
        ],
        ..Default::default()
    };
    names.secrets.extend(sample_secrets());
    let mut cleaner = Cleaner::new(names).unwrap();
    SKIPPED_SEARCHES.with(|n| n.set(0));
    let row = "12:00:00.000\tINFO\tfeed\tобновление tick=21\n";
    let rows = row.repeat(10);
    assert_eq!(cleaner.log(&rows, Source::Core).text, rows);
    // Original assignments, flattened records and the final pass after key fields.
    assert_eq!(SKIPPED_SEARCHES.with(|n| n.get()), 30);
    for input in [
        "p7",
        "Sample77Hi dden",
        "Sample77\r\n Hidden",
        "Sample77core 1 «UNIT_01»Hidden",
        "Sample77Hidd\\u0065n",
        "word\tphrase",
    ] {
        assert_eq!(cleaner.words(input), "<ключ>", "{input}");
    }
}

/// Long escape runs, nested brackets and empty fields must scale like ordinary log records.
#[test]
#[ignore = "timing on a full synthetic report"]
fn three_mb() {
    let known = KnownValues {
        cores: (2..=60)
            .map(|id| (id, format!("CORE_{id}")))
            .chain([(1, "CORE_A".into())])
            .collect(),
        strategies: (1..=500).map(|id| (1, id, format!("UNIT_{id}"))).collect(),
        coins: (1..=800).map(|id| format!("COIN_{id}")).collect(),
        secrets: sample_secrets(),
        ..Default::default()
    };
    let line = "11:22:16.418\tINFO\tmoon_core::feed\tCORE_60 UNIT_500 (48190) size=1.37, order sent\n\
         11:22:16.418\tWARN\tсвязь прервана UNIT_499 SamplePrivate0007\n";
    let mut block = String::new();
    for (prefix, noise) in [
        ("", "XCORE_60 CORE_60X XUNIT_500 "),
        ("", "x"),
        ("password=", "\\"),
        ("password: ", "(\"«["),
        ("", "«««\"[[("),
    ] {
        block.push_str("11:22:16.418 ");
        block.push_str(prefix);
        block.push_str(&noise.repeat((160 * 1024usize).div_ceil(noise.len())));
        block.push('\n');
    }
    block.push_str("11:22:16.418 ");
    block.push_str(&"core=".repeat(8192));
    block.push_str("XALPHA\n");
    let count = (1024 * 1024 - block.len()).div_ceil(line.len());
    block.push_str(&line.repeat(count));
    let mut cleaner = Cleaner::new(known).unwrap();
    let mut measure = |copies| {
        let log = block.repeat(copies);
        let start = Instant::now();
        let clean = cleaner.log(&log, Source::Own);
        let elapsed = start.elapsed();
        eprintln!("{} bytes in {elapsed:?}", log.len());
        assert_eq!(clean.dropped, 0);
        assert_eq!(clean.text.matches("11:22:16.418\tINFO\tmoon_core::feed\tЯдро 60 Стратегия 1 (48190) size=<сумма>, order sent\n").count(), count * copies);
        assert_eq!(clean.text.matches("password=<ключ>\n").count(), copies);
        assert_eq!(clean.text.matches("password: <ключ>\n").count(), copies);
        assert_eq!(clean.text.matches("core=Ядро ?\n").count(), copies);
        assert!(!clean.text.contains("XALPHA"));
        assert_eq!(
            clean
                .text
                .matches("связь прервана Стратегия 2 <ключ>\n")
                .count(),
            count * copies
        );
        elapsed
    };
    let small = measure(1);
    let large = measure(3);
    let segments = 3 * 1024 * 1024 / 8;
    let path = format!(
        "11:22:16.418\tINFO\tmoon_core::feed\t{}\n",
        "CORE_A::".repeat(segments)
    );
    let start = Instant::now();
    let clean = cleaner.log(&path, Source::Own);
    let repeated = start.elapsed();
    eprintln!("{} path bytes in {repeated:?}", path.len());
    assert_eq!(clean.dropped, 0);
    assert_eq!(clean.text.matches("Ядро 1::").count(), segments);
    assert!(!clean.text.contains("CORE_A"));
    assert!(large.as_millis() < 200, "3 MB took {large:?}");
    assert!(repeated.as_millis() < 200, "3 MB path took {repeated:?}");
    assert!(
        large < small * 5,
        "nonlinear growth: {small:?} -> {large:?}"
    );
}

/// Keep the same credential inventory in the capacity and timing tests.
fn sample_secrets() -> Vec<String> {
    (1..=200).map(|i| format!("SamplePrivate{i:04}")).collect()
}

/// Exercise both ends of a full dictionary of 40-letter names and escaped secret patterns.
#[test]
fn large_dictionary() {
    let names = (0..2000)
        .map(|id| {
            let letter = |i: u32| char::from_u32('а' as u32 + i % 32).unwrap();
            let name = format!(
                "{}{}{}{}",
                letter(id / 1024),
                letter(id / 32),
                letter(id),
                "я".repeat(37)
            );
            (u64::from(id), name)
        })
        .collect::<Vec<_>>();
    let input = format!(
        "{} SamplePrivate0001 {} SamplePrivate0200",
        names[0].1, names[1999].1
    );
    let mut cleaner = Cleaner::new(KnownValues {
        cores: names,
        secrets: sample_secrets(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(cleaner.words(&input), "Ядро 0 <ключ> Ядро 1999 <ключ>");
}
