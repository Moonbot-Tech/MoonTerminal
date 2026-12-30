//! Persistence, lenient-decoding, and UID high-water regressions for workspace layout fields.

use crate::config::ProfileAge;

use super::*;

/// A saved mini chart must reopen on the same asset without changing other groups.
#[test]
fn btc_mini_choice_survives_a_layout_restart() {
    let layout: WindowLayout =
        toml::from_str("[mini_coin_by_group]\nA = 'ETH'\nB = 'BTC'").expect("saved layout");
    let saved = toml::to_string(&layout).expect("save");
    let restored: toml::Value = toml::from_str(&saved).expect("restart");
    assert_eq!(restored["mini_coin_by_group"]["A"].as_str(), Some("ETH"));
    assert_eq!(restored["mini_coin_by_group"]["B"].as_str(), Some("BTC"));
    let bad: WindowLayout = toml::from_str("mini_coin_by_group = 7\nscreener_columns = ['test']")
        .expect("isolate a bad mini chart preference");
    assert_eq!(bad.screener_columns.expect("sibling"), ["test"]);
}

/// An upgrade shows all venues. Turning every known one off survives a restart and does
/// not suppress a new venue, even when an old one is absent during discovery.
#[test]
fn exchange_books_keep_global_order_and_explicit_empty_selection() {
    let a = VenueKey {
        exchange: "1:0".into(),
        spot: true,
    };
    let venue = crate::venue::CoreVenue::identify(13, "EX-XX", None);
    let b = VenueKey {
        exchange: format!("{}:{}", venue.id.code, venue.id.dex),
        spot: false,
    };
    let c = VenueKey {
        exchange: "2:3".into(),
        spot: false,
    };
    let mut layout: WindowLayout = toml::from_str("").expect("old layout");
    assert!(layout.book_venues.is_none());
    layout.book_venues = Some(BookVenues {
        order: vec![b.clone(), a.clone()],
        off: vec![a.clone(), b.clone()],
        captions: vec![BookVenueCaption {
            key: b.clone(),
            caption: crate::venue::caption::WireCaption::capture(&venue).expect("DEX name"),
        }],
    });
    let text = toml::to_string(&layout).expect("save");
    let restored: WindowLayout = toml::from_str(&text).expect("restart");
    let mut prefs = restored.book_venues.expect("explicit choice");
    assert_eq!(prefs.captions[0].key, b);
    assert_eq!(prefs.captions[0].caption.restore(venue.id), venue);
    assert!(prefs.order.iter().all(|key| prefs.off.contains(key)));
    assert!(prefs.discover([c.clone(), a.clone()]));
    assert!(!prefs.discover([b.clone(), c.clone()]));
    assert_eq!(prefs.order, [b, a, c.clone()]);
    assert!(!prefs.off.contains(&c));
    let bad: WindowLayout =
        toml::from_str("book_venues = 7\nscreener_columns = ['test']").expect("isolated damage");
    assert_eq!(bad.screener_columns.expect("sibling"), ["test"]);
    assert!(bad.book_venues.is_none());
}

/// A core picked in a column belongs to its group, survives a restart and leaves the list of
/// exchanges untouched. Damage to the picks costs only the picks.
#[test]
fn exchange_books_keep_the_picked_core_of_each_group() {
    let venue = |exchange: &str| VenueKey {
        exchange: exchange.into(),
        spot: false,
    };
    let mut layout: WindowLayout = toml::from_str("").expect("old layout");
    assert!(layout.book_cores("A").is_empty());
    layout.set_book_core("A", venue("1:0"), 7);
    layout.set_book_core("A", venue("2:0"), 8);
    layout.set_book_core("A", venue("1:0"), 9);
    layout.set_book_core("B", venue("1:0"), 7);
    let text = toml::to_string(&layout).expect("save");
    let restored: WindowLayout = toml::from_str(&text).expect("restart");
    let picks = |group| -> Vec<_> {
        restored
            .book_cores(group)
            .iter()
            .map(|pick| (pick.venue.exchange.as_str(), pick.core_uid))
            .collect()
    };
    assert_eq!(picks("A"), [("1:0", 9), ("2:0", 8)]);
    assert_eq!(picks("B"), [("1:0", 7)]);
    // A deleted core's uid issued again would hand its column to a core nobody picked.
    assert_eq!(restored.max_core_uid(), Some(9));
    assert!(restored.book_venues.is_none(), "a pick froze the order");
    let bad: WindowLayout =
        toml::from_str("book_cores_by_group = 7\nscreener_columns = ['test']").expect("damage");
    assert_eq!(bad.screener_columns.expect("sibling"), ["test"]);
    assert!(bad.book_cores_by_group.is_empty());
}

/// Missing zones follow the shipped widths and explicit global or per-kind widths survive loading.
#[test]
fn candle_zone_defaults_preserve_explicit_saved_views() {
    use crate::config::chart_defaults::ChartTabKind;

    for (text, expected) in [
        ("", (65535, 65535)),
        ("[candle_view]\n", (65535, 65535)),
        (
            "[candle_view]\ntrade_candles = 0\nhide_candles = 0\n",
            (0, 0),
        ),
        (
            "[candle_view]\ntrade_candles = 12\nhide_candles = 7\n",
            (12, 7),
        ),
    ] {
        let layout: WindowLayout = toml::from_str(text).expect("layout loads");
        let saved = toml::to_string(&layout).expect("layout saves");
        let reloaded: WindowLayout = toml::from_str(&saved).expect("saved layout loads");
        for layout in [layout, reloaded] {
            for kind in ChartTabKind::ALL {
                let cfg = layout.candle_view_for(kind);
                assert_eq!((cfg.trade_candles, cfg.hide_candles), expected);
            }
        }
    }
    let layout: WindowLayout = toml::from_str(
        "[chart_defaults_addto.candle_view]\ntrade_candles = 9\nhide_candles = 0\n\
         [chart_defaults_trade.candle_view]\ntrade_candles = 3\nhide_candles = 2\n",
    )
    .expect("per-kind saved views load");
    let detached = layout.candle_view_for(ChartTabKind::AddTo);
    assert_eq!((detached.trade_candles, detached.hide_candles), (9, 0));
    let trade = layout.candle_view_for(ChartTabKind::Trade);
    assert_eq!((trade.trade_candles, trade.hide_candles), (3, 2));
}

/// Construct saved placement without involving platform window state.
fn restore_fixture(x: i32, y: i32, w: u32, h: u32) -> GeomRect {
    GeomRect {
        x,
        y,
        w,
        h,
        maximized: false,
        fullscreen: false,
        display_uuid: None,
    }
}

/// Removing the reachability branch pins migrated windows to an edge instead of their fallback.
#[test]
fn restored_window_off_every_display_uses_fallback() {
    let work = ScreenRect {
        x: 0.0,
        y: 40.0,
        w: 1920.0,
        h: 1040.0,
    };
    let fallback = first_run_window_rect(work, 520.0, 340.0);
    let actual =
        restore_fixture(4000, 100, 2560, 1440).restored_on(&[(0, 0, 1920, 1080)], work, fallback);
    assert_eq!(
        (actual.x, actual.y, actual.w, actual.h),
        (240, 170, 1440, 780)
    );
}

/// Removing origin clamping leaves a title bar off-screen when only the right half is visible.
#[test]
fn restored_window_partial_overlap_fits_work_area() {
    let work = ScreenRect {
        x: -1920.0,
        y: 40.0,
        w: 1920.0,
        h: 1040.0,
    };
    let actual =
        restore_fixture(-2320, -100, 800, 600).restored_on(&[(-1920, 0, 1920, 1080)], work, work);
    assert_eq!(
        (actual.x, actual.y, actual.w, actual.h),
        (-1920, 40, 800, 600)
    );
}

/// Removing size clamping leaves controls outside a smaller screen despite ample overlap.
#[test]
fn restored_window_oversized_but_reachable_shrinks() {
    let work = ScreenRect {
        x: 0.0,
        y: 40.0,
        w: 1920.0,
        h: 1040.0,
    };
    let actual =
        restore_fixture(100, 100, 2560, 1440).restored_on(&[(0, 0, 1920, 1080)], work, work);
    assert_eq!(
        (actual.x, actual.y, actual.w, actual.h),
        (0, 40, 1920, 1040)
    );
}

/// Always using fallback or rejecting negative origins would lose valid saved monitor placement.
#[test]
fn restored_window_reachable_and_contained_is_unchanged() {
    let work = ScreenRect {
        x: -1920.0,
        y: 40.0,
        w: 1920.0,
        h: 1040.0,
    };
    let saved = restore_fixture(-1700, 100, 800, 600);
    let actual = saved.restored_on(&[(-1920, 0, 1920, 1080)], work, work);
    assert!(actual == saved);
}

/// Rebuilding fallback geometry with default flags silently unmaximizes migrated windows.
#[test]
fn restored_window_fallback_preserves_state_and_display_identity() {
    let work = ScreenRect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 800.0,
    };
    let fallback = ScreenRect {
        x: 100.0,
        y: 80.0,
        w: 700.0,
        h: 500.0,
    };
    for (maximized, fullscreen) in [(true, false), (false, true), (true, true)] {
        let saved = GeomRect {
            maximized,
            fullscreen,
            display_uuid: Some(uuid::Uuid::nil()),
            ..restore_fixture(5000, 5000, 1200, 900)
        };
        let actual = saved.restored_on(&[(0, 0, 1000, 800)], work, fallback);
        assert_eq!(
            (actual.x, actual.y, actual.w, actual.h),
            (100, 80, 700, 500)
        );
        assert_eq!(
            (actual.maximized, actual.fullscreen, actual.display_uuid),
            (maximized, fullscreen, Some(uuid::Uuid::nil()))
        );
    }
}

/// Changing the overlap threshold admits an ungrabbable sliver; clamping must honor UUID selection.
#[test]
fn restored_window_overlap_threshold_and_chosen_monitor_are_respected() {
    let work = ScreenRect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 800.0,
    };
    let fallback = ScreenRect {
        x: 100.0,
        y: 80.0,
        w: 700.0,
        h: 500.0,
    };
    for (y, expected_y) in [(770, 770), (771, 80)] {
        let actual =
            restore_fixture(800, y, 200, 30).restored_on(&[(0, 0, 1000, 800)], work, fallback);
        assert_eq!(actual.y, expected_y);
    }
    let actual = restore_fixture(-800, 100, 600, 400).restored_on(
        &[(-1000, 0, 1000, 800), (0, 0, 1000, 800)],
        work,
        fallback,
    );
    assert_eq!((actual.x, actual.y, actual.w, actual.h), (0, 100, 600, 400));
}

/// A saved window belongs to the monitor it covers most, not to the one holding its top-left corner.
///
/// The layout is a real one: a 125% primary (logical 2752x1152) under three 100% monitors. A chart
/// window saved four pixels above the top of the middle-right monitor has its corner on no display
/// at all; choosing by that corner reopened it on the primary. Reverting to a corner test, or
/// picking the first display touched rather than the most covered, fails here.
#[test]
fn saved_window_is_assigned_to_the_display_it_covers_most() {
    let displays = [
        (0, 0, 2752, 1152),
        (2410, -806, 1280, 800),
        (1130, -800, 1280, 800),
        (-150, -811, 1280, 800),
    ];
    // Corner above every display, body on the second.
    assert_eq!(
        most_covered_display((2835, -810, 429, 801), &displays),
        Some(1)
    );
    // Straddling the primary and the third monitor: the larger share wins, whichever comes first.
    assert_eq!(
        most_covered_display((1500, -700, 400, 800), &displays),
        Some(2)
    );
    assert_eq!(
        most_covered_display((1500, -100, 400, 800), &displays),
        Some(0)
    );
    // Off every display: no answer, so the caller falls back to the owner window.
    assert_eq!(
        most_covered_display((9000, 9000, 400, 300), &displays),
        None
    );
}

/// `config/layout/first_run.rs:first_run_workspace_mode` seeds MANUAL (Classic) for a brand-new
/// profile only — the developer's decision of 19.12 — and must not collapse to `stored.or(..)`:
/// a first run that already stored Auto keeps it, and an established profile is never rewritten.
#[test]
fn only_a_new_profile_without_a_workspace_mode_is_seeded_manual() {
    let cases = [
        (ProfileAge::FirstRun, None, Some(WorkspaceMode::Classic)),
        (ProfileAge::FirstRun, Some(WorkspaceMode::AutoTrading), None),
        (ProfileAge::FirstRun, Some(WorkspaceMode::Classic), None),
        (ProfileAge::Established, None, None),
        (
            ProfileAge::Established,
            Some(WorkspaceMode::AutoTrading),
            None,
        ),
    ];

    for (age, stored, expected) in cases {
        assert_eq!(
            first_run_workspace_mode(age, stored),
            expected,
            "{age:?} with {stored:?} must seed MANUAL only for a new profile with nothing stored"
        );
    }
}

/// First-run defaults must survive startup without disabling carry-over for an established profile.
#[test]
fn only_a_new_profile_skips_the_legacy_button_carry_over() {
    for (age, migrated) in [
        (ProfileAge::FirstRun, true),
        (ProfileAge::Established, false),
    ] {
        let mut layout = WindowLayout::default();
        layout.apply_profile_defaults(age);
        assert_eq!(layout.chart_action_buttons_migrated, migrated);
        assert_eq!(layout.chart_labels, chart_labels::ChartLabelsCfg::default());
    }
}

/// Seeding every load would hide the last trade on upgrade or undo an explicit opt-in.
#[test]
fn only_a_new_profile_starts_without_the_last_trade_in_profit_monitor() {
    crate::config::tests::in_test_profile(|| {
        let established = WindowLayout::load(ProfileAge::Established);
        assert_eq!(established.profit_monitor_last_trade, None);

        let mut layout = WindowLayout::load(ProfileAge::FirstRun);
        assert!(layout.is_first_run_profile());
        assert_eq!(layout.profit_monitor_last_trade, Some(false));
        assert!(layout.save());
        let restored = WindowLayout::load(ProfileAge::Established);
        assert_eq!(restored.profit_monitor_last_trade, Some(false));

        layout.profit_monitor_last_trade = Some(true);
        assert!(layout.save());
        let opted_in = WindowLayout::load(ProfileAge::FirstRun);
        assert_eq!(opted_in.profit_monitor_last_trade, Some(true));
    });
}

/// `layout.rs:ChartGraphicsCfg` must keep its shipped defaults and salvage a single malformed
/// field; replacing its lenient reader can reset chart settings or discard the surrounding layout.
#[test]
fn chart_graphics_defaults_and_malformed_field_preserve_layout() {
    let empty: WindowLayout = toml::from_str("").expect("an empty layout must load");
    assert_eq!(
        empty.chart_graphics.trade_history_style,
        TradeHistoryStyle::Marks,
        "a file written before the style existed keeps its arrows"
    );
    assert!(empty.chart_graphics.hide_closed_sell_line);
    assert!(empty.chart_graphics.show_real_trades);
    assert!(empty.chart_graphics.show_emulator_trades);
    assert!(!empty.chart_graphics.hide_order_move_history);
    assert_eq!(empty.chart_graphics.trade_arrow_scale, 1.3);
    assert_eq!(ChartGraphicsCfg::default().trade_arrow_scale, 1.3);
    assert_eq!(empty.chart_graphics.connector_thickness_px, 3.0);
    let missing_arrow: WindowLayout =
        toml::from_str("[chart_graphics]\nconnector_thickness_px = 2.0\n")
            .expect("a graphics table without an arrow scale must load");
    assert_eq!(missing_arrow.chart_graphics.trade_arrow_scale, 1.3);
    assert_eq!(missing_arrow.chart_graphics.connector_thickness_px, 2.0);
    assert!(
        !empty.chart_graphics.candle_volume_labels_over,
        "a file written before the switch keeps its captions above the band"
    );

    let doc = "analytics_period = \"p-cur-month\"\n\
               [chart_graphics]\n\
               trade_arrow_scale = 1.5\n\
               connector_thickness_px = 3.0\n\
               show_real_trades = \"yes\"\n\
               show_emulator_trades = false\n\
               hide_closed_sell_line = false\n\
               hide_order_move_history = \"not-a-bool\"\n\
               trade_history_style = \"holograms\"\n\
               candle_volume_labels_over = \"maybe\"\n";
    let decoded: WindowLayout = toml::from_str(doc)
        .expect("one malformed chart-graphics field must not reject the layout document");
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert_eq!(decoded.chart_graphics.trade_arrow_scale, 1.5);
    assert_eq!(decoded.chart_graphics.connector_thickness_px, 3.0);
    let malformed_arrow: WindowLayout = toml::from_str(
        "[chart_graphics]\ntrade_arrow_scale = \"larger\"\nconnector_thickness_px = 3.0\n",
    )
    .expect("a malformed arrow scale must not reject the layout document");
    assert_eq!(malformed_arrow.chart_graphics.trade_arrow_scale, 1.3);
    assert_eq!(malformed_arrow.chart_graphics.connector_thickness_px, 3.0);
    assert!(
        decoded.chart_graphics.show_real_trades,
        "the malformed bool must fall back to its documented default"
    );
    assert!(!decoded.chart_graphics.show_emulator_trades);
    assert!(!decoded.chart_graphics.hide_closed_sell_line);
    assert!(
        !decoded.chart_graphics.hide_order_move_history,
        "a malformed opt-in history preference must preserve its false default"
    );
    assert!(
        !decoded.chart_graphics.candle_volume_labels_over,
        "a malformed captions-over-volume switch must fall back to above"
    );
    assert_eq!(
        decoded.chart_graphics.trade_history_style,
        TradeHistoryStyle::Marks,
        "a spelling this build does not know reads as arrows"
    );
    let lines: WindowLayout =
        toml::from_str("[chart_graphics]\ntrade_history_style = \"moonbot-lines\"\n").unwrap();
    assert_eq!(
        lines.chart_graphics.trade_history_style,
        TradeHistoryStyle::MoonbotLines
    );
}

