use super::*;

/// Measure actual canonical atomic writes for 100 slider steps without touching user settings.
#[test]
#[ignore = "synthetic detection settings slider timing"]
fn detects_settings_scale_probe() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "detects-view-scale-{}-{nonce}.toml",
        std::process::id()
    ));
    let mut file = DetectViewFile::default();
    for i in 0..10 {
        file.set_group(&format!("UNIT_{i:02}"), DetectViewCfg::default());
    }
    let mut elapsed = Vec::new();
    let mut capture = Vec::new();
    for width in 100..200 {
        file.groups.get_mut("UNIT_00").unwrap().medium.w = width;
        let start = std::time::Instant::now();
        toml_io::save(&path, &file, "detects_view.toml").unwrap();
        elapsed.push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        std::hint::black_box(file.clone());
        capture.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    elapsed.sort_by(f64::total_cmp);
    capture.sort_by(f64::total_cmp);
    let saved: DetectViewFile = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(saved.group("UNIT_00").medium.w, 199);
    eprintln!(
        "detects_settings before_atomic_save_p50_ms={:.6} p95_ms={:.6} after_capture_p50_ms={:.6} p95_ms={:.6}",
        elapsed[50], elapsed[95], capture[50], capture[95]
    );
}

/// EVERY constructor field survives a TOML round trip (the path used to read/write
/// detects_view.toml and for Copy/Paste): active size, per-size w/h/chart/rail,
/// and every flag in every slot.
#[test]
// Nested slot writes cannot move into one literal; each field stays beside the round-trip it proves.
#[allow(clippy::field_reassign_with_default)]
fn detect_view_roundtrip_preserves_every_field() {
    let mut cfg = DetectViewCfg::default();
    cfg.size = DETECT_SIZE_LARGE;
    cfg.delta_decimals = 0;
    cfg.show_add_to_chart = true;
    cfg.mini.w = 77;
    cfg.mini.h = 33;
    cfg.mini.chart = DetectChart::Line;
    cfg.mini.rail_w = 5;
    cfg.mini.rail_grad = 61;
    cfg.medium.chart = DetectChart::None;
    for (i, slot) in cfg.large.slots.iter_mut().enumerate() {
        slot.field = DetectField::ALL[i % DetectField::ALL.len()];
        slot.over = i % 2 == 0;
        slot.right = i % 3 == 0;
        slot.below = i % 4 == 0;
    }

    // Shared format (Copy/Paste = one group).
    let text = cfg.to_share_string().expect("serialize");
    let back = DetectViewCfg::parse_share(&text).expect("parse");
    assert_eq!(cfg, back);

    // Entire file (including an empty group name, which is the window's default group).
    let mut file = DetectViewFile::default();
    file.set_group("", cfg);
    file.set_group("Группа 2", DetectViewCfg::default());
    let text = toml::to_string_pretty(&file).expect("serialize file");
    let back: DetectViewFile = toml::from_str(&text).expect("parse file");
    assert_eq!(back.group(""), cfg);
    assert_eq!(back.group("Группа 2"), DetectViewCfg::default());
    // Unknown group → default.
    assert_eq!(back.group("нет такой"), DetectViewCfg::default());
}

#[test]
fn paste_requires_a_card_size_table() {
    for text in [
        "",
        "size = 1",
        "[colors]\nw = 50",
        "mini = 3",
        "[medium]",
        "[medium]\nother = 1",
    ] {
        assert!(DetectViewCfg::parse_share(text).is_none());
    }
    assert_eq!(
        DetectViewCfg::parse_share("[mini]\nw = 50").unwrap().mini.w,
        50
    );
}

