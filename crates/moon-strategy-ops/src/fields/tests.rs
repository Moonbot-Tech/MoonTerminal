//! Strategy type conversion, visibility, and schema spelling checks.

use super::*;

fn known(
    name: &str,
    type_id: StrategyFieldType,
    default_value: Option<FieldValue>,
    visible_ordinals: &[u8],
) -> KnownStrategyField {
    KnownStrategyField {
        name: name.to_string(),
        type_id,
        default_value,
        visible_ordinals: visible_ordinals.to_vec(),
    }
}

/// A Russian keyboard types the decimal separator as a COMMA. `parse::<f64>` rejects "0,5", and
/// `unwrap_or(0.0)` used to turn that into a silent zero which the core then answered with its own
/// default — the user saw a parameter he never typed. Reported live on MShotPriceMin/MShotPrice.
#[test]
fn a_decimal_comma_reads_as_a_dot() {
    assert_eq!(
        fv_from_str(Some(&FieldValue::Double(7.0)), None, "0,5"),
        Some(FieldValue::Double(0.5))
    );
    // Also when only the schema knows the type, which is the path for a field the core omitted
    // because it still holds its default.
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Single), " 1,25 "),
        Some(FieldValue::Single(1.25))
    );
}

/// The reason the zero was worse than a refusal: it is a VALID parameter. "no distance", "no
/// stop", "no size" all read as deliberate to the core, so text that is not a number must leave
/// the field alone instead.
#[test]
fn unparsable_text_is_refused_not_zeroed() {
    for text in ["", "  ", "0.5%", "0 5", "abc", "-", "1,2,3"] {
        assert_eq!(
            fv_from_str(Some(&FieldValue::Double(7.0)), None, text),
            None,
            "{text:?} must not become a number"
        );
    }
    // A fraction is not an integer: truncating it would send a value the user did not type.
    assert_eq!(fv_from_str(Some(&FieldValue::Int32(3)), None, "2.5"), None);
}

/// Out of range is refused rather than wrapped: `300 as u8` used to reach the core as 44, and
/// a byte field holding 44 is indistinguishable from one the user set to 44 on purpose.
#[test]
fn out_of_range_is_refused_not_wrapped() {
    assert_eq!(fv_from_str(Some(&FieldValue::Byte(1)), None, "300"), None);
    assert_eq!(fv_from_str(Some(&FieldValue::Word(1)), None, "70000"), None);
    assert_eq!(
        fv_from_str(Some(&FieldValue::Int32(1)), None, "3000000000"),
        None
    );
    assert_eq!(fv_from_str(Some(&FieldValue::UInt32(1)), None, "-1"), None);
    // The boundary itself is a value.
    assert_eq!(
        fv_from_str(Some(&FieldValue::Byte(1)), None, "255"),
        Some(FieldValue::Byte(255))
    );
}

/// A checkbox has two states and a string field takes any text, so neither can refuse: only the
/// numeric conversions gained a way to say no.
#[test]
fn bool_and_string_stay_total() {
    assert_eq!(
        fv_from_str(Some(&FieldValue::Bool(true)), None, "nonsense"),
        Some(FieldValue::Bool(false))
    );
    assert_eq!(
        fv_from_str(Some(&FieldValue::Bool(false)), None, "Yes"),
        Some(FieldValue::Bool(true))
    );
    assert_eq!(
        fv_from_str(None, None, "Last1hDelta"),
        Some(FieldValue::String("Last1hDelta".into()))
    );
}

/// Text that parses perfectly well and still is not a value of the field: `1e400` becomes `inf`,
/// `1e-400` a real `0.0`, and an f64 that survives its own type underflows to `0.0f32` on the way
/// into a Single field. The zeros are the silent zero this function exists to stop; the infinity is
/// a threshold that would compare false to everything the core measures against it.
#[test]
fn a_number_that_parses_but_is_not_a_value_is_refused() {
    // Overflow: `1e400` parses to `inf`, and `1e300` survives f64 only to overflow f32.
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Double), "1e400"),
        None
    );
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Single), "1e300"),
        None
    );
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Double), "1e-400"),
        None
    );
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Single), "1e-60"),
        None
    );
    // A zero the user did type stays a zero, however it is spelled.
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Double), "0,000"),
        Some(FieldValue::Double(0.0))
    );
    assert_eq!(
        fv_from_str(None, Some(StrategyFieldType::Single), "-0.0"),
        Some(FieldValue::Single(-0.0))
    );
}