/// Fresh and empty graphics use the same defaults, and explicit older values survive decoding.
#[test]
fn sparse_chart_graphics_use_the_new_defaults_without_rewriting_saved_values() {
    let default = ChartGraphicsCfg::default();
    let empty: ChartGraphicsCfg = toml::from_str("").expect("an empty graphics table loads");
    for cfg in [default, empty] {
        assert_eq!(cfg.connector_thickness_px, 3.0);
        assert_eq!(cfg.candle_volume_height, 0.10);
        assert!(!cfg.mark_price_line);
        // The current-price level (#1497) is opt-in: a profile saved before it gains no line.
        assert!(!cfg.price_level_line);
        assert!(!cfg.liquidations);
    }
    let stored: ChartGraphicsCfg = toml::from_str(
        "connector_thickness_px = 2.0\ncandle_volume_height = 0.18\n\
         mark_price_line = true\nprice_level_line = true\nliquidations = true\n",
    )
    .expect("explicit values load");
    assert_eq!(stored.connector_thickness_px, 2.0);
    assert_eq!(stored.candle_volume_height, 0.18);
    assert!(stored.mark_price_line);
    assert!(stored.price_level_line);
    assert!(stored.liquidations);
    // A hand-typed value of the wrong type falls back to off without resetting its neighbours.
    let typo: ChartGraphicsCfg =
        toml::from_str("price_level_line = \"yes\"\nmark_price_line = true\n")
            .expect("a malformed flag must not reject the block");
    assert!(!typo.price_level_line);
    assert!(typo.mark_price_line);
}

/// The level's caption ships on for a profile saved before it existed, a stored choice — `none`
/// above all — survives a reload, and a home from a newer build costs only the caption.
#[test]
fn price_level_caption_defaults_right_and_keeps_a_stored_choice() {
    let old: ChartGraphicsCfg =
        toml::from_str("price_level_line = true\n").expect("a pre-caption profile loads");
    assert_eq!(old.price_level_label, PriceLevelLabel::Right);
    let off: ChartGraphicsCfg =
        toml::from_str("price_level_label = \"none\"\n").expect("a stored home loads");
    assert_eq!(off.price_level_label, PriceLevelLabel::None);
    let saved = toml::to_string(&ChartGraphicsCfg {
        price_level_label: PriceLevelLabel::Axis,
        ..ChartGraphicsCfg::default()
    })
    .expect("graphics serialize");
    let back: ChartGraphicsCfg = toml::from_str(&saved).expect("graphics round-trip");
    assert_eq!(back.price_level_label, PriceLevelLabel::Axis);
    let newer: ChartGraphicsCfg =
        toml::from_str("price_level_label = \"ticker\"\nmark_price_line = true\n")
            .expect("an unknown home must not reject the block");
    assert_eq!(newer.price_level_label, PriceLevelLabel::Right);
    assert!(newer.mark_price_line);
}

/// Dropping the legacy-opacity migration would leave an old tab drawing at 34%, while migrating
/// neighbours would silently rewrite a hand-edited choice.
#[test]
fn trade_volume_alpha_migrates_only_the_legacy_default() {
    for (stored, expected) in [(0.34, 0.35), (0.33, 0.33), (0.36, 0.36)] {
        let json = format!(r#"{{"trade_volume_alpha":{stored}}}"#);
        let decoded: ChartGraphicsCfg =
            serde_json::from_str(&json).expect("stored per-trade opacity must load");
        assert_eq!(
            decoded.trade_volume_alpha, expected,
            "stored value {stored}"
        );
    }
}

/// The ladder highlight's own colour stays unset in a file written before it, survives both stores
/// once picked, and reads a malformed value as unset instead of dropping the block.
///
/// Breakage: a concrete serde default would freeze today's dark-theme amber into every upgraded
/// tab, so a light theme or a recoloured price line would see its digits jump; a strict reader
/// would reset the whole chart-graphics block over one hand-edited colour; serializing `None` as
/// a value would make TOML refuse to write the layout at all.
#[test]
fn ladder_big_color_stays_unset_until_picked_and_reads_leniently() {
    let empty: WindowLayout = toml::from_str("").expect("an empty layout must load");
    assert_eq!(empty.chart_graphics.ladder_big_color, None);

    let picked = ChartGraphicsCfg {
        ladder_big_color: Some([12, 200, 99]),
        ..ChartGraphicsCfg::default()
    };
    let json: ChartGraphicsCfg =
        serde_json::from_str(&serde_json::to_string(&picked).unwrap()).unwrap();
    assert_eq!(json.ladder_big_color, Some([12, 200, 99]), "charts.json");
    let toml_back: ChartGraphicsCfg = toml::from_str(&toml::to_string(&picked).unwrap()).unwrap();
    assert_eq!(
        toml_back.ladder_big_color,
        Some([12, 200, 99]),
        "layout.toml"
    );
    let unset = toml::to_string(&ChartGraphicsCfg::default()).expect("an unset colour must write");
    assert!(!unset.contains("ladder_big_color"));

    let bad: WindowLayout =
        toml::from_str("[chart_graphics]\nladder_big_pct = 75\nladder_big_color = \"amber\"\n")
            .expect("a malformed colour must not reject the layout");
    assert_eq!(bad.chart_graphics.ladder_big_color, None);
    assert_eq!(bad.chart_graphics.ladder_big_pct, 75);
}

/// The horizontal-volume fields load from a file written before them, round-trip their side
/// spelling, and salvage a malformed one without dropping the rest of the block.
///
/// Breakage: a file from an older build has none of these keys, and a stricter reader would
/// reset the user's whole chart-graphics block to defaults; an unknown side spelling from a newer
/// build would do the same to a file that is otherwise fine.
#[test]
fn hvol_fields_default_round_trip_and_read_leniently() {
    let empty: WindowLayout = toml::from_str("").expect("an empty layout must load");
    assert!(!empty.chart_graphics.hvol_enabled);
    assert_eq!(empty.chart_graphics.hvol_tf_s, 0, "Auto");
    assert_eq!(empty.chart_graphics.hvol_side, HvolSide::Right);
    assert!(!empty.chart_graphics.hvol_stacked);
    assert!(!empty.chart_graphics.hvol_overlay);
    assert!(!empty.chart_graphics.hvol_hide_captions);

    let doc = "[chart_graphics]
               hvol_enabled = true
               hvol_tf_s = 3600
               hvol_side = \"left-transparent\"
               hvol_width = 0.3
               hvol_stacked = true
               hvol_overlay = true
               hvol_hide_captions = true
";
    let decoded: WindowLayout = toml::from_str(doc).expect("the hvol block must load");
    assert!(decoded.chart_graphics.hvol_enabled);
    assert_eq!(decoded.chart_graphics.hvol_tf_s, 3600);
    assert_eq!(decoded.chart_graphics.hvol_side, HvolSide::LeftTransparent);
    assert!(decoded.chart_graphics.hvol_side.is_left());
    assert!(decoded.chart_graphics.hvol_side.is_transparent());
    assert_eq!(decoded.chart_graphics.hvol_width, 0.3);
    assert!(decoded.chart_graphics.hvol_stacked);
    assert!(decoded.chart_graphics.hvol_overlay);
    assert!(decoded.chart_graphics.hvol_hide_captions);
    let written = toml::to_string(&decoded.chart_graphics).expect("serializes");
    assert!(
        written.contains("hvol_side = \"left-transparent\""),
        "kebab-case spelling on disk: {written}"
    );

    let doc = "[chart_graphics]
               hvol_enabled = \"maybe\"
               hvol_tf_s = \"soon\"
               hvol_side = \"upside-down\"
               hvol_price_frame_pct = \"wide\"
               hvol_stacked = true
";
    let decoded: WindowLayout =
        toml::from_str(doc).expect("malformed hvol fields must not reject the layout document");
    assert!(!decoded.chart_graphics.hvol_enabled);
    assert_eq!(decoded.chart_graphics.hvol_tf_s, 0);
    assert_eq!(decoded.chart_graphics.hvol_side, HvolSide::Right);
    assert_eq!(decoded.chart_graphics.hvol_price_frame_pct, 0.1);
    assert!(
        decoded.chart_graphics.hvol_stacked,
        "the well-formed neighbour of a malformed field survives"
    );
}

/// Protects all workspace maps as a restart-stable, backwards-compatible layout contract.
///
/// Plausible breakage: marking a map as skipped/default-only makes a saved Auto workspace silently
/// return to Classic, Overview, or Report after restart. Literal TOML is independent of the
/// serializer and therefore catches a matching encoder/decoder mistake.
#[test]
fn legacy_and_current_toml_restore_workspace_state() {
    let legacy: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("legacy layout must remain readable");
    assert_eq!(
        legacy
            .workspace_mode_by_group
            .get("desk")
            .copied()
            .unwrap_or_default(),
        WorkspaceMode::Classic
    );
    assert_eq!(legacy.auto_workspace_core_by_group.get("desk"), None);
    assert_eq!(legacy.auto_workspace_tab_by_group.get("desk"), None);

    let current = "analytics_period = \"p-cur-month\"\n\
                   [workspace_mode_by_group]\n\
                   desk = \"auto-trading\"\n\
                   [auto_workspace_core_by_group]\n\
                   desk = 73\n\
                   [auto_workspace_tab_by_group]\n\
                   desk = \"Assets\"\n";
    let decoded: WindowLayout =
        toml::from_str(current).expect("current workspace layout must load");
    assert_eq!(
        decoded.workspace_mode_by_group.get("desk"),
        Some(&WorkspaceMode::AutoTrading)
    );
    assert_eq!(decoded.auto_workspace_core_by_group.get("desk"), Some(&73));
    assert_eq!(
        decoded
            .auto_workspace_tab_by_group
            .get("desk")
            .map(String::as_str),
        Some("Assets")
    );

    let encoded = toml::to_string(&decoded).expect("workspace layout must serialize");
    assert!(encoded.contains("desk = \"auto-trading\""));
    assert!(encoded.contains("desk = \"Assets\""));
}

/// Protects the Auto selection as a durable UID high-water reference.
///
/// Plausible breakage: dropping this map from `WindowLayout::max_core_uid` allows a deleted core's
/// UID to be reused and binds the saved workspace selection to an unrelated server.
#[test]
fn workspace_core_contributes_to_uid_high_water_mark() {
    let mut layout = WindowLayout::default();
    layout
        .active_trade_core_by_group
        .insert("desk".to_string(), 11);
    layout
        .auto_workspace_core_by_group
        .insert("desk".to_string(), 97);

    assert_eq!(layout.max_core_uid(), Some(97));
}

/// Protects the rest of the schema-less layout from malformed workspace preferences.
///
/// Plausible breakage: replacing either lenient map reader with ordinary deserialization makes a
/// hand-edited wrong type reject every saved window position and column width in the document.
#[test]
fn malformed_workspace_fields_do_not_discard_other_layout() {
    for written in [
        "workspace_mode_by_group = 17",
        "workspace_mode_by_group = [\"auto-trading\"]",
        "auto_workspace_core_by_group = \"desk\"",
        "auto_workspace_core_by_group = [73]",
        "auto_workspace_tab_by_group = \"Report\"",
        "auto_workspace_tab_by_group = [\"Report\"]",
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert!(decoded.workspace_mode_by_group.is_empty());
        assert!(decoded.auto_workspace_core_by_group.is_empty());
        assert!(decoded.auto_workspace_tab_by_group.is_empty());
    }

    let unknown = "analytics_period = \"p-cur-month\"\n\
                   [workspace_mode_by_group]\n\
                   desk = \"future-preset\"\n";
    let decoded: WindowLayout = toml::from_str(unknown).expect("unknown mode must remain readable");
    assert_eq!(
        decoded.workspace_mode_by_group.get("desk"),
        Some(&WorkspaceMode::Classic)
    );
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
}

/// Protects the global Auto rail width as a lenient, bounded restart preference.
///
/// Plausible breakage: replacing the custom decoder with ordinary `f32` deserialization makes a
/// quoted or malformed width discard every saved window position, while omitting the clamp can
/// restore a rail that consumes the complete workspace.
#[test]
fn auto_workspace_rail_width_defaults_decodes_and_clamps() {
    let legacy: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("legacy layout must remain readable");
    // The accepted UX contract is independent of the production default constant.
    assert_eq!(legacy.auto_workspace_rail_width(), 340.0);

    for (written, expected) in [
        ("480.5", 480.5),
        ("\"300\"", 300.0),
        ("1", 52.0),
        ("900", 560.0),
        ("\"wide\"", 340.0),
        ("true", 340.0),
    ] {
        let doc =
            format!("analytics_period = \"p-cur-month\"\nauto_workspace_rail_width = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert_eq!(decoded.auto_workspace_rail_width(), expected);
    }
}

/// Protects the folded Auto rail headings as an optional, lenient, round-tripping preference.
///
/// Plausible breakage: dropping `#[serde(default)]` makes every layout written before the fold
/// existed fail to parse (every saved window position lost); replacing the lenient decoder with a
/// plain set makes one hand-edited wrong shape do the same; dropping `skip_serializing_if` writes
/// an empty key into every file; a lossy encoding loses a folded heading across a restart.
#[test]
fn auto_workspace_rail_folded_defaults_decodes_and_round_trips() {
    // The neighbouring keys of a real pre-fold layout, verbatim in shape: the rail's own
    // preferences and width were already there, the fold key was not.
    let legacy: WindowLayout = toml::from_str(
        "analytics_period = \"p-cur-month\"\nauto_workspace_rail_width = 340.0\n\
         workspace_rail_group_by_server = true\nworkspace_rail_group_by_exchange = true\n\
         workspace_rail_exchange_controls = true\n\n[core_server_names]\n\
         \"192.0.2.14\" = \"Tokyo\"\n",
    )
    .expect("a layout written before the fold existed must still load");
    assert!(legacy.auto_workspace_rail_folded.is_empty());
    assert_eq!(legacy.workspace_rail_group_by_server, Some(true));
    assert_eq!(legacy.core_server_names.len(), 1);

    for written in ["\"server/192.0.2.14\"", "7", "[1, 2]", "{ a = 1 }"] {
        let doc =
            format!("analytics_period = \"p-cur-month\"\nauto_workspace_rail_folded = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert!(decoded.auto_workspace_rail_folded.is_empty(), "{written}");
    }

    let mut layout = WindowLayout::default();
    let empty = toml::to_string(&layout).expect("default layout serializes");
    assert!(!empty.contains("auto_workspace_rail_folded"));
    layout
        .auto_workspace_rail_folded
        .insert("server/192.0.2.14/exchange/4-0".to_string());
    layout
        .auto_workspace_rail_folded
        .insert("exchange/unknown".to_string());
    let written = toml::to_string(&layout).expect("folded layout serializes");
    let read: WindowLayout = toml::from_str(&written).expect("folded layout reads back");
    assert_eq!(
        read.auto_workspace_rail_folded
            .into_iter()
            .collect::<Vec<_>>(),
        ["exchange/unknown", "server/192.0.2.14/exchange/4-0"]
    );
}

/// `config/layout/bounds.rs:clamp_strategies_tree_text_step` and
/// `layout/serde_compat.rs:de_strategies_tree_text_step` must salvage one malformed text-step
/// field, round it, and keep it within the stepper range; removing the custom decoder, clamp, or
/// rounding would reset every unrelated saved window position after the next launch.
#[test]
fn strategies_tree_text_step_preserves_layout_and_normalizes_hand_edits() {
    let absent: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("a legacy layout without the new preference must load");
    assert_eq!(absent.analytics_period.as_deref(), Some("p-cur-month"));
    assert_eq!(absent.strategies_tree_text_step(), 0.0);

    for (written, expected) in [
        ("\"3\"", 3.0),
        ("1.5", 2.0),
        ("-3", 0.0),
        ("99", 4.0),
        ("nan", 0.0),
        ("\"wide\"", 0.0),
        ("true", 0.0),
        ("{ }", 0.0),
        ("[0]", 0.0),
    ] {
        let doc =
            format!("analytics_period = \"p-cur-month\"\nstrategies_tree_text_step = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert_eq!(
            decoded.strategies_tree_text_step(),
            expected,
            "{written} must normalize to the supported whole-number step"
        );
    }
}

/// `layout.rs:WindowLayout::strategies_formula_helper` (#1524) must read a layout written before
/// the key existed as `None`, and a malformed hand edit as `None` too; dropping `#[serde(default)]`
/// or the lenient decoder would reject the whole document and reset every saved window position.
#[test]
fn strategies_formula_helper_loads_from_old_and_hand_edited_layouts() {
    let old = "analytics_period = \"p-cur-month\"\n\
               strategies_group_by_venue = true\n\
               strategies_human_labels = true\n\
               strategies_compact_badge = false\n";
    let decoded: WindowLayout =
        toml::from_str(old).expect("a layout written before the formula-helper key must load");
    assert_eq!(decoded.strategies_formula_helper, None);
    assert_eq!(decoded.strategies_compact_badge, Some(false));
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));

    for (written, expected) in [
        ("true", Some(true)),
        ("false", Some(false)),
        ("\"yes\"", None),
        ("1", None),
    ] {
        let doc = format!("{old}strategies_formula_helper = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.strategies_formula_helper, expected, "{written}");
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    }

    let stored = WindowLayout {
        strategies_formula_helper: Some(true),
        ..WindowLayout::default()
    };
    let saved = toml::to_string(&stored).expect("layout saves");
    let reloaded: WindowLayout = toml::from_str(&saved).expect("saved layout loads");
    assert_eq!(reloaded.strategies_formula_helper, Some(true));
}

/// Protects `layout.rs:WindowLayout::max_core_uid` from dropping active Main-core references.
///
/// The plausible edit is folding only `header_ticker` into the high-water mark. A deleted core
/// selected in a Main header could then have its UID reissued, rebinding the saved group selection
/// to an unrelated new core after restart.
#[test]
fn active_trade_core_selection_raises_uid_floor() {
    let mut layout = WindowLayout {
        header_ticker: Some(HeaderTicker {
            core_uid: 7,
            market: "BTCUSDT".to_string(),
        }),
        ..WindowLayout::default()
    };
    layout
        .active_trade_core_by_group
        .insert("default".to_string(), 42);

    assert_eq!(layout.max_core_uid(), Some(42));
}

/// Protects `layout.rs:WindowLayout::max_core_uid` from dropping the recent-coins history.
///
/// The plausible edit is tidying the iterator chain and dropping the `.chain(self.recent_coins
/// ...)` link, reasoning the header ticker and active-trade selections already cover "referenced
/// UIDs". A core referenced only by a market it was once opened on (never pinned as the active
/// trade core or the header ticker) would then stop raising the high-water mark, letting a
/// deleted core's UID be reissued to a new server, which inherits the deleted core's trades and
/// P&L.
#[test]
fn recent_coins_history_also_raises_the_uid_floor() {
    let mut layout = WindowLayout {
        header_ticker: Some(HeaderTicker {
            core_uid: 3,
            market: "BTCUSDT".to_string(),
        }),
        ..WindowLayout::default()
    };
    layout
        .active_trade_core_by_group
        .insert("default".to_string(), 5);
    // Referenced ONLY here: a market opened once from the coin-search dropdown on a core that was
    // never made the header ticker or the active trade selection for any group.
    layout.recent_coins = Some(vec![HeaderTicker {
        core_uid: 99,
        market: "ETHUSDT".to_string(),
    }]);

    assert_eq!(layout.max_core_uid(), Some(99));
}

/// A hand-written tuner seed must never cost the user the rest of their layout.
///
/// `layout.toml` is one document with no schema version, so a field that rejects its stored value
/// discards EVERY other setting in the file and the next save writes those defaults back over it.
/// The seed is the field most likely to be edited by hand.
///
/// Breakage this pins: dropping `deserialize_with = "de_lenient_seed"` from
/// `layout.rs:analytics_tuner_seed`, or narrowing the helper to strings only. The bare number
/// below — the intuitive way to write a seed — would then fail the whole document, and the window
/// geometry asserted alongside it would come back as the default.
#[test]
fn a_hand_written_seed_cannot_discard_the_saved_layout() {
    // `analytics_period` stands in for the rest of the file: if the document is rejected, it is
    // the one that visibly reverts.
    for (written, expected) in [
        ("analytics_tuner_seed = \"123\"", Some("123")),
        // Bare integer: not a String, and the natural way to type a seed.
        ("analytics_tuner_seed = 123", Some("123")),
        // Beyond what a TOML integer holds, so it can only ever arrive as text.
        (
            "analytics_tuner_seed = \"18446744073709551615\"",
            Some("18446744073709551615"),
        ),
        // Shapes with no reading as a seed at all — accepted, then ignored.
        ("analytics_tuner_seed = true", None),
        ("analytics_tuner_seed = 1.5", None),
        ("analytics_tuner_seed = -1", None),
        ("analytics_tuner_seed = [1, 2]", None),
        ("", None),
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written:?} must not fail the whole document: {e}"));

        assert_eq!(
            decoded.analytics_tuner_seed.as_deref(),
            expected,
            "{written:?} was read as the wrong seed"
        );
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written:?} discarded a neighbouring setting"
        );
    }
}

