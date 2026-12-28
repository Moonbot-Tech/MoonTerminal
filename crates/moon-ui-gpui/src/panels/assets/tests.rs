//! Regression tests for Assets state and presentation contracts.

use std::collections::{HashMap, HashSet};

/// Measure the cold market-row ownership and default sort for 3000 visible holdings.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_assets_collect_3k() {
    use super::AssetEntry;
    use super::collect::{market_rows, sort_by_value};
    use crate::test_support::{bench, fixtures::PanelFixture};

    let fixture = PanelFixture::new(20, 100, 0, 3000, 0);
    bench::measure("assets_collect_3k_cold_market_rows", 24, || {
        let mut rows: Vec<_> = fixture
            .sessions
            .iter()
            .flat_map(|session| {
                let core = fixture.store.core(session.id).unwrap();
                market_rows(&core.assets.rows, false, 0.0).map(move |row| AssetEntry {
                    core: session.id,
                    core_name: session.name.clone(),
                    value: row.value_usdt,
                    display_value: row.value_usdt,
                    free: None,
                    market_exists: true,
                    row,
                })
            })
            .collect();
        sort_by_value(&mut rows);
        assert_eq!(rows.len(), 3000);
        rows
    });
}

use super::{
    global_query_cores, global_wallet_core, reconcile_retained_assets_state,
    resolve_workspace_wallet_core, roster_width, wallets::wallet_count_label,
};

/// Synthetic unique ids make every configured setting independently observable without keys.
pub(super) fn synthetic_servers() -> Vec<moon_core::config::ServerConfig> {
    (1..=200)
        .map(|id| moon_core::config::ServerConfig {
            id,
            uid: id,
            name: format!("Synthetic {id}"),
            active: true,
            feed: Default::default(),
            key: moon_core::config::Secret::new(""),
            replacement_key: None,
            endpoint_override: String::new(),
            endpoint_to_station: false,
            group: "Synthetic".into(),
            market: "BTCUSDT".into(),
            color: [0, 0, 0],
            synthetic: true,
            chart_bundle: String::new(),
            default_alert_strategy: 0,
            own_trade_config: false,
            strat_slots: None,
            manual_strategy: None,
            trade: None,
            transport: None,
            workspace_membership: Default::default(),
            total_mode: Default::default(),
        })
        .collect()
}

/// Removing the selection predicate from `global_query_cores` keeps unticked cores in requests,
/// rows and balances. Exercise the same toggle helper as the picker and retain canonical order.
#[test]
fn global_assets_query_tracks_untick_retick_and_all() {
    let cores = vec![(3, "Alpha".into()), (1, "Beta".into()), (2, "Gamma".into())];
    let mut selected = HashSet::from([1, 2, 3]);

    crate::controls::toggle_core_selection(&mut selected, Some(1));
    assert_eq!(
        global_query_cores(cores.clone(), &selected),
        vec![(3, "Alpha".into()), (2, "Gamma".into())]
    );
    crate::controls::toggle_core_selection(&mut selected, Some(1));
    assert_eq!(global_query_cores(cores.clone(), &selected), cores);

    crate::controls::toggle_core_selection(&mut selected, Some(3));
    crate::controls::toggle_core_selection(&mut selected, Some(2));
    assert_eq!(
        global_query_cores(cores.clone(), &selected),
        vec![(1, "Beta".into())]
    );
    crate::controls::toggle_core_selection(&mut selected, None);
    assert_eq!(global_query_cores(cores.clone(), &selected), cores);
}

/// Returning the retained wallet core unconditionally shows a hidden core's balances beneath
/// another core's label and rejects its transfers. Re-ticking must restore the retained pick.
#[test]
fn global_assets_wallet_target_follows_filtered_query() {
    let cores = vec![(3, "Alpha".into()), (1, "Beta".into()), (2, "Gamma".into())];
    let retained = Some(1);
    let mut selected = HashSet::from([1, 2, 3]);

    crate::controls::toggle_core_selection(&mut selected, Some(1));
    let filtered = global_query_cores(cores.clone(), &selected);
    assert_eq!(global_wallet_core(&filtered, retained), Some(3));
    assert_eq!(global_wallet_core(&filtered, Some(2)), Some(2));
    crate::controls::toggle_core_selection(&mut selected, Some(1));
    let restored = global_query_cores(cores.clone(), &selected);
    assert_eq!(global_wallet_core(&restored, retained), Some(1));
    crate::controls::toggle_core_selection(&mut selected, None);
    let all = global_query_cores(cores, &selected);
    assert_eq!(global_wallet_core(&all, retained), Some(1));
    assert_eq!(global_wallet_core(&[], retained), None);
}

