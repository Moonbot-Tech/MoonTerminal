use super::*;

#[test]
fn a_piece_is_named_as_moonbot_names_it() {
    let at = 1_798_034_707_000; // 2026-12-23 14:05:07 UTC
    assert_eq!(of_bin("BTC", at), "Demo_BTC 23-12-2026 14-05.bin");
    // A name of the exchange's is not a path.
    assert_eq!(of_bin("../a:b\\c?", at), "Demo_abc 23-12-2026 14-05.bin");
    assert_eq!(of_zip("Shots: 1/2", at), "Shots 12.zip");
    assert_eq!(of_zip(" .. ", at), "Tapes 23-12-2026 14-05.zip");
}

#[test]
fn a_taken_name_gets_a_number() {
    let mut names = Names::default();
    let given: Vec<String> = ["a.b.bin", "A.B.bin", "a.b.bin", "c"]
        .map(|name| names.free(name))
        .into();
    assert_eq!(given, ["a.b.bin", "A.B (2).bin", "a.b (3).bin", "c"]);
}

#[test]
fn moonbots_names_tell_the_exchange() {
    let told = |name: &str| {
        let Told { code, converted } = told(name);
        (code, converted)
    };
    // What each of its platforms writes in front of a saved chart.
    let short = [
        ("BybitF", 2),
        ("BinanceS", 3),
        ("BinanceF", 4),
        ("HtxS", 5),
        ("BinanceQ", 6),
        ("BybitS", 7),
        ("GateS", 8),
        ("GateF", 9),
        ("BitgetS", 10),
        ("BitgetF", 11),
        ("HyperS", 12),
        ("HyperF", 13),
        ("OkxS", 14),
        ("OkxF", 15),
    ];
    for (name, code) in short {
        let name = format!("{name}_USDT-BTC_23-12-2026 14-05-31_0.bin");
        assert_eq!(told(&name), (Some(code), false), "{name}");
    }
    assert_eq!(told("Binance_BTC_futures 23-12-2026.bin"), (Some(4), true));
    assert_eq!(told("Gate_BTC_spot 23-12-2026.bin"), (Some(8), true));
    assert_eq!(told("Demo_BTC 23-12-2026 14-05.bin"), (None, false));
    assert_eq!(told("whatever_BTC_futures.bin"), (None, false));
}