/// The tuner's numeric search settings carry the same hazard as its seed, and the same guard.
///
/// Breakage this pins: dropping `deserialize_with = "de_lenient_u32"` from
/// `layout.rs:analytics_tuner_{iters,edges,train}`. A depth copied in as `"64"`, or a train share
/// written as the fraction `0.7` rather than a percentage, would fail the whole document — the
/// neighbouring setting asserted below would come back as the default, and the next save would
/// write that default over the user's real layout.
#[test]
fn a_hand_written_search_setting_cannot_discard_the_saved_layout() {
    for (written, iters, edges, train) in [
        ("analytics_tuner_iters = 200", Some(200), None, None),
        // Quoted, which is how a value arrives when copied out of another file.
        ("analytics_tuner_edges = \"64\"", None, Some(64), None),
        ("analytics_tuner_train = 70", None, None, Some(70)),
        // The intuitive mistake: a SHARE where a percentage is stored.
        ("analytics_tuner_train = 0.7", None, None, None),
        // Shapes with no reading as a count at all — accepted, then ignored.
        ("analytics_tuner_iters = -5", None, None, None),
        ("analytics_tuner_edges = true", None, None, None),
        ("analytics_tuner_train = [70]", None, None, None),
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written:?} must not fail the whole document: {e}"));

        assert_eq!(decoded.analytics_tuner_iters, iters, "{written:?}: iters");
        assert_eq!(decoded.analytics_tuner_edges, edges, "{written:?}: edges");
        assert_eq!(decoded.analytics_tuner_train, train, "{written:?}: train");
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written:?} discarded a neighbouring setting"
        );
    }
}

/// Protects `layout.rs:WindowLayout::active_trade_core_by_group` across application restarts.
///
/// The plausible edit is marking the field `#[serde(skip)]`. The selector would appear sticky
/// during one process but silently return to the first core after saving and reloading layout.toml.
#[test]
fn active_trade_core_selection_survives_toml_round_trip() {
    let mut layout = WindowLayout::default();
    layout
        .active_trade_core_by_group
        .insert("Binance Futures".to_string(), 42);

    let encoded = toml::to_string(&layout).expect("WindowLayout must serialize to TOML");
    let decoded: WindowLayout =
        toml::from_str(&encoded).expect("serialized WindowLayout must deserialize");

    assert_eq!(
        decoded.active_trade_core_by_group.get("Binance Futures"),
        Some(&42)
    );
}

/// `layout.rs:WindowLayout::table_sorts` must preserve every context and both directions.
///
/// Mutation: mark the field skipped or decode every direction as ascending. A table would appear
/// sticky in one process but reopen on its default column or with the arrow reversed.
#[test]
fn table_sort_preferences_survive_toml_round_trip() {
    let mut layout = WindowLayout::default();
    layout.table_sorts.insert(
        "orders-table:dock".to_string(),
        TableSortPreference {
            column: "pnl".to_string(),
            ascending: false,
        },
    );
    layout.table_sorts.insert(
        "core-status-table:win".to_string(),
        TableSortPreference {
            column: "server".to_string(),
            ascending: true,
        },
    );

    let encoded = toml::to_string(&layout).expect("WindowLayout must serialize to TOML");
    let decoded: WindowLayout =
        toml::from_str(&encoded).expect("serialized WindowLayout must deserialize");

    assert_eq!(decoded.table_sorts, layout.table_sorts);
}

/// `layout.rs:WindowLayout::table_column_order` must keep each table's dragged sequence.
///
/// Mutation: skip the field or sort the ids while saving. A Report the user dragged would reopen
/// in source order, and a Warnings window would pick up the docked table's sequence.
#[test]
fn table_column_order_survives_toml_round_trip() {
    let mut layout = WindowLayout::default();
    layout.table_column_order.insert(
        "report-table-v2:dock".to_string(),
        vec!["pnl".to_string(), "coin".to_string()],
    );
    layout.table_column_order.insert(
        "core-status-warnings:win".to_string(),
        vec!["core".to_string(), "time".to_string()],
    );
    layout.analytics_period = Some("p-cur-month".to_string());

    let encoded = toml::to_string(&layout).expect("WindowLayout must serialize to TOML");
    let decoded: WindowLayout =
        toml::from_str(&encoded).expect("serialized WindowLayout must deserialize");

    assert_eq!(decoded.table_column_order, layout.table_column_order);
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
}

/// `layout/serde_compat.rs:de_table_order_map` must drop one bad entry and one bad item.
///
/// Mutation: decode the map as one all-or-nothing value, or reject a list that contains a number.
/// The Assets order would then disappear with the Screener typo, or the whole layout would fail
/// because a hand edit put `7` between two column ids.
#[test]
fn one_malformed_column_order_does_not_erase_valid_siblings_or_layout() {
    let doc = r#"
analytics_period = "p-cur-month"

[table_column_order]
"report-table-v2:dock" = ["pnl", 7, "coin", ""]
"screener-table:win" = "nope"
"assets-table:win" = ["qty", "coin"]
"#;
    let decoded: WindowLayout =
        toml::from_str(doc).expect("one malformed column order must not reject the layout");

    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert_eq!(
        decoded
            .table_column_order
            .get("report-table-v2:dock")
            .map(Vec::as_slice),
        Some(["pnl".to_string(), "coin".to_string()].as_slice())
    );
    assert!(
        !decoded
            .table_column_order
            .contains_key("screener-table:win")
    );
    assert_eq!(
        decoded
            .table_column_order
            .get("assets-table:win")
            .map(Vec::as_slice),
        Some(["qty".to_string(), "coin".to_string()].as_slice())
    );
}

/// `layout/serde_compat.rs:de_table_order_map` must tolerate a wrong outer value.
///
/// Mutation: remove the lenient outer arm. A typo on `table_column_order` would reject every
/// window position instead of merely forgetting dragged orders. A document written before the
/// field existed must also load with an empty map.
#[test]
fn malformed_or_absent_column_order_cannot_reject_the_layout() {
    let decoded: WindowLayout =
        toml::from_str("analytics_period = \"p-cur-month\"\ntable_column_order = 5\n")
            .expect("a malformed table_column_order value must not fail the complete document");
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert!(decoded.table_column_order.is_empty());

    let older: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("a layout written before column order existed must load");
    assert!(older.table_column_order.is_empty());
}

/// `layout/serde_compat.rs:de_table_sort_map` must discard one malformed entry without losing valid siblings.
///
/// Mutation: deserialize the `HashMap<String, TableSortPreference>` as one all-or-nothing value.
/// The malformed Assets entry would then empty the map, and Orders would also forget its saved
/// descending PnL sort even though that neighbouring entry is valid.
#[test]
fn one_malformed_table_sort_does_not_erase_valid_siblings_or_layout() {
    let doc = r#"
analytics_period = "p-cur-month"

[table_sorts."orders-table:dock"]
column = "pnl"
ascending = false

[table_sorts."assets-table:win"]
column = 7
ascending = "up"
"#;
    let decoded: WindowLayout =
        toml::from_str(doc).expect("one malformed table sort must not reject the layout");

    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert_eq!(
        decoded.table_sorts.get("orders-table:dock"),
        Some(&TableSortPreference {
            column: "pnl".to_string(),
            ascending: false,
        })
    );
    assert!(!decoded.table_sorts.contains_key("assets-table:win"));
}

/// `layout/serde_compat.rs:de_table_sort_map` must tolerate a wrong outer value like every hand-edited map.
///
/// Mutation: remove the lenient outer `Stored::Other` arm. A typo on `table_sorts` would reject
/// all window geometry and the neighbouring period instead of merely resetting table sorts.
#[test]
fn malformed_table_sort_map_cannot_reject_the_layout() {
    let decoded: WindowLayout =
        toml::from_str("analytics_period = \"p-cur-month\"\ntable_sorts = 5\n")
            .expect("a malformed table_sorts value must not fail the complete document");

    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert!(decoded.table_sorts.is_empty());
}

/// Analytics notice state and liquidation attribution must not reach `layout.toml`.
///
/// The round trip starts from a document carrying both stale keys because serializing a default
/// cannot detect an optional persisted field whose value is `None`.
///
/// Plausible edit this catches: persisting dismissal state could suppress the only warning that
/// money is missing from every Analytics figure, while a per-user attribution flag could make
/// two installations assign the same liquidation differently.
#[test]
fn analytics_notice_and_attribution_are_not_persisted() {
    let carrying = "analytics_undated_hidden_n = 12\nanalytics_attribute_liq = true\n";
    let layout: WindowLayout = toml::from_str(carrying).expect("stale keys must be ignored");
    let text = toml::to_string(&layout).expect("layout must serialize");
    for banned in ["undated", "attribute_liq"] {
        assert!(
            !text.contains(banned),
            "`{banned}` must not survive a load-and-save round trip:\n{text}"
        );
    }
}

/// Stale Analytics keys must not make the whole layout document fail.
///
/// `WindowLayout` is deserialized as ONE value, so a rejected key would cost every window
/// position, column width, and detached-window slot in a file that still carries those keys.
#[test]
fn a_stale_key_from_an_older_build_still_loads() {
    let stale = "analytics_undated_hidden_n = 12\n\
                 analytics_attribute_liq = true\n\
                 analytics_profit_percent = true\n";
    let layout: WindowLayout = toml::from_str(stale).expect("a stale key must be ignored");
    assert!(
        layout.analytics_profit_percent,
        "the keys that DO still exist must survive beside the ignored ones"
    );
}

/// A config written before these keys existed must keep behaving exactly as it did.
///
/// Every existing `layout.toml` is "a document without them", so this is the upgrade path itself,
/// and the oracle is an empty document rather than a restated literal.
///
/// Breakage this pins, twice over. Declaring `analytics_tuner_fields` as a bare `Vec<String>`
/// instead of `Option<Vec<String>>` makes an existing config deserialize to an EMPTY selection,
/// which the tuner reads as "the user unchecked everything" — every field comes up unchecked on
/// the first launch after the update. Flipping `analytics_hist_collapsed` to mean "expanded"
/// makes its `false` default fold the distribution card shut for every existing user, with
/// nothing on screen to explain why.
#[test]
fn a_config_without_the_new_analytics_keys_keeps_todays_behaviour() {
    let decoded: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("a document without the new keys must still load");

    assert_eq!(
        decoded.analytics_tuner_fields, None,
        "an absent key must read as 'never saved', not as an empty selection"
    );
    assert!(
        !decoded.analytics_hist_collapsed,
        "the distribution card must open expanded for every existing config"
    );
    assert!(
        !decoded.analytics_tuner_compose,
        "automatic composition must stay OFF for every existing config: it is a different, \
         slower search, and no update should silently change what a familiar button does"
    );
    assert_eq!(
        decoded.analytics_strat_sort, None,
        "an older config has no saved strategy-list sort"
    );
}

/// Strategy-list sorting must survive a restart without making `layout.toml` fragile.
///
/// The round trip proves both the stable column key and direction. The malformed cases assert
/// the neighbouring period because the real failure is not merely losing sort: without
/// `de_lenient`, one hand-edited tuple can reject the whole layout and later overwrite every
/// window position with defaults.
///
/// Breakage this pins: removing `deserialize_with = "de_lenient"` from
/// `layout.rs:analytics_strat_sort`. The first malformed value below would reject the document
/// instead of preserving the period and treating sort as unset.
#[test]
fn strategy_sort_survives_restart_without_endangering_layout() {
    let saved = WindowLayout {
        analytics_strat_sort: Some(("core".to_string(), false)),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(
        decoded.analytics_strat_sort,
        Some(("core".to_string(), false)),
        "column key and ascending direction must both survive"
    );

    for written in [
        "\"core\"",
        "5",
        "true",
        "[\"core\"]",
        "[\"core\", false, true]",
        "[\"core\", 7]",
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\nanalytics_strat_sort = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written}: the rest of the layout must survive"
        );
        assert_eq!(
            decoded.analytics_strat_sort, None,
            "{written}: an unusable sort value must be ignored"
        );
    }
}