/// Removing the standalone wallet resolver call leaves the pure decision green but disconnects
/// it from wallet snapshots and pending-transfer validation in the view.
#[test]
fn global_assets_wallet_scope_reaches_cache_and_transfer_authority() {
    let panel = strip_rust_comments(include_str!("mod.rs"));
    let wallet: String = function_source(&panel, "fn effective_wallet_core(")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(wallet.starts_with(
        "fneffective_wallet_core(&self,b:&Backend)->Option<CoreId>{ifmatches!(self.scope,AssetsScope::All){returnglobal_wallet_core(&self.query_cores(b),self.selected_core);}"
    ));
    let cache = strip_rust_comments(include_str!("cache.rs"));
    assert!(
        function_source(&cache, "fn wallet_cache_key(").contains("self.effective_wallet_core(b)")
    );
    let wallets = strip_rust_comments(include_str!("wallets.rs"));
    assert!(
        function_source(&wallets, "fn confirm_transfer(").contains("self.effective_wallet_core(")
    );
}

/// Restoring `query_cores`' global `return all` bypasses the tested predicate and leaves the
/// standalone picker cosmetic. Pin that edge and the row/balance/request consumers without GPUI.
#[test]
fn global_assets_selection_reaches_query_consumers() {
    let panel = strip_rust_comments(include_str!("mod.rs"));
    let query: String = function_source(&panel, "fn query_cores(")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(query.contains(
        "letSome(scope)=self.effective_scope(b)else{returnglobal_query_cores(all,&self.sel_cores);};"
    ));
    let cache = strip_rust_comments(include_str!("cache.rs"));
    let rebuild = function_source(&cache, "fn rebuild_cache(");
    assert!(rebuild.contains("self.request_missing_transfers(b)"));
    let (_, after) = rebuild
        .split_once("reconcile_retained_assets_state(")
        .unwrap();
    let (_, rows) = after
        .split_once("let current = self.query_cores(b)")
        .unwrap();
    assert!(rows.contains("self.collect(b, &current)"));
    assert!(rows.contains("Self::per_core(b, current)"));
    assert!(
        function_source(&cache, "fn request_missing_transfers(").contains("&self.cached_cores")
    );
}

/// `cache.rs:AssetsView::rebuild_cache` must validate retained filters and wallet detail against
/// every live group core, not the effective one-core Auto query. Replacing the full validity set
/// with `[2]` drops core 1 and prevents Classic from restoring the prior view.
#[test]
fn auto_scope_does_not_prune_classic_filter_or_wallet_core() {
    let mut filter = HashSet::from([1, 2]);
    let mut wallet = Some(1);

    let changed = reconcile_retained_assets_state(&[1, 2, 3], &[2], &mut filter, &mut wallet);

    assert!(!changed);
    assert_eq!(filter, HashSet::from([1, 2]));
    assert_eq!(wallet, Some(1));
}

/// `cache.rs:AssetsView::rebuild_cache` must pass the full validity universe as the first
/// reconciliation argument.
///
/// Mutation: replace `&valid` with `&effective` at the actual cache call. The wiring assertion
/// reddens even if the pure reconciliation helper and its direct behavior test remain unchanged.
#[test]
fn rebuild_cache_wires_full_scope_into_retained_state_reconciliation() {
    let source = include_str!("cache.rs");
    let compact: String = source.chars().filter(|ch| !ch.is_whitespace()).collect();

    assert!(compact.contains(
        "super::reconcile_retained_assets_state(&valid,&effective,&mutself.sel_cores,&mutself.selected_core,)"
    ));
}