/// The panel's marker and the sender must agree, or a row reads as accepted and is then dropped on
/// the way out. This compares the two ACROSS both of the sender's branches — the schema type and
/// the type of the value the core last sent — because `field_text_is_valid` can only consult the
/// first, and a check that walked one branch would agree with itself by construction.
#[test]
fn the_ui_check_agrees_with_the_conversion_on_both_branches() {
    let cases: [(&str, StrategyFieldType, FieldValue); 6] = [
        ("Double", StrategyFieldType::Double, FieldValue::Double(1.0)),
        ("Single", StrategyFieldType::Single, FieldValue::Single(1.0)),
        ("Int32", StrategyFieldType::Int32, FieldValue::Int32(1)),
        ("Byte", StrategyFieldType::Byte, FieldValue::Byte(1)),
        ("Word", StrategyFieldType::Word, FieldValue::Word(1)),
        ("UInt64", StrategyFieldType::UInt64, FieldValue::UInt64(1)),
    ];
    for text in [
        "0,5", "0.5", "0,5%", "2.5", "300", "70000", "-1", "", "abc", "1e-400", "12",
    ] {
        for (name, stype, existing) in &cases {
            let marker = field_text_is_valid(name, text);
            assert_eq!(
                marker,
                fv_from_str(None, Some(*stype), text).is_some(),
                "{name} {text:?}: marker disagrees with the schema-type branch"
            );
            assert_eq!(
                marker,
                fv_from_str(Some(existing), None, text).is_some(),
                "{name} {text:?}: marker disagrees with the stored-value branch"
            );
        }
    }
    // A string field takes anything, and so does a type name this build does not know.
    assert!(field_text_is_valid("String", "anything at all"));
    assert!(field_text_is_valid("Unknown", ""));
}

/// Synthetic MoonBot export with neutral names. The service keys and the mixed-case `SellPrice` are
/// the ones the create path used to forward verbatim.
const PASTE_SAMPLE: &str = "\
#Begin_Folder dir
##Begin_Strategy
Active=0
FVersion=12
StrategyName=alpha
LastEditDate=2024-01-01 12:00
SignalType=DropsDetection
DropsMaxTime=90
buyPrice=0.3
SellPrice=2.2
OrderSize=300
MaxPing=600
##End_Strategy
#End_Folder
";

/// Split one MoonBot strategy block into the pairs the create command receives.
///
/// Not the product parser. That lives in the UI crate and is what turns `DropsDetection` into the
/// Drops kind. This only reads the `Key=Value` lines the builder is handed afterwards.
fn moonbot_field_pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line == "##Begin_Strategy" {
            inside = true;
            continue;
        }
        if line == "##End_Strategy" {
            break;
        }
        if !inside {
            continue;
        }
        let (key, value) = line.split_once('=').expect("sample field");
        pairs.push((key.to_string(), value.to_string()));
    }
    pairs
}