/// Current strategy-column masks survive a restart without making `layout.toml` fragile.
///
/// Breakage this pins: removing `de_lenient` from `analytics_strat_cols_modes2`. A malformed
/// hand-edited mask would reject the complete layout and discard the neighbouring period.
#[test]
fn current_strategy_column_masks_cannot_discard_the_saved_layout() {
    let saved = WindowLayout {
        analytics_strat_cols_modes2: Some(StratColsByMode {
            filter: 3,
            coins: 7,
            time: 11,
            ticks: Some(13),
            backtest: Some(17),
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    let masks = decoded
        .analytics_strat_cols_modes2
        .expect("current masks survive");
    assert_eq!(
        (masks.filter, masks.coins, masks.time, masks.ticks),
        (3, 7, 11, Some(13))
    );
    // A file written before the fourth axis existed still loads: the missing slot reads `None`.
    let older: WindowLayout = toml::from_str(
        "analytics_strat_cols_modes2 = { filter = 3, coins = 7, time = 11 }
",
    )
    .expect("a three-slot key must load");
    let masks = older
        .analytics_strat_cols_modes2
        .expect("older masks survive");
    assert_eq!((masks.time, masks.ticks), (11, None));

    for written in ["17", "true", "[1, 2]", "{ filter = \"bad\" }"] {
        let doc = format!(
            "analytics_period = \"p-cur-month\"\nanalytics_strat_cols_modes2 = {written}\n"
        );
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    }
}

/// The composition switch must survive a round trip and a hand-edited value.
///
/// `layout.toml` is one schema-less document holding every window's geometry, so the hazard is
/// not this key reading wrong — it is this key rejecting the DOCUMENT. The oracle is the
/// neighbouring `analytics_period`, whose survival proves the salvage rather than restating it.
///
/// Breakage this pins: declaring `layout.rs:analytics_tuner_compose` as a plain `bool` instead of
/// going through `de_lenient_bool`. A single quoted `analytics_tuner_compose = "true"` — the
/// intuitive way to hand-edit it — would then reject the whole file, and the next save would
/// write default geometry over every window position and column width the user had arranged.
#[test]
fn a_hand_edited_composition_switch_never_costs_the_layout() {
    let saved = WindowLayout {
        analytics_tuner_compose: true,
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load back");
    assert!(
        decoded.analytics_tuner_compose,
        "an enabled composition switch must survive its own round trip"
    );

    for written in ["\"true\"", "\"TRUE\"", "\"yes\"", "17", "[1, 2]"] {
        let doc =
            format!("analytics_period = \"p-cur-month\"\nanalytics_tuner_compose = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written} must not reject the document: {e}"));
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written}: the rest of the layout must survive an unexpected value"
        );
    }
    let quoted: WindowLayout =
        toml::from_str("analytics_tuner_compose = \"true\"\n").expect("a quoted bool must load");
    assert!(
        quoted.analytics_tuner_compose,
        "a quoted true must still mean true, not fall back to the default"
    );
}

/// A hand-written field list must never cost the user the rest of their layout.
///
/// Same hazard as the seed above: `layout.toml` is one schema-less document, and this key sits in
/// the same hand-edited tuner block. The intuitive typo is a bare string.
///
/// Breakage this pins: dropping `deserialize_with = "de_lenient"` from
/// `layout.rs:analytics_tuner_fields`. A single `analytics_tuner_fields = "lev"` would then reject
/// the whole document, and the next save would write default geometry over every window position
/// and column width in the file — the `analytics_period` asserted alongside is the visible proof.
#[test]
fn a_hand_written_field_list_cannot_discard_the_saved_layout() {
    for (written, expected) in [
        (
            "analytics_tuner_fields = [\"lev\", \"dmark\"]",
            Some(vec!["lev".to_string(), "dmark".to_string()]),
        ),
        // Unchecking everything is a real state and must round-trip as itself.
        ("analytics_tuner_fields = []", Some(Vec::new())),
        // Shapes with no reading as a list of ids — accepted, then ignored.
        ("analytics_tuner_fields = \"lev\"", None),
        ("analytics_tuner_fields = 5", None),
        ("analytics_tuner_fields = true", None),
        ("analytics_tuner_fields = [1, 2]", None),
        ("", None),
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written:?} must not fail the whole document: {e}"));

        assert_eq!(
            decoded.analytics_tuner_fields, expected,
            "{written:?} must read as {expected:?}"
        );
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written:?} must not take the rest of the layout down with it"
        );
    }
}

/// Re-opening the same market repeatedly must not flood the recent-coins history.
///
/// Breakage this pins: `layout.rs:WindowLayout::push_recent_coin` dropping the
/// `entries.retain(...)` dedup pass, reasoning that `insert(0, ..)` already puts the newest entry
/// first. Without the dedup, re-opening one coin over and over fills every slot up to
/// [`WindowLayout::RECENT_COINS_CAP`] with copies of that one market and pushes every other
/// recently opened market out of the history entirely.
#[test]
fn reopening_the_same_market_repeatedly_does_not_flood_the_history() {
    let mut layout = WindowLayout::default();
    assert!(layout.push_recent_coin(1, "ETHUSDT"));
    for _ in 0..(WindowLayout::RECENT_COINS_CAP * 2) {
        // Moving it to the front each time is a no-op once it is already on top, so this must
        // stop reporting a change (and stop growing the list) after the very first call.
        layout.push_recent_coin(1, "BTCUSDT");
        layout.push_recent_coin(1, "ETHUSDT");
    }

    let entries = layout.recent_coins.expect("entries were pushed");
    assert_eq!(
        entries.len(),
        2,
        "repeated re-opens of two markets must leave exactly those two entries, not one per call: {:?}",
        entries.iter().map(|e| &e.market).collect::<Vec<_>>()
    );
    assert_eq!(
        entries[0].market, "ETHUSDT",
        "the most recently opened market leads"
    );
    assert_eq!(entries[1].market, "BTCUSDT");
}

/// Standalone Report geometry must survive restart without making `layout.toml` fragile.
///
/// Breakage this pins: marking `layout.rs:WindowLayout::report_window` as skipped would lose the
/// user's window placement on restart, while removing its `de_lenient` deserializer would let one
/// malformed rectangle reject every neighbouring layout preference.
#[test]
fn report_window_geometry_survives_restart_without_endangering_layout() {
    let saved = WindowLayout {
        report_window: Some(GeomRect {
            x: 120,
            y: 180,
            w: 1640,
            h: 1100,
            maximized: false,
            fullscreen: false,
            display_uuid: None,
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    let geometry = decoded
        .report_window
        .expect("standalone Report geometry must survive a save-and-reload cycle");
    assert_eq!(
        (geometry.x, geometry.y, geometry.w, geometry.h),
        (120, 180, 1640, 1100)
    );

    for written in ["\"wide\"", "17", "true", "[120, 180, 1640]", "{ x = 120 }"] {
        let doc = format!("analytics_period = \"p-cur-month\"\nreport_window = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written}: malformed Report geometry discarded a neighbouring setting"
        );
        assert!(
            decoded.report_window.is_none(),
            "{written}: unusable Report geometry must be ignored"
        );
    }
}

/// `layout.rs:WindowLayout::profit_monitor_*` must survive restart and ignore malformed hand edits;
/// removing any lenient deserializer makes this assertion red and lets one widget preference erase
/// every neighbouring saved window position.
#[test]
fn profit_monitor_preferences_round_trip_without_endangering_layout() {
    let saved = WindowLayout {
        profit_monitor_window: Some(GeomRect {
            x: 240,
            y: 160,
            w: 720,
            h: 520,
            maximized: false,
            fullscreen: false,
            display_uuid: None,
        }),
        profit_monitor_period: Some("m-week".to_string()),
        profit_monitor_group: Some("core".to_string()),
        profit_monitor_sort: Some(("trades".to_string(), true)),
        profit_monitor_open: true,
        profit_monitor_exchange_icons: Some(false),
        profit_monitor_last_trade: Some(true),
        profit_monitor_win_rate: Some(true),
        profit_monitor_profit_factor: Some(false),
        profit_monitor_flash: Some(false),
        profit_monitor_core_filter: Some(false),
        profit_monitor_group_sections: Some(false),
        profit_monitor_idle_cores: Some(true),
        profit_monitor_core_status: Some(true),
        profit_monitor_trading_buttons: Some(false),
        profit_monitor_group_trading: Some(true),
        profit_monitor_auto_buttons: Some(true),
        profit_monitor_group_controls: Some(false),
        profit_monitor_header_controls: Some(true),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    let geometry = decoded
        .profit_monitor_window
        .expect("monitor geometry must survive restart");
    assert_eq!(
        (geometry.x, geometry.y, geometry.w, geometry.h),
        (240, 160, 720, 520)
    );
    assert_eq!(decoded.profit_monitor_period.as_deref(), Some("m-week"));
    assert_eq!(decoded.profit_monitor_group.as_deref(), Some("core"));
    assert_eq!(
        decoded.profit_monitor_sort,
        Some(("trades".to_string(), true))
    );
    assert!(
        decoded.profit_monitor_open,
        "a monitor left open must reopen after restart"
    );
    // Each preference round-trips on its own: a shared writer that saved all of them from one edit
    // would pass a test that only checked the one just changed.
    assert_eq!(decoded.profit_monitor_exchange_icons, Some(false));
    assert_eq!(decoded.profit_monitor_last_trade, Some(true));
    assert_eq!(decoded.profit_monitor_win_rate, Some(true));
    assert_eq!(decoded.profit_monitor_profit_factor, Some(false));
    assert_eq!(decoded.profit_monitor_flash, Some(false));
    assert_eq!(decoded.profit_monitor_core_filter, Some(false));
    assert_eq!(decoded.profit_monitor_group_sections, Some(false));
    assert_eq!(decoded.profit_monitor_idle_cores, Some(true));
    assert_eq!(decoded.profit_monitor_core_status, Some(true));
    assert_eq!(decoded.profit_monitor_trading_buttons, Some(false));
    assert_eq!(decoded.profit_monitor_group_trading, Some(true));
    assert_eq!(decoded.profit_monitor_auto_buttons, Some(true));
    assert_eq!(decoded.profit_monitor_group_controls, Some(false));
    assert_eq!(decoded.profit_monitor_header_controls, Some(true));

    // The display flags are booleans, so `true` is a VALID value there and cannot double as garbage.
    for written in ["17", "\"maybe\"", "[1, 2]", "{ x = 240 }"] {
        let doc = format!(
            "analytics_period = \"p-cur-month\"\nprofit_monitor_open = {written}\nprofit_monitor_exchange_icons = {written}\nprofit_monitor_last_trade = {written}\nprofit_monitor_win_rate = {written}\nprofit_monitor_profit_factor = {written}\nprofit_monitor_flash = {written}\nprofit_monitor_core_filter = {written}\nprofit_monitor_group_sections = {written}\nprofit_monitor_idle_cores = {written}\nprofit_monitor_core_status = {written}\nprofit_monitor_trading_buttons = {written}\nprofit_monitor_group_trading = {written}\nprofit_monitor_auto_buttons = {written}\nprofit_monitor_group_controls = {written}\nprofit_monitor_header_controls = {written}\n"
        );
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert!(!decoded.profit_monitor_open);
        assert!(decoded.profit_monitor_exchange_icons.is_none());
        assert!(decoded.profit_monitor_last_trade.is_none());
        assert!(decoded.profit_monitor_win_rate.is_none());
        assert!(decoded.profit_monitor_profit_factor.is_none());
        assert!(decoded.profit_monitor_flash.is_none());
        assert!(decoded.profit_monitor_core_filter.is_none());
        assert!(decoded.profit_monitor_group_sections.is_none());
        assert!(decoded.profit_monitor_idle_cores.is_none());
        assert!(decoded.profit_monitor_core_status.is_none());
        assert!(decoded.profit_monitor_trading_buttons.is_none());
        assert!(decoded.profit_monitor_group_trading.is_none());
        assert!(decoded.profit_monitor_auto_buttons.is_none());
        assert!(decoded.profit_monitor_group_controls.is_none());
        assert!(decoded.profit_monitor_header_controls.is_none());
    }

    for written in ["true", "17", "[240, 160, 720]", "{ x = 240 }"] {
        let doc = format!(
            "analytics_period = \"p-cur-month\"\nprofit_monitor_window = {written}\nprofit_monitor_period = {written}\nprofit_monitor_group = {written}\nprofit_monitor_sort = {written}\n"
        );
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
        assert!(decoded.profit_monitor_window.is_none());
        assert!(decoded.profit_monitor_period.is_none());
        assert!(decoded.profit_monitor_group.is_none());
        assert!(decoded.profit_monitor_sort.is_none());
    }
}

/// `layout.rs:WindowLayout::strategies_*` must preserve explicit choices and ignore malformed
/// hand edits; replacing either optional lenient field with a bare boolean would lose the
/// absent-versus-disabled distinction or discard neighboring layout preferences on restart.
#[test]
fn strategies_preferences_round_trip_without_endangering_layout() {
    let saved = WindowLayout {
        strategies_group_by_venue: Some(false),
        strategies_active_only: Some(true),
        analytics_period: Some("p-cur-month".to_string()),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.strategies_group_by_venue, Some(false));
    assert_eq!(decoded.strategies_active_only, Some(true));
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));

    let absent: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("a layout written before Strategies preferences must remain readable");
    assert_eq!(absent.strategies_group_by_venue, None);
    assert_eq!(absent.strategies_active_only, None);

    for written in ["17", "\"maybe\"", "[true]", "{ enabled = true }"] {
        let doc = format!(
            "analytics_period = \"p-cur-month\"\nstrategies_group_by_venue = {written}\nstrategies_active_only = {written}\n"
        );
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written}: a malformed Strategies preference discarded a neighboring setting"
        );
        assert_eq!(decoded.strategies_group_by_venue, None);
        assert_eq!(decoded.strategies_active_only, None);
    }
}

/// `layout.rs:WindowLayout::assets_group_by_venue` must preserve an explicit choice and ignore a
/// malformed hand edit; a bare boolean would lose the absent-versus-disabled distinction, and a
/// strict one would discard every neighboring layout preference on restart.
#[test]
fn assets_grouping_round_trips_without_endangering_layout() {
    let saved = WindowLayout {
        assets_group_by_venue: Some(false),
        assets_min_value: Some(5.0),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.assets_group_by_venue, Some(false));
    assert_eq!(decoded.assets_min_value, Some(5.0));

    let absent: WindowLayout = toml::from_str("assets_min_value = 5.0\n")
        .expect("a layout written before the Assets preference must remain readable");
    assert_eq!(absent.assets_group_by_venue, None);

    for written in ["17", "\"maybe\"", "[true]", "{ enabled = true }"] {
        let doc = format!("assets_min_value = 5.0\nassets_group_by_venue = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(
            decoded.assets_min_value,
            Some(5.0),
            "{written}: a malformed Assets preference discarded a neighboring setting"
        );
        assert_eq!(decoded.assets_group_by_venue, None);
    }
}