/// `mod.rs:resolve_workspace_wallet_core` must overlay without falling back under Auto ownership.
///
/// Mutation: append `.or(retained_core)` to Auto's result. Overview exposes core 1 instead of no
/// detail, while another selected Auto core may leak the Classic target when it disappears.
#[test]
fn wallet_target_restores_classic_but_has_no_auto_overview_fallback() {
    let retained = Some(1);

    assert_eq!(
        resolve_workspace_wallet_core(false, None, retained),
        Some(1)
    );
    assert_eq!(resolve_workspace_wallet_core(true, None, retained), None);
    assert_eq!(
        resolve_workspace_wallet_core(true, Some(2), retained),
        Some(2)
    );
    assert_eq!(
        resolve_workspace_wallet_core(false, None, retained),
        Some(1)
    );
}

/// `mod.rs:reconcile_retained_assets_state` must still prune a genuinely removed core and repair
/// the wallet target. Removing either repair leaves Classic with an empty filter or dead detail.
#[test]
fn removed_core_is_pruned_from_retained_assets_state() {
    let mut filter = HashSet::from([1, 2]);
    let mut wallet = Some(1);

    let changed = reconcile_retained_assets_state(&[2, 3], &[2], &mut filter, &mut wallet);

    assert!(changed);
    assert_eq!(filter, HashSet::from([2]));
    assert_eq!(wallet, Some(2));
}

/// A deleted remembered core must fall back within the filtered list, not to a hidden full-scope
/// core. Choosing `valid.first()` here would let core 2 take over Wallets while only core 3 is
/// listed, leaving no highlighted row and refreshing a core the user did not select.
#[test]
fn removed_wallet_core_falls_back_to_the_first_listed_core() {
    let mut filter = HashSet::from([1, 3]);
    let mut wallet = Some(1);

    let changed = reconcile_retained_assets_state(&[2, 3], &[3], &mut filter, &mut wallet);

    assert!(changed);
    assert_eq!(filter, HashSet::from([3]));
    assert_eq!(wallet, Some(3));
}

/// Group Assets keeps Core shortcuts passive in Auto and validates delayed chart navigation.
///
/// Mutation: restore either Auto selection writer or replace the authorized Main request with the
/// unconditional one. A stale Assets row would then override or reveal a non-rail core.
#[test]
fn group_assets_shortcuts_cannot_bypass_the_auto_rail() {
    let panel = include_str!("mod.rs");
    let table = include_str!("table.rs");

    assert!(!panel.contains("select_auto_workspace_core"));
    assert!(!table.contains("select_auto_workspace_core"));
    assert!(table.contains("b.open_on_main_if_authorized("));
    assert!(table.contains("AssetsScope::Group(group) => Some(group.as_str())"));
    assert!(table.contains("AssetsScope::All => None"));
}

/// `roster_width.rs::DEFAULT_BASE_W` must remain the inverse-scaled shipped default, not 420.0.
///
/// Mutation: change the base width to the old rendered `420.0`. At the default Font-slider scale
/// the roster would render near 496 px instead of 420 px, silently taking width from all wallets.
#[test]
fn roster_default_renders_at_the_shipped_width_scale() {
    let rendered =
        roster_width::resolved(&HashMap::new(), roster_width::DEFAULT_BASE_W) * (13.0 / 11.0);

    assert!(
        (rendered - 420.0).abs() < 0.05,
        "the unconfigured roster must render at the old 420 px default, got {rendered}"
    );
}

/// `roster_width.rs::auto_base` must convert rendered row pixels back to base-width units.
///
/// Mutation: drop `/ scale` before `ceil`. At a raised Font slider the roster would be scaled
/// twice, consuming the wallet columns even though the measured row already fits exactly once.
#[test]
fn roster_auto_width_round_trips_rendered_pixels_through_font_scale() {
    let base = roster_width::auto_base(600.0, 20.0, 1.25);

    assert_eq!(base, 496.0);
    assert_eq!(base * 1.25, 620.0);
}

/// `roster_width.rs::auto_base` must retain the shipped rendered floor for short core names.
///
/// Mutation: clamp the automatic result to `MIN_BASE_W` instead of `DEFAULT_BASE_W`. A fresh
/// install with short names would narrow the roster below the historical 420-pixel width.
#[test]
fn roster_auto_width_keeps_the_shipped_floor_for_short_rows() {
    let rendered = roster_width::auto_base(20.0, 20.0, 13.0 / 11.0) * (13.0 / 11.0);

    assert!(
        (rendered - 420.0).abs() < 0.05,
        "short rows must retain the shipped 420 px roster width, got {rendered}"
    );
}