/// A partial entry (old/foreign file without new fields) is completed with defaults.
#[test]
fn detect_view_partial_toml_fills_defaults() {
    let cfg: DetectViewCfg =
        toml::from_str("size = 2\n[medium]\nw = 150\n").expect("partial parse");
    assert_eq!(cfg.size, DETECT_SIZE_LARGE);
    assert_eq!(cfg.medium.w, 150);
    // A file written before the setting existed keeps the historical feed: chart-routed detects
    // stay out of it until the operator asks for them.
    assert!(!cfg.show_add_to_chart);
    // Everything else comes from the defaults.
    assert_eq!(cfg.mini, DetectViewCfg::default().mini);
    assert_eq!(cfg.medium.h, DetectViewCfg::default().medium.h);
}

/// EVERY assignable field survives the share round trip, independent of how many slots a size has.
///
/// The round-trip test above walks slots, not variants, so it can only ever cover as many fields
/// as the largest size has slots — nine against ten fields today, and the gap grows with each
/// field added. A field that fails to serialize would silently read back as `None`, emptying the
/// slot the user configured.
#[test]
fn detect_view_roundtrip_preserves_every_assignable_field() {
    for field in DetectField::ALL {
        let mut cfg = DetectViewCfg::default();
        cfg.large.slots[0].field = field;
        let text = cfg.to_share_string().expect("serialize");
        let back = DetectViewCfg::parse_share(&text).expect("parse");
        assert_eq!(
            back.large.slots[0].field, field,
            "{field:?} lost in transit"
        );
    }
}

/// Mini is a 2×2 grid, medium a 2×3, and large a 3×3. Anything past large keeps the large grid.
///
/// Breakage: handing medium four slots, or an unknown size the mini grid, draws the wrong number
/// of fields on the card. The products are the grids named on `detect_slot_count`, not its arms.
#[test]
fn slot_count_follows_the_card_grid() {
    assert_eq!(detect_slot_count(DETECT_SIZE_MINI), 2 * 2);
    assert_eq!(detect_slot_count(DETECT_SIZE_MEDIUM), 2 * 3);
    assert_eq!(detect_slot_count(DETECT_SIZE_LARGE), 3 * 3);
    assert_eq!(detect_slot_count(DETECT_SIZE_LARGE + 1), 3 * 3);
}

/// The colored server rail is at most five pixels. Zero stays off; one past the cap does not grow.
///
/// Breakage: dropping the cap, or stopping a pixel early, paints the server color across the coin.
#[test]
fn rail_width_clamps_to_five_pixels() {
    let mut card = DetectSizeCfg {
        rail_w: 0,
        ..Default::default()
    };
    assert_eq!(card.rail_w_clamped(), 0);
    card.rail_w = 5;
    assert_eq!(card.rail_w_clamped(), 5);
    card.rail_w = 6;
    assert_eq!(card.rail_w_clamped(), 5);
}

/// The rail's gradient fade stops at the card's own width.
///
/// Breakage: forgetting the card width lets a stored gradient paint past the card.
#[test]
fn rail_gradient_clamps_to_the_card_width() {
    let mut card = DetectSizeCfg {
        w: 100,
        rail_grad: 0,
        ..Default::default()
    };
    assert_eq!(card.rail_grad_clamped(), 0);
    card.rail_grad = 100;
    assert_eq!(card.rail_grad_clamped(), 100);
    card.rail_grad = 101;
    assert_eq!(card.rail_grad_clamped(), 100);
}

/// The active size is mini, medium, or large. One past large stays large.
///
/// Breakage: clamping only as far as medium makes a stored large read as medium, and dropping the
/// clamp lets a corrupt size through to the card picker.
#[test]
fn card_size_clamps_to_large() {
    let mut cfg = DetectViewCfg {
        size: DETECT_SIZE_MINI,
        ..Default::default()
    };
    assert_eq!(cfg.size_clamped(), DETECT_SIZE_MINI);
    cfg.size = DETECT_SIZE_MEDIUM;
    assert_eq!(cfg.size_clamped(), DETECT_SIZE_MEDIUM);
    cfg.size = DETECT_SIZE_LARGE;
    assert_eq!(cfg.size_clamped(), DETECT_SIZE_LARGE);
    cfg.size = DETECT_SIZE_LARGE + 1;
    assert_eq!(cfg.size_clamped(), DETECT_SIZE_LARGE);
}