/// `layout.rs:WindowLayout::screener_rows_per_core` must keep the trader's per-core choice across a
/// restart, load an older file as the grouped default, and never let a malformed hand edit take the
/// neighbouring Screener settings down with it.
#[test]
fn screener_rows_per_core_round_trips_without_endangering_layout() {
    let saved = WindowLayout {
        screener_rows_per_core: Some(true),
        screener_columns_migration: Some(4),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_rows_per_core, Some(true));

    let absent: WindowLayout = toml::from_str("screener_columns_migration = 4\n")
        .expect("a layout written before the Screener preference must remain readable");
    assert_eq!(absent.screener_rows_per_core, None);

    for written in ["17", "\"maybe\"", "[true]", "{ enabled = true }"] {
        let doc = format!("screener_columns_migration = 4\nscreener_rows_per_core = {written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|error| panic!("{written} must not reject the layout: {error}"));
        assert_eq!(
            decoded.screener_columns_migration,
            Some(4),
            "{written}: a malformed Screener preference discarded a neighbouring setting"
        );
        assert_eq!(decoded.screener_rows_per_core, None);
    }
}

/// `layout.rs:WindowLayout::screener_remember_selection` must survive a restart, load an older
/// file as off (the default the trader chose), and never let a malformed hand edit take the
/// neighbouring Screener settings down with it.
#[test]
fn screener_remember_selection_round_trips_and_defaults_off() {
    let saved = WindowLayout {
        screener_remember_selection: Some(true),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_remember_selection, Some(true));

    let absent: WindowLayout = toml::from_str("screener_rows_per_core = true\n")
        .expect("a layout written before the switch must remain readable");
    assert_eq!(absent.screener_remember_selection, None);

    let malformed: WindowLayout =
        toml::from_str("screener_rows_per_core = true\nscreener_remember_selection = 3\n")
            .expect("a malformed switch must not reject the layout");
    assert_eq!(malformed.screener_rows_per_core, Some(true));
    assert_eq!(malformed.screener_remember_selection, None);
}

/// The stored control bar must survive a restart with every field, an emptied Vol. box told from an
/// absent one, and must not appear in the file of a trader who never asked for it.
#[test]
fn screener_selection_round_trips_and_tells_an_empty_vol_from_an_absent_one() {
    let bar = ScreenerSelection {
        cores: vec![2, 7],
        types: vec!["futures".into()],
        listed: vec!["spot_only".into(), "unknown".into()],
        coin: "BONK ".into(),
        vol: Some(String::new()),
    };
    let saved = WindowLayout {
        screener_remember_selection: Some(true),
        screener_selection: Some(bar.clone()),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_selection, Some(bar));

    let bare: WindowLayout =
        toml::from_str("[screener_selection]\ncores = [3]\n").expect("missing fields are defaults");
    assert_eq!(bare.screener_selection.unwrap().vol, None);

    let clean = toml::to_string(&WindowLayout::default()).unwrap();
    assert!(!clean.contains("screener_selection"));
    // Today's file: the switch alone, from a build that kept the bar in memory.
    let older: WindowLayout = toml::from_str("screener_remember_selection = true\n").unwrap();
    assert_eq!(older.screener_remember_selection, Some(true));
    assert_eq!(older.screener_selection, None);
    // A file of a build whose bar had an auto-figures filter: the filter is gone, the rest is not.
    let retired: WindowLayout = toml::from_str(
        "[screener_selection]\ncores = [3]\ncoin = \"ACE\"\nfigures = \"breakout\"\napproach = \"0.7\"\n",
    )
    .expect("a retired field is not an error");
    let expected = ScreenerSelection {
        cores: vec![3],
        coin: "ACE".into(),
        ..Default::default()
    };
    assert_eq!(retired.screener_selection, Some(expected));
}

/// One wrong value in the stored bar costs that field, never its neighbours or the layout.
#[test]
fn a_malformed_screener_selection_field_costs_only_itself() {
    let good = [
        ("cores", "[4]"),
        ("types", "[\"spot\"]"),
        ("listed", "[\"both\"]"),
        ("coin", "\"ACE\""),
        ("vol", "\"5m\""),
    ];
    let read = |broken: Option<&str>| -> ScreenerSelection {
        let mut doc = String::from("screener_rows_per_core = true\n[screener_selection]\n");
        for (key, value) in good {
            let value = if broken == Some(key) {
                "{ a = 1 }"
            } else {
                value
            };
            doc.push_str(&format!("{key} = {value}\n"));
        }
        let layout: WindowLayout =
            toml::from_str(&doc).unwrap_or_else(|error| panic!("{broken:?}: {error}"));
        assert_eq!(layout.screener_rows_per_core, Some(true));
        layout.screener_selection.expect("the bar itself is kept")
    };
    let whole = read(None);
    assert_eq!(whole.cores, [4]);
    for (key, _) in good {
        let mut expected = whole.clone();
        match key {
            "cores" => expected.cores.clear(),
            "types" => expected.types.clear(),
            "listed" => expected.listed.clear(),
            "coin" => expected.coin.clear(),
            _ => expected.vol = None,
        }
        assert_eq!(read(Some(key)), expected, "{key}");
    }

    let layout: WindowLayout =
        toml::from_str("screener_rows_per_core = true\nscreener_selection = 5\n").unwrap();
    assert_eq!(layout.screener_rows_per_core, Some(true));
    assert_eq!(layout.screener_selection, None);
}

/// Protects `layout.rs:WindowLayout::max_core_uid` from dropping the Screener's ticked cores.
///
/// Plausible breakage: without it a deleted core's uid is issued to the next server, which then
/// opens ticked in a Screener whose trader never chose it.
#[test]
fn max_core_uid_counts_the_screener_ticks() {
    let layout = WindowLayout {
        screener_selection: Some(ScreenerSelection {
            cores: vec![5, 88, 12],
            ..Default::default()
        }),
        ..WindowLayout::default()
    };
    assert_eq!(layout.max_core_uid(), Some(88));
}

/// `layout.rs:WindowLayout::{screener_tab, screener_open_mode, screener_open_exchanges}` must
/// survive a restart, be absent from an older file, and never let a wrong type take the
/// neighbouring Screener settings down with it.
///
/// Breakage this pins: dropping `de_lenient` from any of the three, after which one hand edit
/// (`screener_tab = 1`, the strip index someone might expect) resets every window position.
#[test]
fn screener_tab_and_open_settings_round_trip_without_endangering_layout() {
    let saved = WindowLayout {
        screener_tab: Some("level".into()),
        screener_open_mode: Some("ticked".into()),
        screener_open_exchanges: Some(vec!["4:0".into(), "13:77".into()]),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_tab, saved.screener_tab);
    assert_eq!(decoded.screener_open_mode, saved.screener_open_mode);
    assert_eq!(
        decoded.screener_open_exchanges,
        saved.screener_open_exchanges
    );

    let older: WindowLayout = toml::from_str("screener_rows_per_core = true\n")
        .expect("a layout written before the tabs must remain readable");
    assert_eq!(older.screener_rows_per_core, Some(true));
    assert_eq!(older.screener_tab, None);
    assert_eq!(older.screener_open_mode, None);
    assert_eq!(older.screener_open_exchanges, None);

    for key in [
        "screener_tab",
        "screener_open_mode",
        "screener_open_exchanges",
    ] {
        for written in ["1", "[3]", "{ a = 1 }"] {
            let doc = format!("screener_rows_per_core = true\n{key} = {written}\n");
            let decoded: WindowLayout = toml::from_str(&doc)
                .unwrap_or_else(|error| panic!("{key} = {written} rejected the layout: {error}"));
            assert_eq!(decoded.screener_rows_per_core, Some(true), "{key}");
            assert_eq!(decoded.screener_tab, None);
            assert_eq!(decoded.screener_open_mode, None);
            assert_eq!(decoded.screener_open_exchanges, None);
        }
    }
}

/// Volume floors of two exchanges that differ, `13:77` touched last, over a common million.
fn volumes_of_two() -> ScreenerVolumes {
    let mut volumes = ScreenerVolumes::starting(1e6);
    volumes.set_unlocked(true);
    volumes.set_floor("2:0", 5e6);
    volumes.set_floor("13:77", 2.5e4);
    volumes
}

/// Under the closed lock one number is everybody's, under the open one an exchange's own.
///
/// Breakage this pins: `set_floor` keeping the exchanges' own numbers under a closed lock, after
/// which one that differs comes back, or writing the common number under an open one, which moves
/// every exchange at once.
#[test]
fn a_volume_floor_is_set_for_all_or_for_one_by_the_lock() {
    let mut volumes = ScreenerVolumes::starting(1e6);
    volumes.set_floor("2:0", 5e6);
    assert_eq!(volumes.floor("2:0"), 5e6);
    assert_eq!(volumes.floor("13:77"), 5e6);

    volumes.set_unlocked(true);
    assert_eq!(volumes.floor("2:0"), 5e6, "opening moves no number");
    volumes.set_floor("2:0", 0.0);
    assert_eq!(volumes.floor("2:0"), 0.0, "zero is a number too");
    assert_eq!(volumes.floor("13:77"), 5e6);
    assert_eq!(volumes.common(), 5e6);
}

/// Closing the lock gives everybody the number set last, and an exchange that is away or new one
/// that is its own or the common one.
///
/// Breakage this pins: closing over the common number, which is on no row the trader has set; and a
/// lookup that answers an exchange it does not hold with "no floor".
#[test]
fn closing_the_volume_lock_takes_the_number_set_last() {
    let mut volumes = volumes_of_two();
    assert_eq!(volumes.floor("2:0"), 5e6, "away, it keeps its own");
    assert_eq!(volumes.floor("99:0"), 1e6, "never seen, it gets the common");
    volumes.set_unlocked(false);
    for exchange in ["2:0", "13:77", "99:0"] {
        assert_eq!(volumes.floor(exchange), 2.5e4, "{exchange}");
    }
    volumes.set_unlocked(true);
    assert_eq!(volumes.floor("2:0"), 2.5e4, "the old one is gone");
}

/// A number no market can have, from a hand edit or a division, is no floor.
///
/// Breakage this pins: the floor handed on as stored, where `nan` hides every coin of a tab and
/// `inf` of both.
#[test]
fn an_impossible_volume_floor_is_none() {
    for text in ["nan", "inf", "-5.0"] {
        let doc = format!("common = 1.0\n[own]\n\"2:0\" = {text}\n");
        let volumes: ScreenerVolumes = toml::from_str(&doc).expect("a float");
        assert_eq!(volumes.floor("2:0"), 0.0, "{text}");
        assert_eq!(volumes.common(), 1.0);
    }
    assert_eq!(ScreenerVolumes::starting(f64::NAN).common(), 0.0);
}

/// `layout.rs:WindowLayout::screener_levels` survives a restart whole, is absent from an older
/// file, and loses only the field a hand edit broke.
///
/// Breakage this pins: dropping `de_lenient` from the table or from one of its fields, after which
/// `grid = 3` costs the trader the tab's other settings, or every window position.
#[test]
fn screener_levels_round_trip_and_lose_only_a_broken_field() {
    let saved = WindowLayout {
        screener_levels: Some(Box::new(ScreenerLevels {
            exchange: Some("13:77".into()),
            timeframe: Some("60".into()),
            sort: Some("volume".into()),
            event: Some("breakout".into()),
            min_volume: Some(5e6),
            most_volatile: Some(50),
            grid: Some("4x3".into()),
            volume_bars: Some(false),
            arrival_flash: Some(false),
            figures_opacity: Some(0.8),
            volumes: Some(volumes_of_two()),
        })),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_levels, saved.screener_levels);

    let older: WindowLayout = toml::from_str("screener_tab = \"level\"\n").expect("an older file");
    assert_eq!(older.screener_levels, None);

    let broken = encoded
        .replace("grid = \"4x3\"", "grid = 3")
        .replace("event = \"breakout\"", "event = [1]")
        .replace("common = 1000000.0", "common = \"1m\"")
        .replace("most_volatile = 50", "most_volatile = -5");
    let decoded: WindowLayout = toml::from_str(&broken).expect("one bad field is not the file");
    let mut expected = saved.screener_levels.clone().expect("saved above");
    expected.grid = None;
    expected.event = None;
    expected.most_volatile = None;
    let mut volumes = ScreenerVolumes::starting(0.0);
    volumes.set_unlocked(true);
    volumes.set_floor("2:0", 5e6);
    volumes.set_floor("13:77", 2.5e4);
    expected.volumes = Some(volumes);
    assert_eq!(decoded.screener_levels, Some(expected));

    let doc = "screener_tab = \"level\"\nscreener_levels = 7\n";
    let decoded: WindowLayout = toml::from_str(doc).expect("nor is a table that is not one");
    assert_eq!(decoded.screener_tab.as_deref(), Some("level"));
    assert_eq!(decoded.screener_levels, None);
}

/// `layout.rs:WindowLayout::screener_coins` survives a restart whole and loses only the field a hand
/// edit broke.
///
/// Breakage this pins: dropping `de_lenient` from the table or from one of its fields, after which a
/// broken coin costs the trader the split he set, or every window position.
#[test]
fn screener_coins_round_trip_and_lose_only_a_broken_field() {
    let saved = WindowLayout {
        screener_coins: Some(Box::new(ScreenerCoins {
            preview: Some(false),
            preview_width: Some(512.5),
            four: Some(true),
            timeframe: Some("5".into()),
            four_timeframes: Some(vec!["240".into(), "5".into(), "1".into(), "15".into()]),
            stats: Some(false),
            name_by_double: Some(true),
            news: Some(false),
            news_height: Some(140.0),
            coin: Some(ScreenerCoin {
                exchange: "13:77".into(),
                market: "USDT-ACE".into(),
            }),
        })),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load");
    assert_eq!(decoded.screener_coins, saved.screener_coins);

    let broken = encoded
        .replace("four = true", "four = \"yes\"")
        .replace("stats = false", "stats = 0")
        .replace("name_by_double = true", "name_by_double = \"yes\"")
        .replace("[\"240\", \"5\", \"1\", \"15\"]", "\"240\"")
        .replace("market = \"USDT-ACE\"", "market = 7");
    let decoded: WindowLayout = toml::from_str(&broken).expect("one bad field is not the file");
    let mut expected = saved.screener_coins.clone().expect("saved above");
    expected.four = None;
    expected.four_timeframes = None;
    expected.stats = None;
    expected.name_by_double = None;
    expected.coin = None;
    assert_eq!(decoded.screener_coins, Some(expected));

    let doc = "screener_tab = \"level\"\nscreener_coins = 7\n";
    let decoded: WindowLayout = toml::from_str(doc).expect("nor is a table that is not one");
    assert_eq!(decoded.screener_tab.as_deref(), Some("level"));
    assert_eq!(decoded.screener_coins, None);
}

/// The header clock's compatibility offset must survive as the seed city migration reads.
///
/// Breakage this pins: deleting `layout.rs:header_clock_offset_min` as dead code once
/// `header_clock_zone` exists. Layouts without a zone need the offset to recover their clock
/// selection, while layouts with a zone keep it updated as a fixed-offset compatibility mirror.
#[test]
fn a_pre_city_clock_choice_survives_as_the_migration_seed() {
    let doc = "analytics_period = \"p-cur-month\"\nheader_clock_offset_min = 120\n";
    let decoded: WindowLayout = toml::from_str(doc).expect("a legacy layout still loads");

    assert_eq!(decoded.header_clock_offset_min, 120, "the seed was dropped");
    assert!(
        decoded.header_clock_zone.is_none(),
        "a legacy layout has no zone yet; migration is what supplies it"
    );
}

/// A hand-written clock zone of the wrong type must preserve the document without looking absent.
///
/// Breakage this pins: replacing `de_clock_zone` with generic `de_lenient` turns malformed present
/// values into `None`; startup then mistakes the profile for first run and overwrites it from the
/// operating system. Removing lenient deserialization entirely would discard the whole layout.
#[test]
fn a_mistyped_clock_zone_cannot_discard_the_saved_layout() {
    for (written, expected) in [
        (
            "header_clock_zone = \"Europe/Warsaw\"",
            Some("Europe/Warsaw"),
        ),
        ("header_clock_zone = 42", Some("")),
        ("header_clock_zone = true", Some("")),
        ("header_clock_zone = [\"Europe/Warsaw\"]", Some("")),
        ("", None),
    ] {
        let doc = format!("analytics_period = \"p-cur-month\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written:?} must not fail the whole document: {e}"));

        assert_eq!(
            decoded.header_clock_zone.as_deref(),
            expected,
            "{written:?} was read as the wrong zone"
        );
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{written:?} discarded a neighbouring setting"
        );
    }
}

/// A `layout.toml` written before the API-key axis existed must still load, keep every axis the
/// user had tuned, and default the new one to ON with its 7-day horizon.
///
/// The literal is copied verbatim from a real pre-change config, not from a freshly serialized
/// one — a round trip through today's writer would contain the new keys and prove nothing.
#[test]
fn a_config_without_the_api_key_axis_still_loads() {
    let old = "\
[warn_axes]
cpu = true
mem = true
conn = true
ping = true
exch = true

[warn_params.cpu]
chart = true
sound = \"ringout\"
pct = 70
hold = 5

[warn_params.exch]
chart = true
sound = \"ringout\"
yellow = 2
red = 30
window = 15
hold = 3
";

    let decoded: WindowLayout = toml::from_str(old).expect("an old config must still parse");

    assert!(decoded.warn_axes.api, "a new axis defaults to on");
    assert_eq!(decoded.warn_params.api.days, 7);
    assert_eq!(decoded.warn_params.api.sound, None);
    // The axes the user had already tuned survive untouched.
    assert_eq!(decoded.warn_params.cpu.pct, 70);
    assert_eq!(decoded.warn_params.exch.red, 30);
    assert_eq!(decoded.warn_params.exch.sound.as_deref(), Some("ringout"));
}