/// `roster_width.rs::auto_base` must cap one pathological name before it starves wallet columns.
///
/// Mutation: drop the upper clamp. A single very long core name would take nearly all horizontal
/// space and make the Spot, Futures, and Quarterly figures unreadable.
#[test]
fn roster_auto_width_caps_pathological_rows_before_the_wallet_columns_starve() {
    let rendered = roster_width::auto_base(2_000.0, 20.0, 13.0 / 11.0) * (13.0 / 11.0);

    assert!(
        rendered <= 852.0,
        "the roster cap must leave room for the three wallet columns, got {rendered} px"
    );
}

/// `roster_width.rs::auto_base` must reject unusable scale and measurement inputs.
///
/// Mutation: remove the non-finite guards. A hand-edited Font scale or invalid text measurement
/// would reach `f32::clamp`, panic on NaN, or replace the normal roster width with a bogus value.
#[test]
fn roster_auto_width_rejects_non_finite_scale_and_measurements() {
    for (case, widest_row_px, chrome_px, scale) in [
        ("zero scale", 600.0, 20.0, 0.0),
        ("NaN scale", 600.0, 20.0, f32::NAN),
        ("infinite measurement", f32::INFINITY, 20.0, 1.25),
    ] {
        assert_eq!(
            roster_width::auto_base(widest_row_px, chrome_px, scale),
            roster_width::DEFAULT_BASE_W,
            "{case} must fall back to the shipped base width"
        );
    }
}

/// `roster_width.rs::resolved` must prefer a finite user drag and skip a NaN one.
///
/// Mutation: let `auto` win before the stored width, or clamp a NaN value. A user's resized roster
/// would be overridden on every rebuild, or a hand-edited layout would panic instead of using auto.
#[test]
fn roster_resolved_preserves_finite_user_widths_and_skips_nan() {
    let auto = 460.0;
    let mut widths = HashMap::from([(roster_width::WIDTH_KEY.to_string(), 1_000.0)]);

    assert_eq!(
        roster_width::resolved(&widths, auto),
        roster_width::MAX_BASE_W,
        "a finite stored drag must win and still honour the upper drag boundary"
    );

    widths.insert(roster_width::WIDTH_KEY.to_string(), f32::NAN);
    assert_eq!(
        roster_width::resolved(&widths, auto),
        auto,
        "a NaN layout value must be ignored in favour of the measured roster width"
    );
}

/// `roster_width.rs::dragged` must convert pointer pixels back into persisted base-width units.
///
/// Mutation: drop the division by `scale`. At a raised Font slider the divider would trail the
/// cursor and persist the wrong width, so the wallet roster would jump after a restart.
#[test]
fn roster_drag_converts_rendered_pointer_delta_to_base_width() {
    let actual = roster_width::dragged(300.0, 100.0, 218.0, 13.0 / 11.0)
        .expect("finite pointer and positive scale must produce a base width");
    let expected = 300.0 + 118.0 * 11.0 / 13.0;

    assert!(
        (actual - expected).abs() < 0.01,
        "dragged base width must divide the rendered delta by scale: expected {expected}, got {actual}"
    );
    assert!(
        (actual - 418.0).abs() > 0.01,
        "dropping the scale division would persist the raw 118 px delta"
    );
    assert!(
        (actual - (300.0 + 118.0 * 13.0 / 11.0)).abs() > 0.01,
        "multiplying by scale would make the roster outpace the pointer"
    );
}

/// Extract one Rust function so source assertions cover its complete implementation branch.
///
/// Args:
///     source: Rust source containing the uniquely named function.
///     marker: Prefix identifying the function signature.
///
/// Returns:
///     The signature and balanced-brace body of the named function.
fn function_source<'a>(source: &'a str, marker: &str) -> &'a str {
    let start = source
        .find(marker)
        .expect("expected function marker in table source");
    let body_start = source[start..]
        .find('{')
        .map(|offset| start + offset)
        .expect("expected function body in table source");
    let mut depth = 0usize;

    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[start..=body_start + offset];
                }
            }
            _ => {}
        }
    }

    panic!("expected balanced function body in table source");
}