/// Delta figures show at most two decimal places. Zero stays a whole number.
///
/// Breakage: a cap of one hides a second place the user stored, and no cap prints a third.
#[test]
fn delta_decimals_clamp_to_two_places() {
    let mut cfg = DetectViewCfg {
        delta_decimals: 0,
        ..Default::default()
    };
    assert_eq!(cfg.delta_decimals_clamped(), 0);
    cfg.delta_decimals = 2;
    assert_eq!(cfg.delta_decimals_clamped(), 2);
    cfg.delta_decimals = 3;
    assert_eq!(cfg.delta_decimals_clamped(), 2);
}

/// Chart-routed detects join the feed only for the group that asked, including the unnamed default
/// group. A neighbour's flag, and a group that was never stored, stay out.
///
/// Breakage: reading any group's flag, or treating the empty name as "missing", either hides the
/// window-default group's detects or shows another group's.
#[test]
fn add_to_chart_follows_only_the_named_group() {
    let empty = DetectViewFile::default();
    assert!(!empty.shows_add_to_chart(""));
    assert!(!empty.shows_add_to_chart("alpha"));

    let opted_in = DetectViewCfg {
        show_add_to_chart: true,
        ..Default::default()
    };
    let mut file = DetectViewFile::default();
    file.set_group("alpha", opted_in);
    assert!(file.shows_add_to_chart("alpha"));
    assert!(!file.shows_add_to_chart("beta"));
    assert!(!file.shows_add_to_chart(""));

    let window_default = DetectViewCfg {
        show_add_to_chart: true,
        ..Default::default()
    };
    file.set_group("", window_default);
    assert!(file.shows_add_to_chart(""));
    assert!(!file.shows_add_to_chart("beta"));
}

/// The two volume fields sit immediately before the deltas in the slot menu, as in the Screener.
///
/// Breakage: appending them after `Strategy`, or in place of the deltas, moves the choice away
/// from where the trader asked for it.
#[test]
fn volume_fields_sit_right_before_the_deltas() {
    use DetectField as F;
    assert_eq!(
        DetectField::ALL,
        [
            F::None,
            F::Coin,
            F::Time,
            F::Badge,
            F::Core,
            F::Vol24h,
            F::Vol1h,
            F::Delta24h,
            F::Delta1h,
            F::Exchange,
            F::ExchangeKind,
            F::Strategy,
        ]
    );
}

/// A layout saved before the volume fields existed loads every slot unchanged, and the factory
/// layout still offers no volume slot.
///
/// Breakage: renaming an existing variant's wire name (a reordered `rename_all`, a new explicit
/// rename) empties the slots of every saved layout; a factory slot turned to volume changes what
/// every new install shows.
#[test]
fn old_saved_layouts_keep_their_slots_and_the_factory_has_no_volume() {
    #[derive(serde::Deserialize)]
    struct Wire {
        field: DetectField,
    }
    for (wire, field) in [
        ("none", DetectField::None),
        ("coin", DetectField::Coin),
        ("time", DetectField::Time),
        ("badge", DetectField::Badge),
        ("core", DetectField::Core),
        ("delta24h", DetectField::Delta24h),
        ("delta1h", DetectField::Delta1h),
        ("exchange", DetectField::Exchange),
        ("exchange_kind", DetectField::ExchangeKind),
        ("strategy", DetectField::Strategy),
    ] {
        let back: Wire = toml::from_str(&format!("field = \"{wire}\"")).expect("old wire name");
        assert_eq!(back.field, field, "{wire} no longer loads");
    }
    let cfg = DetectViewCfg::default();
    for scfg in [&cfg.mini, &cfg.medium, &cfg.large] {
        assert!(
            scfg.slots
                .iter()
                .all(|s| !matches!(s.field, DetectField::Vol24h | DetectField::Vol1h)),
            "a factory slot shows a volume"
        );
    }
}