/// A `layout.toml` `report_filters` entry with a wrong-typed member must lose only THAT member,
/// keep its correctly-typed neighbours in the same entry, ignore an unknown extra key, and never
/// take the rest of the schema-less layout document down with it.
///
/// Breakage this pins: replacing `deserialize_with = "de_lenient"` on any `ReportFilterPrefs`
/// field (`side`/`kind`/`deleted_only`/`show_open`/`period`/`period_overview`/`strategy_name_mask`) with plain
/// deserialization.
/// Because
/// `report_filters` itself is ALSO read leniently as a whole map, a plain field does not fail this
/// call to `toml::from_str` — it instead collapses the WHOLE `report_filters` map to empty (every
/// host context's stored filters, not just the malformed one), which the second assertion below
/// (the entry's own survival) catches: an "all-or-nothing" map fallback is exactly the coarsening
/// the same mutation names.
#[test]
fn a_malformed_report_filter_member_defaults_alone_without_costing_the_layout() {
    let entry_id = "report-filters:dock";
    // One member malformed per case; the other six stay well-typed and non-default so their
    // survival is a real assertion, not a comparison against a value that defaults the same way.
    let cases: [(&str, &str); 7] = [
        (
            "side",
            "side = 5\nkind = \"real\"\ndeleted_only = true\nshow_open = true\nperiod = \"rp-cur-month\"\nperiod_overview = \"rp-today\"\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "kind",
            "side = \"long\"\nkind = [\"real\"]\ndeleted_only = true\nshow_open = true\nperiod = \"rp-cur-month\"\nperiod_overview = \"rp-today\"\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "deleted_only",
            "side = \"long\"\nkind = \"real\"\ndeleted_only = \"not-a-bool\"\nshow_open = true\nperiod = \"rp-cur-month\"\nperiod_overview = \"rp-today\"\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "show_open",
            "side = \"long\"\nkind = \"real\"\ndeleted_only = true\nshow_open = \"not-a-bool\"\nperiod = \"rp-cur-month\"\nperiod_overview = \"rp-today\"\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "period",
            "side = \"long\"\nkind = \"real\"\ndeleted_only = true\nshow_open = true\nperiod = 42\nperiod_overview = \"rp-today\"\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "period_overview",
            "side = \"long\"\nkind = \"real\"\ndeleted_only = true\nshow_open = true\nperiod = \"rp-cur-month\"\nperiod_overview = 42\nstrategy_name_mask = \"EMA_\"\n",
        ),
        (
            "strategy_name_mask",
            "side = \"long\"\nkind = \"real\"\ndeleted_only = true\nshow_open = true\nperiod = \"rp-cur-month\"\nperiod_overview = \"rp-today\"\nstrategy_name_mask = [\"EMA_\"]\n",
        ),
    ];

    for (bad_field, body) in cases {
        let doc = format!(
            "analytics_period = \"p-cur-month\"\n[report_filters.\"{entry_id}\"]\n{body}future_unknown_key = \"surprise\"\n"
        );
        let decoded: WindowLayout = toml::from_str(&doc).unwrap_or_else(|e| {
            panic!("{bad_field}: a malformed report-filter member must not fail the whole document: {e}")
        });
        assert_eq!(
            decoded.analytics_period.as_deref(),
            Some("p-cur-month"),
            "{bad_field}: a malformed report-filter member discarded a neighbouring layout setting"
        );
        let prefs = decoded.report_filters.get(entry_id).unwrap_or_else(|| {
            panic!("{bad_field}: the entry itself must survive its own malformed member")
        });

        match bad_field {
            "side" => {
                assert_eq!(prefs.side, None, "malformed side must default to None");
                assert_eq!(
                    prefs.kind.as_deref(),
                    Some("real"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.deleted_only,
                    Some(true),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a well-typed neighbour must survive"
                );
            }
            "kind" => {
                assert_eq!(
                    prefs.side.as_deref(),
                    Some("long"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(prefs.kind, None, "malformed kind must default to None");
                assert_eq!(
                    prefs.deleted_only,
                    Some(true),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a well-typed neighbour must survive"
                );
            }
            "deleted_only" => {
                assert_eq!(
                    prefs.side.as_deref(),
                    Some("long"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.kind.as_deref(),
                    Some("real"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.deleted_only, None,
                    "malformed deleted_only must default to None"
                );
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a well-typed neighbour must survive"
                );
            }
            "show_open" => {
                assert_eq!(
                    prefs.show_open, None,
                    "malformed show_open must default to None"
                );
                assert_eq!(
                    prefs.deleted_only,
                    Some(true),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a well-typed neighbour must survive"
                );
            }
            "period" => {
                assert_eq!(
                    prefs.side.as_deref(),
                    Some("long"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.kind.as_deref(),
                    Some("real"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.deleted_only,
                    Some(true),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(prefs.period, None, "malformed period must default to None");
            }
            "period_overview" => {
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a malformed overview period must not drop the legacy period"
                );
                assert_eq!(
                    prefs.period_overview, None,
                    "malformed period_overview must default to None"
                );
            }
            "strategy_name_mask" => {
                assert_eq!(
                    prefs.side.as_deref(),
                    Some("long"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.kind.as_deref(),
                    Some("real"),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.deleted_only,
                    Some(true),
                    "a well-typed neighbour must survive"
                );
                assert_eq!(
                    prefs.period.as_deref(),
                    Some("rp-cur-month"),
                    "a well-typed neighbour must survive"
                );
            }
            _ => unreachable!(),
        }
        if bad_field != "period_overview" {
            assert_eq!(
                prefs.period_overview.as_deref(),
                Some("rp-today"),
                "a well-typed overview period must survive its malformed neighbour"
            );
        }
        if bad_field == "show_open" {
            assert_eq!(
                prefs.show_open, None,
                "a malformed open switch must default alone"
            );
        } else {
            assert_eq!(
                prefs.show_open,
                Some(true),
                "a well-typed open switch must survive its malformed neighbour"
            );
        }
        if bad_field == "strategy_name_mask" {
            assert_eq!(
                prefs.strategy_name_mask, None,
                "a malformed mask must default alone"
            );
        } else {
            assert_eq!(
                prefs.strategy_name_mask.as_deref(),
                Some("EMA_"),
                "a well-typed mask must survive its malformed neighbour"
            );
        }
    }

    let prefs = super::ReportFilterPrefs {
        side: Some("short".to_string()),
        kind: Some("emu".to_string()),
        deleted_only: Some(true),
        show_open: Some(false),
        period_basis: Some("open".to_string()),
        period: Some("rp-cur-week".to_string()),
        period_overview: Some("rp-today".to_string()),
        strategy_name_mask: Some("EMA_%\\".to_string()),
        enabled_strategies_only: Some(true),
        overview_cores: None,
    };
    let encoded = toml::to_string(&prefs).expect("serialize Report filters");
    let decoded: super::ReportFilterPrefs =
        toml::from_str(&encoded).expect("deserialize Report filters");
    assert_eq!(decoded, prefs, "both period buckets must round-trip");

    let legacy: super::ReportFilterPrefs = toml::from_str(
        "side = \"long\"\nperiod = \"rp-cur-year\"\nstrategy_name_mask = \"EMA_\"\n",
    )
    .expect("deserialize legacy Report filters");
    assert_eq!(legacy.period.as_deref(), Some("rp-cur-year"));
    assert_eq!(legacy.period_overview, None);
    assert_eq!(
        legacy.show_open, None,
        "a file written before the active-positions preference must leave the panel default standing"
    );
    assert_eq!(
        legacy.period_basis, None,
        "a file written before the period-basis preference must leave the close-date default standing"
    );
    assert_eq!(
        legacy.enabled_strategies_only, None,
        "a file written before the enabled-only switch must leave every trade visible (#1628)"
    );
    // A wrongly typed switch drops only itself, never the neighbours stored beside it.
    let mistyped: super::ReportFilterPrefs =
        toml::from_str("side = \"long\"\nenabled_strategies_only = \"yes\"\n")
            .expect("a mistyped enabled-only switch must not fail the entry");
    assert_eq!(mistyped.enabled_strategies_only, None);
    assert_eq!(mistyped.side.as_deref(), Some("long"));

    // One level up, the salvage is coarser by design: an entry that is not a table at all takes
    // the whole `report_filters` map down to empty, never the rest of the layout document.
    let doc = "analytics_period = \"p-cur-month\"\nreport_filters = 5\n";
    let decoded: WindowLayout = toml::from_str(doc).unwrap_or_else(|e| {
        panic!("a malformed report_filters map must not fail the whole document: {e}")
    });
    assert_eq!(decoded.analytics_period.as_deref(), Some("p-cur-month"));
    assert!(decoded.report_filters.is_empty());
}

/// A `layout.toml` written before window geometry carried a display identity must still load, and a
/// geometry that has none must not start writing the key back out.
///
/// This is the compatibility half of persisting the monitor: the field is a HINT added to a struct
/// that ships in everyone's config, so an older file has to decode to `None` rather than fail the
/// whole document — a failed decode here loses every window position in the file, not just the
/// display.
#[test]
fn window_geometry_without_a_display_identity_still_loads() {
    let legacy = "[report_window]\nx = 120\ny = 180\nw = 1640\nh = 1100\n";
    let decoded: WindowLayout = toml::from_str(legacy).expect("a pre-display layout must decode");
    let geom = decoded.report_window.expect("the rectangle must survive");
    assert_eq!((geom.x, geom.y, geom.w, geom.h), (120, 180, 1640, 1100));
    assert_eq!(
        geom.display_uuid, None,
        "an older file names no display, and inventing one would move the window"
    );

    let round_tripped = toml::to_string(&decoded).expect("layout must re-encode");
    assert!(
        !round_tripped.contains("display_uuid"),
        "a geometry with no display must not grow the key: an untouched config should keep its shape"
    );

    let identity = uuid::Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    let with_display = WindowLayout {
        report_window: Some(GeomRect {
            x: 10,
            y: 20,
            w: 800,
            h: 600,
            maximized: false,
            fullscreen: false,
            display_uuid: Some(identity),
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&with_display).expect("layout must encode");
    let back: WindowLayout = toml::from_str(&encoded).expect("layout must decode");
    assert_eq!(
        back.report_window.and_then(|g| g.display_uuid),
        Some(identity),
        "a saved display identity must survive the round trip that restores the window"
    );
}

/// A malformed display identity must cost only that identity, never the surrounding document.
///
/// `layout.toml` carries every window position, column width and dock slot, and six of its geometry
/// fields decode strictly — so a `display_uuid` mangled by a hand edit or a half-written file must
/// not be able to fail the struct. This is the same stance the other lenient fields in this file
/// take, and the reason the field decodes through the shared `de_lenient`.
#[test]
fn a_malformed_display_identity_costs_only_itself() {
    let mangled =
        "[report_window]\nx = 120\ny = 180\nw = 1640\nh = 1100\ndisplay_uuid = \"not-a-uuid\"\n";
    let decoded: WindowLayout =
        toml::from_str(mangled).expect("a malformed identity must not fail the whole layout");
    let geom = decoded
        .report_window
        .expect("the window rectangle must survive a malformed identity");
    assert_eq!((geom.x, geom.y, geom.w, geom.h), (120, 180, 1640, 1100));
    assert_eq!(geom.display_uuid, None);

    // Not a string at all — the shape a truncated or machine-mangled write leaves behind.
    let wrong_type = "[settings_window]\nx = 1\ny = 2\nw = 3\nh = 4\ndisplay_uuid = 7\n";
    let decoded: WindowLayout =
        toml::from_str(wrong_type).expect("a non-string identity must not fail the whole layout");
    assert_eq!(
        decoded.settings_window.map(|g| (g.w, g.h, g.display_uuid)),
        Some((3, 4, None))
    );
}

/// `GeomRect::is_reachable_on` must preserve reachable saved geometry when displays cannot be
/// enumerated and use overlap rather than containment. Dropping the empty-display fallback or
/// narrowing the overlap rule would make remembered windows reset to their defaults or drag a
/// deliberately edge-hanging window back on-screen at every reopen.
#[test]
fn saved_geometry_reachability_keeps_unknown_and_partially_visible_windows() {
    let rect = |x, y, w, h| GeomRect {
        x,
        y,
        w,
        h,
        maximized: false,
        fullscreen: false,
        display_uuid: None,
    };

    assert!(
        rect(900, 700, 400, 300).is_reachable_on(&[], 1),
        "an unavailable display list means unknown, not unreachable"
    );
    assert!(
        !rect(500, 500, 100, 100).is_reachable_on(&[(0, 0, 200, 200)], 1),
        "a rectangle wholly outside every display must fall back to a visible placement"
    );
    assert!(
        rect(-20, 10, 50, 50).is_reachable_on(&[(0, 0, 100, 100)], 1_000),
        "a window with enough overlap must remain where the user placed it"
    );
    assert!(
        !rect(0, 0, 0, 50).is_reachable_on(&[(0, 0, 100, 100)], 1)
            && !rect(0, 0, 50, 0).is_reachable_on(&[(0, 0, 100, 100)], 1),
        "zero-sized rectangles cannot be restored as reachable windows"
    );
    assert!(
        rect(i32::MAX, i32::MAX, u32::MAX, u32::MAX)
            .is_reachable_on(&[(i32::MAX, i32::MAX, 1, 1)], 1),
        "extreme persisted coordinates must be evaluated without overflow or a panic"
    );
}

/// `WindowLayout::{trade_window, trade_window_scale}` must survive current and pre-field TOML
/// documents. Removing either field or its lenient default would discard a remembered trade-detail
/// placement or Y-scale after restart, including when an older layout is first read by a newer
/// terminal. Auto is `None`; a missing field is Auto, not a sentinel.
#[test]
fn trade_window_geometry_round_trips_and_legacy_layouts_remain_readable() {
    let saved = GeomRect {
        x: -120,
        y: 80,
        w: 1_200,
        h: 760,
        maximized: false,
        fullscreen: false,
        display_uuid: Some(uuid::Uuid::from_u128(
            0x0123_4567_89ab_cdef_0123_4567_89ab_cdef,
        )),
    };
    let layout = WindowLayout {
        trade_window: Some(saved),
        trade_window_scale: Some(0.05),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&layout).expect("trade window layout must serialize");
    let decoded: WindowLayout =
        toml::from_str(&encoded).expect("trade window layout must deserialize");
    assert_eq!(
        decoded
            .trade_window
            .map(|geom| (geom.x, geom.y, geom.w, geom.h, geom.display_uuid)),
        Some((saved.x, saved.y, saved.w, saved.h, saved.display_uuid)),
        "writing and reading the layout must preserve the complete remembered rectangle"
    );
    assert_eq!(
        decoded.trade_window_scale,
        Some(0.05),
        "writing and reading the layout must preserve the remembered trade-window Y-scale"
    );

    let auto = WindowLayout {
        trade_window_scale: None,
        ..WindowLayout::default()
    };
    let auto_encoded = toml::to_string(&auto).expect("Auto scale must serialize");
    let auto_decoded: WindowLayout =
        toml::from_str(&auto_encoded).expect("Auto scale must deserialize");
    assert!(
        auto_decoded.trade_window_scale.is_none(),
        "writing Auto must store Auto (None), not a magic sentinel"
    );

    let legacy: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n")
        .expect("a layout written before trade-window geometry must still deserialize");
    assert!(legacy.trade_window.is_none());
    assert!(
        legacy.trade_window_scale.is_none(),
        "a layout written before trade-window scale must open on Auto"
    );
    assert_eq!(legacy.analytics_period.as_deref(), Some("p-cur-month"));
}

/// `layout.rs:GeomRect::{maximized, fullscreen}` must default missing flags, accept quoted
/// booleans, and omit false flags; removing `default` or `de_lenient_bool` would reject an older
/// layout and make upgrading silently discard every remembered window position and preference.
#[test]
fn window_geometry_state_flags_keep_legacy_layouts_readable_and_windowed_toml_unchanged() {
    let legacy: WindowLayout = toml::from_str(
        "analytics_period = \"p-cur-month\"\n\
         [report_window]\n\
         x = 120\n\
         y = 180\n\
         w = 1640\n\
         h = 1100\n",
    )
    .expect("a pre-state-flag layout must still deserialize");
    let legacy_geometry = legacy
        .report_window
        .expect("the legacy report geometry must survive the upgrade");
    assert_eq!(
        (
            legacy_geometry.x,
            legacy_geometry.y,
            legacy_geometry.w,
            legacy_geometry.h
        ),
        (120, 180, 1640, 1100),
        "missing state flags must not cost the surrounding remembered rectangle"
    );
    assert!(
        !legacy_geometry.maximized && !legacy_geometry.fullscreen,
        "missing state flags must retain the windowed default"
    );
    assert_eq!(
        legacy.analytics_period.as_deref(),
        Some("p-cur-month"),
        "missing geometry state flags must not discard neighbouring layout preferences"
    );

    let quoted: WindowLayout = toml::from_str(
        "analytics_period = \"p-cur-month\"\n\
         [report_window]\n\
         x = 120\n\
         y = 180\n\
         w = 1640\n\
         h = 1100\n\
         maximized = \"true\"\n",
    )
    .expect("a quoted maximized flag must not reject the complete layout");
    assert!(
        quoted
            .report_window
            .is_some_and(|geometry| geometry.maximized),
        "a quoted true maximized flag must restore the user's intended state"
    );
    assert_eq!(
        quoted.analytics_period.as_deref(),
        Some("p-cur-month"),
        "a quoted geometry state flag must preserve neighbouring layout preferences"
    );

    let windowed = WindowLayout {
        report_window: Some(GeomRect {
            x: 120,
            y: 180,
            w: 1640,
            h: 1100,
            maximized: false,
            fullscreen: false,
            display_uuid: None,
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&windowed).expect("a windowed layout must serialize");
    assert!(
        !encoded.contains("maximized =") && !encoded.contains("fullscreen ="),
        "an untouched windowed geometry must preserve the legacy TOML shape"
    );
}

/// The trade window opens on ITS OWN captions, not on the main chart's.
///
/// This is the whole reason the kind exists: a chart drawing a market that stopped moving hours ago
/// cannot be read with captions stating what funding costs and what traded in the last minute. The
/// built-in set states what the picture IS and what the trade WAS.
#[test]
fn the_trade_window_falls_back_to_its_own_captions() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelField, ChartLabelsCfg};

    let layout = WindowLayout::default();
    let trade = layout.chart_labels_for(ChartTabKind::Trade);
    assert_eq!(trade, &ChartLabelsCfg::trade_default());
    assert_ne!(
        trade, &layout.chart_labels,
        "the trade window must not inherit the live chart's captions"
    );
    // It prints the trade, and none of the live figures the main default opens with.
    for field in [
        ChartLabelField::TradeStrategy,
        ChartLabelField::TradeDetect,
        ChartLabelField::TradeSellReason,
    ] {
        assert!(
            trade.any_drawn(|f| f == field),
            "the built-in trade set does not print {field:?}"
        );
    }
    for field in [
        ChartLabelField::Funding,
        ChartLabelField::WindowBuyVolume,
        ChartLabelField::OpenPnlMoney,
        ChartLabelField::StrategyFilters,
    ] {
        assert!(
            !trade.any_drawn(|f| f == field),
            "the built-in trade set prints the live figure {field:?}"
        );
    }
    // AddTo — the one kind that ships no captions of its own — still follows Main, which the split
    // has not touched.
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::AddTo),
        &layout.chart_labels
    );

    // EVERY module of this set lives over the PLOT. Width is shared inside a ZONE, so a module
    // left in the control strip cannot see the detect line over the plot: neither yields and they
    // overlap.
    use crate::config::chart_labels::LabelZone;
    for row in trade.rows.iter().take_while(|row| !row.is_blank()) {
        assert_eq!(
            row.zone,
            LabelZone::ChartTop,
            "module {:?} is not over the plot",
            row.preset
        );
    }
}

/// The shipped trade set names the core between the coin and the venue, and a set the reader has
/// STORED for the trade window is read back exactly as written through a save and a load.
///
/// Two trade windows of different cores sit side by side, and the header says only the coin and the
/// close time, so the shipped caption is what tells them apart. The stored half is the contract of
/// a new display feature: an absent setting takes the new default, a stored one is never rewritten
/// — a reader who removed the core from their trade set keeps it removed, through a save and load.
#[test]
fn the_shipped_trade_set_names_the_core_and_a_stored_one_survives_a_save_and_load() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelField, ChartLabelsCfg, LabelAlign, LabelZone};

    let layout = WindowLayout::default();
    let shipped = layout.chart_labels_for(ChartTabKind::Trade);
    let block = shipped
        .rows
        .iter()
        .find(|row| row.parts.iter().any(|p| p.field == ChartLabelField::Coin))
        .expect("the instrument block");
    let order: Vec<ChartLabelField> = block
        .parts
        .iter()
        .map(|p| p.field)
        .filter(|f| *f != ChartLabelField::None)
        .collect();
    assert_eq!(
        order,
        [
            ChartLabelField::Coin,
            ChartLabelField::Core,
            ChartLabelField::Venue
        ],
        "the instrument block reads coin, core, venue"
    );

    // A reader's own trade set without the core, written and read back through the file format.
    let mut own = ChartLabelsCfg::empty();
    own.push_row(
        ChartLabelField::Coin,
        LabelZone::ChartTop,
        LabelAlign::Right,
    );
    own.push_row(
        ChartLabelField::Venue,
        LabelZone::ChartTop,
        LabelAlign::Right,
    );
    own.sanitize();
    let mut stored = WindowLayout::default();
    stored.store_chart_labels(ChartTabKind::Trade, own.clone());
    let text = toml::to_string(&stored).expect("the layout serializes");
    let loaded: WindowLayout = toml::from_str(&text).expect("the layout loads");
    let kept = loaded.chart_labels_for(ChartTabKind::Trade);
    assert_eq!(kept, &own, "a stored trade set is read back as written");
    assert!(
        !kept.any_drawn(|f| f == ChartLabelField::Core),
        "the new default must not put the core back into a stored set"
    );
}

/// Setting ANOTHER kind's default freezes the trade window at what IT was showing — its own set —
/// and never at Main's.
///
/// The freeze exists so kinds stop moving together the moment they are separated. Copying Main's
/// value into every kind would do the opposite here: the reader would set the main chart's captions
/// and find the trade window wearing them, which is the exact surprise this kind removes.
#[test]
fn separating_the_kinds_does_not_hand_the_trade_window_mains_captions() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::ChartLabelsCfg;

    let mut layout = WindowLayout::default();
    let mut pressed = ChartLabelsCfg::empty();
    pressed.push_preset(crate::config::chart_labels::LabelPreset::Scale);
    assert!(layout.set_chart_labels_default(ChartTabKind::Main, pressed.clone()));

    assert_eq!(layout.chart_labels_for(ChartTabKind::Main), &pressed);
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::Trade),
        &ChartLabelsCfg::trade_default(),
        "the trade window kept its own set when the kinds were separated"
    );
    // And the one tab kind that follows Main kept the set it was showing at that moment, which IS
    // Main's old one. A comparison is skipped by the freeze for the trade window's reason.
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::AddTo),
        &ChartLabelsCfg::default()
    );
    assert!(
        layout.chart_defaults_compare.chart_labels.is_none(),
        "a comparison ships its own captions and must not be frozen at a copy of Main's"
    );
    // The trade window's slot stays EMPTY rather than frozen at a copy of the shipped set: it does
    // not follow Main, so there is nothing to separate it from — and a copy taken today would
    // outlive every later improvement to that set.
    assert!(
        layout.chart_defaults_trade.chart_labels.is_none(),
        "a kind that ships its own captions must not be frozen at a copy of them"
    );

    // Its own default, once set, wins over the built-in set like any other kind's.
    let mut own = ChartLabelsCfg::empty();
    own.push_preset(crate::config::chart_labels::LabelPreset::Instrument);
    assert!(layout.set_chart_labels_default(ChartTabKind::Trade, own.clone()));
    assert_eq!(layout.chart_labels_for(ChartTabKind::Trade), &own);
}