/// Sending `Active` and `FVersion` makes every MoonBot paste come back Adjusted: the core drops a
/// name its schema does not have, the echo lacks it, and `field_matches` returns false. Mapping
/// `SellPrice` onto `sellPrice` is the same failure one step earlier — the writer never finds the
/// mixed-case key, so the value the user typed is dropped too.
#[test]
fn pasted_sample_sends_only_schema_fields_in_schema_spelling() {
    let pairs = moonbot_field_pairs(PASTE_SAMPLE);
    assert!(
        pairs
            .iter()
            .any(|(key, value)| key == "Active" && value == "0")
    );
    assert!(pairs.iter().any(|(key, _)| key == "FVersion"));
    assert!(
        pairs
            .iter()
            .any(|(key, value)| key == "SignalType" && value == "DropsDetection")
    );
    let drops = StrategyKind::DROPS.ordinal();
    let schema = vec![
        known("StrategyName", StrategyFieldType::String, None, &[drops]),
        known("SignalType", StrategyFieldType::String, None, &[drops]),
        known(
            "buyPrice",
            StrategyFieldType::Double,
            Some(FieldValue::Double(0.0)),
            &[drops],
        ),
        known(
            "sellPrice",
            StrategyFieldType::Double,
            Some(FieldValue::Double(0.0)),
            &[drops],
        ),
        known(
            "orderSize",
            StrategyFieldType::Int32,
            Some(FieldValue::Int32(0)),
            &[drops],
        ),
        known(
            "DropsMaxTime",
            StrategyFieldType::Int32,
            Some(FieldValue::Int32(0)),
            &[drops],
        ),
        // Present in the schema and in the paste, but hidden from this kind.
        known("MaxPing", StrategyFieldType::Int32, None, &[99]),
    ];
    let (fields, omitted) = convert_fields(Some(&schema), StrategyKind::DROPS, &pairs);
    assert!(
        omitted
            .iter()
            .any(|field| field.name == "Active" && field.reason == FieldOmission::Service)
    );
    assert!(
        fields.get("Active").is_none(),
        "service key Active was sent"
    );
    assert!(
        fields.get("FVersion").is_none(),
        "service key FVersion was sent"
    );
    assert!(
        fields.get("LastEditDate").is_none(),
        "a key the schema does not know was sent"
    );
    assert!(
        fields.get("MaxPing").is_none(),
        "a field hidden from this kind was sent"
    );
    assert_eq!(
        fields.get("SignalType"),
        Some(&FieldValue::String("DropsDetection".into()))
    );
    assert_eq!(
        fields.get("StrategyName"),
        Some(&FieldValue::String("alpha".into()))
    );
    assert_eq!(fields.get("buyPrice"), Some(&FieldValue::Double(0.3)));
    assert_eq!(fields.get("sellPrice"), Some(&FieldValue::Double(2.2)));
    assert!(fields.get("SellPrice").is_none());
    assert_eq!(fields.get("orderSize"), Some(&FieldValue::Int32(300)));
    assert!(fields.get("OrderSize").is_none());
    assert_eq!(fields.get("DropsMaxTime"), Some(&FieldValue::Int32(90)));

    let (mixed, _) = convert_fields(
        Some(&schema),
        StrategyKind::DROPS,
        &[("BuyPrice".into(), "0.2".into())],
    );
    assert_eq!(mixed.get("buyPrice"), Some(&FieldValue::Double(0.2)));
    assert!(mixed.get("BuyPrice").is_none());

    // No schema yet: there is no list to filter against, and dropping every key would create a
    // strategy of defaults.
    let (untyped, _) = fields_from_text(None, StrategyKind::DROPS, &pairs);
    assert!(untyped.get("Active").is_some());
}

/// A spot core's schema has no leverage or mark-price bounds, and a TopMarket strategy no
/// mark-price bounds on any core. Sent anyway, such a name is missing from the echo and moonproto
/// resolves the whole strategy `Adjusted` (#1160), so the edit leaves it out — and keeps a field
/// spelled the grid's way under the schema's own spelling, which the writer compares with `==`.
#[test]
fn an_edit_sends_only_the_fields_the_schema_shows_for_the_kind() {
    let moonshot = StrategyKind::MOON_SHOT.ordinal();
    let top = StrategyKind::TOP_MARKET.ordinal();
    let spot = vec![
        known(
            "IgnoreBase",
            StrategyFieldType::Bool,
            None,
            &[moonshot, top],
        ),
        known(
            "BinancePriceBug",
            StrategyFieldType::Double,
            None,
            &[moonshot, top],
        ),
        known("MarkPriceMin", StrategyFieldType::Double, None, &[moonshot]),
    ];
    let changes: Vec<(String, String)> = [
        ("MaxLeverage", "0"),
        ("binancepricebug", "1.5"),
        ("MarkPriceMin", "0"),
        ("IgnoreBase", "NO"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    let (kept, dropped) = storable_known(&spot, StrategyKind::MOON_SHOT, &changes);
    assert_eq!(
        kept,
        vec![
            ("BinancePriceBug".to_string(), "1.5"),
            ("MarkPriceMin".to_string(), "0"),
            ("IgnoreBase".to_string(), "NO"),
        ]
    );
    assert_eq!(dropped, vec!["MaxLeverage"]);

    let (kept, dropped) = storable_known(&spot, StrategyKind::TOP_MARKET, &changes);
    assert_eq!(kept.len(), 2);
    assert_eq!(dropped, vec!["MaxLeverage", "MarkPriceMin"]);
}

/// The name table and the fallback search bound move together: a kind that is named but lies past
/// the bound would be shown and then not recognised when its `SignalType` is typed or pasted.
#[test]
fn mini_spread_is_named_and_found_by_its_name() {
    assert_eq!(strat_kind_name(24), "MiniSpread");
    assert_eq!(signaltype_to_kind_ordinal(None, "minispread"), Some(24));
    assert_eq!(signaltype_to_kind_ordinal(None, UNNAMED_KIND), None);
}