/// Remove line and nested block comments before source-contract assertions inspect a function.
///
/// Args:
///     source: Rust source text whose double-quoted literals must remain available to the
///         assertions.
///
/// Returns:
///     The source without comments, while retaining line breaks and double-quoted literals.
pub(super) fn strip_rust_comments(source: &str) -> String {
    let mut stripped = String::with_capacity(source.len());
    let mut characters = source.chars().peekable();

    while let Some(character) = characters.next() {
        if character == '"' {
            stripped.push(character);
            let mut escaped = false;
            for string_character in characters.by_ref() {
                stripped.push(string_character);
                if escaped {
                    escaped = false;
                } else if string_character == '\\' {
                    escaped = true;
                } else if string_character == '"' {
                    break;
                }
            }
            continue;
        }

        if character == '/' && characters.next_if_eq(&'/').is_some() {
            for comment_character in characters.by_ref() {
                if comment_character == '\n' {
                    stripped.push('\n');
                    break;
                }
            }
            continue;
        }

        if character == '/' && characters.next_if_eq(&'*').is_some() {
            let mut depth = 1usize;
            while let Some(comment_character) = characters.next() {
                if comment_character == '/' && characters.next_if_eq(&'*').is_some() {
                    depth += 1;
                } else if comment_character == '*' && characters.next_if_eq(&'/').is_some() {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if comment_character == '\n' {
                    stripped.push('\n');
                }
            }
            continue;
        }

        stripped.push(character);
    }

    stripped
}

/// Source assertions must not let a comment impersonate an unavailable-asset branch contract.
///
/// Mutation: skip comment stripping before compaction. User consequence: a stale comment could
/// keep a source contract green after the explanatory translation call was removed from Assets.
#[test]
fn source_contract_ignores_commented_translation_tokens() {
    let source = r#"
        fn actions_cell() {
            // t!("assets.actions.unavailable_qty")
            /* t!("assets.pnl.spot_unavailable") */
            MoonDataCell::empty()
        }
    "#;
    let compact: String = strip_rust_comments(source)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();

    assert!(!compact.contains("assets.actions.unavailable_qty"));
    assert!(!compact.contains("assets.pnl.spot_unavailable"));
    assert!(compact.contains("MoonDataCell::empty()"));
}

/// `wallets.rs:wallet_count_label` must expose dust-filtered rows as `shown / total`.
///
/// Mutation: return only `total_count.to_string()`. User consequence: an empty filtered Spot
/// wallet reads `Spot (833)` again instead of exposing that all 833 rows were filtered away.
#[test]
fn wallet_count_label_distinguishes_filtered_from_complete_wallets() {
    assert_eq!(wallet_count_label(0, 833), "0 / 833");
    assert_eq!(wallet_count_label(11, 833), "11 / 833");
    assert_eq!(wallet_count_label(11, 11), "11");
    assert_eq!(wallet_count_label(0, 0), "0");
}

/// `table.rs:actions_cell` and `table.rs:pnl_cell` must retain their explanatory dash branches.
///
/// Mutation A: reassign an unavailable-asset `t!` call to a different `actions_cell` branch.
/// Mutation B: remove `&& e.row.listed == 1` from `pnl_cell`'s Spot-only match guard. User
/// consequence: an intentionally unsellable holding can name the wrong cause, or a non-Spot PnL
/// dash can misleadingly claim the Spot-only explanation.
#[test]
fn unsellable_assets_explain_the_action_and_spot_pnl_dashes() {
    let table_source = include_str!("table.rs");
    let table_without_comments = strip_rust_comments(table_source);
    let actions: String = function_source(&table_without_comments, "fn actions_cell(")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let pnl: String = function_source(&table_without_comments, "fn pnl_cell(")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();

    assert!(actions.contains("if!sellable||e.row.market.is_empty()||!e.market_exists{"));
    assert!(actions.contains("MoonDataCell::element("));
    assert!(actions.contains("justify_end()"));
    assert!(actions.contains("crate::panels::common::text_tooltip("));
    assert!(actions.contains(
        "if!sellable{t!(\"assets.actions.unavailable_qty\",coin=e.row.coin.as_str()).to_string()}elseif"
    ));
    assert!(actions.contains(
        "e.row.market.is_empty(){t!(\"assets.actions.unavailable_market_identity\",coin=e.row.coin.as_str()).to_string()}else"
    ));
    assert!(actions.contains(
        "{t!(\"assets.actions.unavailable_market_catalog\",market=e.row.market.trim(),).to_string()}"
    ));

    let spot_guard = "Noneife.row.pos_size==0.0&&e.row.listed==1=>";
    let spot_start = pnl
        .find(spot_guard)
        .expect("expected the Spot-only PnL unavailable guard");
    let fallback = "None=>MoonDataCell::text(\"\u{2013}\").tone(MoonTone::Muted)";
    let spot_end = pnl[spot_start..]
        .find(fallback)
        .map(|offset| spot_start + offset)
        .expect("expected the undecorated PnL fallback after the Spot-only arm");
    let spot_arm = &pnl[spot_start..spot_end];

    assert!(spot_arm.contains("MoonDataCell::element("));
    assert!(spot_arm.contains("crate::panels::common::text_tooltip("));
    assert!(spot_arm.contains("t!(\"assets.pnl.spot_unavailable\").to_string()"));
    assert!(pnl.contains("None=>MoonDataCell::text(\"–\").tone(MoonTone::Muted)"));
}

/// A new live field must also survive import and export of this panel's columns.
#[test]
fn portable_columns_match_the_panel_catalogue() {
    use moon_core::config::presets::sections::columns::ASSET_KEYS;
    assert_eq!(
        ASSET_KEYS,
        super::columns::AssetCol::ALL
            .map(super::columns::AssetCol::key)
            .as_slice()
    );
}

/// A header drag in a previously unconfigured copy must never change the bare table.
#[test]
fn tablefix_drag_in_copy() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(concat!(module_path!(), "::tablefix_drag_in_copy"), |t| {
        let (panel, state) = t.step(|b, w, cx| {
            let panel = cx.new(|cx| {
                let mut panel =
                    super::AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, cx);
                panel.set_block(instance("Assets~ab12"), cx);
                panel
            });
            let state = panel.read(cx).table_state.clone();
            (panel, state)
        });
        t.drag(
            "Assets~ab12",
            state,
            moon_core::config::presets::sections::columns::ASSET_KEYS,
        );
        drop(panel);
    });
}