/// Storing what ONE view shows must not separate the other kinds behind the user's back.
///
/// The ⧉ press is a deliberate statement about several kinds and says so in its own wording; a
/// right-click caption toggle inside a window is a statement about that window only. Routing the
/// second through the first froze the tab kinds at Main's captions as a side effect.
#[test]
fn storing_one_kinds_captions_separates_nothing() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelsCfg, LabelPreset};

    let mut layout = WindowLayout::default();
    let mut edited = ChartLabelsCfg::empty();
    edited.push_preset(LabelPreset::Trade);
    assert!(layout.store_chart_labels(ChartTabKind::Trade, edited.clone()));

    assert_eq!(layout.chart_labels_for(ChartTabKind::Trade), &edited);
    // The tab kinds are untouched: they still FOLLOW Main rather than holding a frozen copy of it.
    assert!(layout.chart_defaults_addto.chart_labels.is_none());
    assert!(layout.chart_defaults_compare.chart_labels.is_none());

    // And the press that IS meant to separate them still does.
    assert!(layout.set_chart_labels_default(ChartTabKind::Main, edited.clone()));
    assert!(layout.chart_defaults_addto.chart_labels.is_some());
}

/// The candle and graphics twins of the no-separation store behave as the caption one does.
///
/// The trade window's settings rows write through these on every click; run through the ⧉
/// setters instead, the first click would freeze the tab kinds at Main's current values.
#[test]
fn storing_one_kinds_candles_or_graphics_separates_nothing() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::market::candles::{CANDLE_MODE_OUTLINE, CandleViewCfg};

    let mut layout = WindowLayout::default();
    let candles = CandleViewCfg {
        mode: CANDLE_MODE_OUTLINE,
        ..CandleViewCfg::default()
    };
    assert!(layout.store_candle_view(ChartTabKind::Trade, candles));
    assert!(
        !layout.store_candle_view(ChartTabKind::Trade, candles),
        "same value: not moved"
    );
    assert_eq!(layout.candle_view_for(ChartTabKind::Trade), candles);
    assert!(layout.chart_defaults_addto.candle_view.is_none());
    assert!(layout.chart_defaults_compare.candle_view.is_none());

    let graphics = ChartGraphicsCfg {
        hide_order_move_history: true,
        ..ChartGraphicsCfg::default()
    };
    assert!(layout.store_chart_graphics(ChartTabKind::Trade, graphics));
    assert_eq!(layout.chart_graphics_for(ChartTabKind::Trade), graphics);
    assert!(layout.chart_defaults_addto.chart_graphics.is_none());
    assert!(layout.chart_defaults_compare.chart_graphics.is_none());

    // Main's base fields take the value directly, and the reset empties a kind's slot.
    assert!(layout.store_chart_graphics(ChartTabKind::Main, graphics));
    assert_eq!(layout.chart_graphics, graphics);
    assert!(layout.reset_candle_view_default(ChartTabKind::Trade));
    assert_eq!(
        layout.candle_view_for(ChartTabKind::Trade),
        layout.candle_view
    );
}

/// A comparison opens on ITS OWN captions, not on the main chart's.
///
/// Several panes of one coin stand side by side there, each a third of the usual width: the live
/// default's per-market blocks are printed once per pane, and what tells the panes apart — the
/// venue, the scale, the spread against the anchor — is what the tab is read by.
#[test]
fn a_comparison_falls_back_to_its_own_captions() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelField, ChartLabelsCfg};

    let layout = WindowLayout::default();
    let compare = layout.chart_labels_for(ChartTabKind::Compare);
    assert_eq!(compare, &ChartLabelsCfg::compare_default());
    assert_ne!(
        compare, &layout.chart_labels,
        "a comparison must not inherit the main chart's captions"
    );
    // It prints what a comparison is read by, including the one field that has nothing to say
    // anywhere else.
    for field in [
        ChartLabelField::CompareDelta,
        ChartLabelField::ArbColumn,
        ChartLabelField::ScaleBadge,
    ] {
        assert!(
            compare.any_drawn(|f| f == field),
            "the built-in comparison set does not print {field:?}"
        );
    }
    // And none of the per-market blocks that would be repeated in every pane.
    for field in [
        ChartLabelField::WindowBuyVolume,
        ChartLabelField::SessionProfit,
        ChartLabelField::Funding,
        ChartLabelField::StrategyFilters,
    ] {
        assert!(
            !compare.any_drawn(|f| f == field),
            "the built-in comparison set repeats the per-market figure {field:?} in every pane"
        );
    }
    // AddTo is the only tab kind left following Main.
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::AddTo),
        &layout.chart_labels
    );
}

/// Resetting one kind's default puts THAT kind back on the shipped set and leaves its neighbours
/// exactly where they were.
///
/// This is the only way back to a shipped set once a default has been stored over it — a profile
/// that pressed "make default" once holds a frozen copy in every kind — so it has to be reachable
/// per kind, and it must never be a way to lose the other three.
#[test]
fn resetting_one_kinds_captions_leaves_the_other_kinds_alone() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelsCfg, LabelPreset};

    let mut layout = WindowLayout::default();
    let mut mine = ChartLabelsCfg::empty();
    mine.push_preset(LabelPreset::Scale);
    assert!(layout.set_chart_labels_default(ChartTabKind::Compare, mine.clone()));
    let mut windows = ChartLabelsCfg::empty();
    windows.push_preset(LabelPreset::Funding);
    assert!(layout.set_chart_labels_default(ChartTabKind::AddTo, windows.clone()));
    assert_eq!(layout.chart_labels_for(ChartTabKind::Compare), &mine);

    assert!(layout.reset_chart_labels_default(ChartTabKind::Compare));
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::Compare),
        &ChartLabelsCfg::compare_default(),
        "an emptied slot must fall back to the kind's own shipped set"
    );
    // Emptied rather than filled with a copy: a later build that improves the shipped set has to
    // reach this profile.
    assert!(layout.chart_defaults_compare.chart_labels.is_none());
    // The neighbours kept every value they held.
    assert_eq!(layout.chart_labels_for(ChartTabKind::AddTo), &windows);
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::Trade),
        &ChartLabelsCfg::trade_default()
    );
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::Main),
        &ChartLabelsCfg::default()
    );
    // Nothing left to remove, so a second press moves nothing and must not dirty the file.
    assert!(!layout.reset_chart_labels_default(ChartTabKind::Compare));
}

/// Resetting MAIN takes the shipped value — its default is the base field and cannot be emptied —
/// and must not drag the kinds that were following it along.
#[test]
fn resetting_main_takes_the_shipped_set_without_moving_the_others() {
    use crate::config::chart_defaults::ChartTabKind;
    use crate::config::chart_labels::{ChartLabelsCfg, LabelPreset};
    use crate::market::candles::CandleViewCfg;

    let mut layout = WindowLayout::default();
    let mut mine = ChartLabelsCfg::empty();
    mine.push_preset(LabelPreset::Instrument);
    assert!(layout.set_chart_labels_default(ChartTabKind::Main, mine.clone()));
    let mut windows = ChartLabelsCfg::empty();
    windows.push_preset(LabelPreset::Position);
    assert!(layout.set_chart_labels_default(ChartTabKind::AddTo, windows.clone()));

    assert!(layout.reset_chart_labels_default(ChartTabKind::Main));
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::Main),
        &ChartLabelsCfg::default()
    );
    assert_eq!(
        layout.chart_labels_for(ChartTabKind::AddTo),
        &windows,
        "resetting the main chart must not reach into another kind's stored default"
    );

    // The same for a setting no kind ships its own of: emptying a non-Main slot returns it to
    // FOLLOWING Main rather than to a value of its own.
    let dense = CandleViewCfg {
        tf_min: 1,
        ..CandleViewCfg::default()
    };
    assert!(layout.set_candle_view_default(ChartTabKind::Compare, dense));
    assert_eq!(layout.candle_view_for(ChartTabKind::Compare), dense);
    assert!(layout.reset_candle_view_default(ChartTabKind::Compare));
    assert_eq!(
        layout.candle_view_for(ChartTabKind::Compare),
        layout.candle_view
    );
}

/// `WindowLayout` must stay SMALL, because it is moved on the stack.
///
/// It is loaded, cloned for snapshots and handed to the persistence pass, so its size is paid
/// several frames deep on the main thread. Each `ChartTabDefaults` carries a whole caption
/// configuration — a fixed array of sixteen rows of eight captions, over six kilobytes by value —
/// and inlining a FOURTH one (the trade window's) is what overflowed that stack at startup: the
/// application built, tested green, and died before its first frame. They are boxed for that
/// reason, and this is the guard that says so before the next kind is added.
///
/// The ceiling is deliberately loose: it fails on another multi-kilobyte block being inlined, not
/// on a field or two.
#[test]
fn the_layout_stays_off_the_stack() {
    let size = std::mem::size_of::<WindowLayout>();
    assert!(
        size <= 12 * 1024,
        "WindowLayout grew to {size} bytes — box the block that was added, or the main thread's \
         stack overflows before the first frame"
    );
}

/// A `layout.toml` written before the API-quota axis existed must still load, and must load with
/// the axis ARMED. Both sections below are copied verbatim from a real pre-change file: `warn_axes`
/// carries no struct-level `#[serde(default)]`, so a field without its own default would make the
/// whole document fail to parse and silently reset every window, table and warning setting the user
/// has.
#[test]
fn a_layout_written_before_the_quota_axis_still_loads() {
    let axes: WarnAxesCfg = toml::from_str(
        "cpu = true\nmem = true\nconn = true\nping = true\nexch = true\napi = true\n",
    )
    .expect("an old warn_axes section must parse");
    assert!(
        axes.api_quota,
        "a new axis arrives ON, like every other one in this struct"
    );

    let params: WarnParams = toml::from_str(
        "[api]\nsound = \"yes_mast\"\ndays = 7\n\n[cpu]\nchart = true\npct = 90\nhold = 5\n",
    )
    .expect("an old warn_params section must parse");
    assert_eq!(
        params.api_quota,
        ApiQuotaWarn::default(),
        "the missing axis falls back to its default floor rather than to zero, which would warn on \
         every quota ever published"
    );
    assert_eq!(params.api_quota.min, 5_000);
}

/// Dropping the stored false value would re-enable neighbours after every reopen.
#[test]
fn trade_window_other_trades_preserves_false_and_defaults_on() {
    let old: WindowLayout = toml::from_str("").expect("legacy layout");
    assert!(old.trade_window_other_trades.unwrap_or(true));
    let saved: WindowLayout =
        toml::from_str("trade_window_other_trades = false").expect("disabled");
    let encoded = toml::to_string(&saved).expect("serialize preference");
    let reopened: WindowLayout = toml::from_str(&encoded).expect("reopen preference");
    assert_eq!(reopened.trade_window_other_trades, Some(false));
}

/// The two later trade-window switches: absent reads as OFF, a saved value survives a round trip,
/// and a malformed hand edit is dropped rather than failing the whole layout.
#[test]
fn trade_window_fit_and_hide_rail_default_off_and_round_trip() {
    let old: WindowLayout = toml::from_str("").expect("legacy layout");
    assert!(!old.trade_window_fit.unwrap_or(false));
    assert!(!old.trade_window_hide_rail.unwrap_or(false));
    let saved: WindowLayout =
        toml::from_str("trade_window_fit = true\ntrade_window_hide_rail = true").expect("on");
    let encoded = toml::to_string(&saved).expect("serialize preference");
    let reopened: WindowLayout = toml::from_str(&encoded).expect("reopen preference");
    assert_eq!(reopened.trade_window_fit, Some(true));
    assert_eq!(reopened.trade_window_hide_rail, Some(true));
    let bad: WindowLayout = toml::from_str("trade_window_fit = \"yes\"").expect("lenient");
    assert_eq!(bad.trade_window_fit, None);
    // The tick switch reads the other way round: absent is ON.
    assert!(old.trade_window_ticks.unwrap_or(true));
    let off: WindowLayout = toml::from_str("trade_window_ticks = false").expect("off");
    assert_eq!(off.trade_window_ticks, Some(false));
}

/// The corridor switch reads absent as OFF, the tuner pane's rail reads absent as HIDDEN, and
/// both survive a round trip without touching the window's own rail switch.
#[test]
fn the_corridor_and_the_tuner_panes_rail_read_their_own_defaults() {
    let old: WindowLayout = toml::from_str("").expect("legacy layout");
    assert!(!old.trade_window_moonshot_zone.unwrap_or(false));
    assert!(old.analytics_trade_hide_rail.unwrap_or(true));
    let saved: WindowLayout =
        toml::from_str("trade_window_moonshot_zone = true\nanalytics_trade_hide_rail = false")
            .expect("set");
    let encoded = toml::to_string(&saved).expect("serialize preference");
    let reopened: WindowLayout = toml::from_str(&encoded).expect("reopen preference");
    assert_eq!(reopened.trade_window_moonshot_zone, Some(true));
    assert_eq!(reopened.analytics_trade_hide_rail, Some(false));
    assert_eq!(reopened.trade_window_hide_rail, None);
    let bad: WindowLayout = toml::from_str("trade_window_moonshot_zone = 1").expect("lenient");
    assert_eq!(bad.trade_window_moonshot_zone, None);
}

/// The trade captions read absent as ON in a window and OFF in the tuner pane, and each slot
/// survives a round trip without touching the other.
#[test]
fn the_trade_captions_read_their_own_defaults_per_host() {
    let old: WindowLayout = toml::from_str("").expect("legacy layout");
    assert!(old.trade_window_labels.unwrap_or(true));
    assert!(!old.analytics_trade_labels.unwrap_or(false));
    let saved: WindowLayout =
        toml::from_str("trade_window_labels = false\nanalytics_trade_labels = true").expect("set");
    let encoded = toml::to_string(&saved).expect("serialize preference");
    let reopened: WindowLayout = toml::from_str(&encoded).expect("reopen preference");
    assert_eq!(reopened.trade_window_labels, Some(false));
    assert_eq!(reopened.analytics_trade_labels, Some(true));
    let bad: WindowLayout = toml::from_str("analytics_trade_labels = \"on\"").expect("lenient");
    assert_eq!(bad.analytics_trade_labels, None);
}

/// `layout.rs:ChartGraphicsCfg::candle_volume_sides` — the serde default is OFF while `Default`
/// is ON, on purpose: a file without the key predates the switch and its style alone said
/// whether the band drew, so reading the key as ON there would open every user who had the band
/// off on it. A fresh profile, by contrast, opens on the band.
#[test]
fn a_file_without_the_sides_key_leaves_the_style_to_decide() {
    use crate::market::candles::VOLUME_STYLE_OFF;
    let old: WindowLayout = toml::from_str("[chart_graphics]\ncandle_volume_style = 0\n").unwrap();
    assert_eq!(old.chart_graphics.candle_volume_style, VOLUME_STYLE_OFF);
    assert!(!old.chart_graphics.candle_volume_sides);
    assert!(ChartGraphicsCfg::default().candle_volume_sides);
}

/// Protects `layout.rs:WindowLayout::{alert_duration_s,alert_repeat}` across a restart.
///
/// Breakage this pins: dropping the fields, marking them `#[serde(skip)]`, or leaving them as
/// panel-local integers. The Alerts steppers would still move a number on screen, then reset on
/// rebuild and on every launch, which is the bug that made the controls look hardcoded.
#[test]
fn figure_alert_duration_and_repeat_survive_toml_round_trip() {
    let mut layout = WindowLayout::default();
    assert_eq!(layout.alert_duration_s, None);
    assert_eq!(layout.alert_repeat, None);
    assert_eq!(
        resolve_alert_duration_s(layout.alert_duration_s),
        ALERT_DURATION_S_DEFAULT
    );
    assert_eq!(
        resolve_alert_repeat(layout.alert_repeat),
        ALERT_REPEAT_DEFAULT
    );

    layout.alert_duration_s = Some(45);
    layout.alert_repeat = Some(4);
    let encoded = toml::to_string(&layout).expect("WindowLayout must serialize to TOML");
    let decoded: WindowLayout =
        toml::from_str(&encoded).expect("serialized WindowLayout must deserialize");
    assert_eq!(decoded.alert_duration_s, Some(45));
    assert_eq!(decoded.alert_repeat, Some(4));
    assert_eq!(resolve_alert_duration_s(decoded.alert_duration_s), 45);
    assert_eq!(resolve_alert_repeat(decoded.alert_repeat), 4);
}

/// A hand-edited duration or repeat must not take the rest of `layout.toml` with it, and an
/// absent pair must keep the MoonBot defaults rather than the old 1-second floor.
///
/// Mutation: drop `deserialize_with = "de_lenient_u32"`. A quoted `"45"` would fail the whole
/// document. Mutation: resolve a missing key as 0 or 1. A strategy-less figure alert would flash
/// for a second again on every profile that never stored the field.
#[test]
fn a_hand_written_figure_alert_setting_cannot_discard_the_saved_layout() {
    let empty: WindowLayout = toml::from_str("alert_sound = \"ding1\"\n").expect("absent keys");
    assert_eq!(empty.alert_duration_s, None);
    assert_eq!(empty.alert_repeat, None);
    assert_eq!(
        resolve_alert_duration_s(empty.alert_duration_s),
        ALERT_DURATION_S_DEFAULT
    );
    assert_eq!(
        resolve_alert_repeat(empty.alert_repeat),
        ALERT_REPEAT_DEFAULT
    );
    assert_eq!(empty.alert_sound, "ding1");

    for (written, duration, repeat) in [
        ("alert_duration_s = 45", Some(45), None),
        ("alert_repeat = \"3\"", None, Some(3)),
        ("alert_repeat = 0", None, Some(0)),
        ("alert_duration_s = 0.7", None, None),
        ("alert_repeat = true", None, None),
        ("alert_duration_s = -5", None, None),
    ] {
        let doc = format!("alert_sound = \"ding1\"\n{written}\n");
        let decoded: WindowLayout = toml::from_str(&doc)
            .unwrap_or_else(|e| panic!("{written:?} must not fail the whole document: {e}"));
        assert_eq!(decoded.alert_duration_s, duration, "{written:?}: duration");
        assert_eq!(decoded.alert_repeat, repeat, "{written:?}: repeat");
        assert_eq!(
            decoded.alert_sound, "ding1",
            "{written:?} discarded a neighbouring setting"
        );
    }

    assert_eq!(resolve_alert_duration_s(Some(0)), ALERT_DURATION_S_MIN);
    assert_eq!(resolve_alert_duration_s(Some(9_999)), ALERT_DURATION_S_MAX);
    assert_eq!(resolve_alert_repeat(Some(0)), 0);
    assert_eq!(resolve_alert_repeat(Some(9_999)), ALERT_REPEAT_MAX);
}

/// The By coin axis' settings round-trip whole, and a malformed block costs only itself.
#[test]
fn the_coins_axis_settings_round_trip_and_never_cost_the_layout() {
    let saved = WindowLayout {
        analytics_coins: Some(CoinsAxisLayout {
            min_trades: Some(12),
            hide_zero: Some(false),
            pick_min_trades: Some(8),
            pick_holdout_pct: Some(40),
            pick_black: Some(true),
            pick_white: Some(true),
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load back");
    assert_eq!(decoded.analytics_coins, saved.analytics_coins);

    let partial: WindowLayout =
        toml::from_str("[analytics_coins]\nmin_trades = 3\n").expect("a partial block");
    assert_eq!(
        partial.analytics_coins,
        Some(CoinsAxisLayout {
            min_trades: Some(3),
            ..CoinsAxisLayout::default()
        })
    );

    let broken: WindowLayout = toml::from_str(
        "analytics_period = \"p-cur-month\"\n[analytics_coins]\nmin_trades = \"many\"\n",
    )
    .expect("a malformed block must not cost the layout");
    assert_eq!(broken.analytics_coins, None);
    assert_eq!(broken.analytics_period.as_deref(), Some("p-cur-month"));
}

/// The Backtest axis keeps its settings in a slot of its own: a layout written before it opens
/// that axis on the defaults and leaves the first axis as it was, and neither writes the other's.
///
/// Mutation: read both axes out of one key — the old file's restarts would show on both.
#[test]
fn the_backtest_axis_has_its_own_slot_and_an_old_layout_keeps_the_first() {
    let old: WindowLayout = toml::from_str(
        "[analytics_ticks]\niters = 40\nlocked = ['SellPrice']\n\
         [analytics_strat_cols_modes4]\nfilter = 1\ncoins = 2\ntime = 3\nticks = 4\n",
    )
    .expect("a layout written before the axis");
    assert_eq!(old.analytics_ticks.as_ref().unwrap().iters, Some(40));
    assert_eq!(old.analytics_backtest, None);
    let cols = old.analytics_strat_cols_modes4.expect("the masks");
    assert_eq!((cols.ticks, cols.backtest), (Some(4), None));

    let both = WindowLayout {
        analytics_backtest: Some(TicksAxisLayout {
            exchanges: Some(ExchangePick {
                picked: vec!["2:00000000".into(), "4:00000000".into()],
                beside: vec!["2:00000000".into()],
            }),
            iters: Some(7),
            listings: [(
                "4:00000000".to_string(),
                [("IVVUSDT".to_string(), 1_797_500_400_000)].into(),
            )]
            .into(),
            ..TicksAxisLayout::default()
        }),
        ..old
    };
    let encoded = toml::to_string(&both).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load back");
    assert_eq!(decoded.analytics_ticks, both.analytics_ticks);
    assert_eq!(decoded.analytics_backtest, both.analytics_backtest);
    let broken: WindowLayout = toml::from_str(
        "[analytics_backtest]\niters = 7\n[analytics_backtest.listings]\n\"4:0\" = \"soon\"\n",
    )
    .expect("a map written wrong costs only itself");
    let broken = broken.analytics_backtest.expect("the block");
    assert_eq!((broken.iters, broken.listings.len()), (Some(7), 0));
}

/// The Entry/Exit axis' settings survive their own round trip, a config without them opens on
/// the defaults, and a block written wrong costs only itself.
#[test]
fn the_ticks_axis_settings_round_trip_and_never_cost_the_layout() {
    let saved = WindowLayout {
        analytics_ticks: Some(TicksAxisLayout {
            iters: Some(40),
            dd_worse_pct: Some(12.5),
            wr_worse_pct: Some(35.0),
            locked: vec!["SellPrice".to_string()],
            selected_field: Some("StopLoss".to_string()),
            trade_open: true,
            allow_closer_corridor: true,
            exit_under_every_entry: true,
            manual_refresh: true,
            model: crate::db::tuner::ticks::ModelSettings {
                latency_ms: 250.0,
                entry_method: crate::db::tuner::ticks::EntryMethod::Shift,
                ..Default::default()
            },
            ..TicksAxisLayout::default()
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load back");
    assert_eq!(decoded.analytics_ticks, saved.analytics_ticks);

    let old: WindowLayout = toml::from_str("analytics_period = \"p-cur-month\"\n").unwrap();
    assert_eq!(old.analytics_ticks, None);

    // A missing or malformed single-field choice must preserve the checkbox selection.
    for extra in ["", "selected_field = 123"] {
        let text = format!("[analytics_ticks]\nlocked = ['SellPrice']\n{extra}");
        let layout: WindowLayout = toml::from_str(&text).unwrap();
        let ticks = layout.analytics_ticks.unwrap();
        assert_eq!(ticks.locked, ["SellPrice"]);
        assert_eq!(ticks.selected_field, None);
    }

    // A block written before the corridor switch existed keeps the guard on.
    let before: WindowLayout =
        toml::from_str("[analytics_ticks]\niters = 40\n").expect("a block without the switch");
    assert!(
        !before
            .analytics_ticks
            .as_ref()
            .expect("the block")
            .allow_closer_corridor
    );
    // And the screen of a search of both groups on.
    assert!(
        !before
            .analytics_ticks
            .as_ref()
            .expect("the block")
            .exit_under_every_entry
    );
    // And the live recounts it had: "recount on request only" starts off.
    assert!(
        !before
            .analytics_ticks
            .as_ref()
            .expect("the block")
            .manual_refresh
    );

    let partial: WindowLayout =
        toml::from_str("[analytics_ticks.model]\nlatency_ms = 150.0\n").expect("a partial block");
    let model = partial.analytics_ticks.expect("the block").model;
    assert_eq!(model.latency_ms, 150.0);
    assert_eq!(
        model.ticker_period_ms,
        crate::db::tuner::ticks::exit::stops::TICKER_PERIOD_MS
    );

    let broken: WindowLayout =
        toml::from_str("analytics_period = \"p-cur-month\"\n[analytics_ticks]\niters = \"many\"\n")
            .expect("a malformed block must not reject the document");
    assert_eq!(broken.analytics_period.as_deref(), Some("p-cur-month"));
    assert_eq!(broken.analytics_ticks, None);
}

/// The search ranges typed on the Entry/Exit axis and its steps per field survive a restart; a
/// block written before they existed reads them empty; a malformed range costs that field its
/// range and nothing else of the axis, and a malformed step count only itself.
#[test]
fn the_ticks_axis_ranges_round_trip_and_a_bad_one_costs_only_itself() {
    use crate::db::tuner::ticks::params::range::TickRange;
    let saved = WindowLayout {
        analytics_ticks: Some(TicksAxisLayout {
            iters: Some(40),
            steps_per_param: Some(30),
            ranges: [
                (
                    "SellPrice".to_string(),
                    TickRange {
                        from: Some(0.5),
                        to: Some(3.0),
                        step: None,
                    },
                ),
                (
                    "SellLevelCount".to_string(),
                    TickRange {
                        step: Some(1.0),
                        ..TickRange::default()
                    },
                ),
            ]
            .into(),
            ..TicksAxisLayout::default()
        }),
        ..WindowLayout::default()
    };
    let encoded = toml::to_string(&saved).expect("the layout must serialize");
    let decoded: WindowLayout = toml::from_str(&encoded).expect("its own output must load back");
    assert_eq!(decoded.analytics_ticks, saved.analytics_ticks);

    let before: WindowLayout = toml::from_str(
        "[analytics_ticks]
iters = 40
",
    )
    .expect("a block without the ranges");
    let before = before.analytics_ticks.expect("the block");
    assert!(before.ranges.is_empty() && before.steps_per_param.is_none());

    let bad = toml::from_str::<WindowLayout>(
        "[analytics_ticks]
iters = 40
steps_per_param = \"lots\"
         [analytics_ticks.ranges.SellPrice]
from = 0.5
to = 3
         [analytics_ticks.ranges.StopLoss]
from = \"low\"
",
    )
    .expect("a malformed range must not reject the document")
    .analytics_ticks
    .expect("a malformed range must not cost the axis its block");
    assert_eq!(bad.iters, Some(40));
    assert_eq!(bad.steps_per_param, None);
    assert_eq!(
        bad.ranges.get("SellPrice"),
        Some(&TickRange {
            from: Some(0.5),
            to: Some(3.0),
            step: None,
        }),
        "an integer edge reads as a number"
    );
    assert!(!bad.ranges.contains_key("StopLoss"));
}