/// The docked copy receives a visibility change without losing its retained selection.
#[test]
fn table_follow_assets_visibility() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_follow_assets_visibility"),
        |t| {
            let (first, copy) = t.step(|b, w, cx| {
                let first = cx.new(|cx| {
                    super::AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, cx)
                });
                let copy = cx.new(|cx| {
                    let mut p =
                        super::AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, cx);
                    p.set_block(instance("Assets~ab12"), cx);
                    p.sel_cores.insert(2);
                    p
                });
                (first, copy)
            });
            first.update(&mut t.app, |p, cx| p.toggle_col(super::AssetCol::Coin, cx));
            copy.read_with(&t.app, |p, _| {
                assert!(!p.visible_cols().contains(&super::AssetCol::Coin));
                assert!(p.sel_cores.contains(&2));
            });
        },
    );
}

/// Check real assets figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, cx))
            });

            t.check_figures(panel, None, 7);
        },
    );
}

/// A stopped member stays in the saved pick when another core is added from the live list.
#[test]
fn table_copy_assets_preserves_stopped_core() {
    use crate::panels::common::tests::with_panel;
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_copy_assets_preserves_stopped_core"),
        |t| {
            t.publish(
                "Assets",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1,77]}}}),
            );
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| super::AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, cx))
            });
            panel.update(&mut t.app, |p, cx| {
                p.gate.set_active(true);
                p.rebuild_cache(p.backend.read(cx));
                assert_eq!(
                    p.cached_cores.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                    [1]
                );
                p.toggle_core(Some(2), cx);
                assert_eq!(
                    p.block.table(p.backend.read(cx)).expect("settings").cores,
                    moon_core::config::presets::sections::blocks::TableCores::Uids(vec![1, 2, 77])
                );
            });
        },
    );
}
