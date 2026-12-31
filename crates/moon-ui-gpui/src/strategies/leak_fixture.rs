//! Production Strategies windows with deterministic identities, drafts and retained snapshots.

use super::*;
use crate::test_support::fixtures;
use moon_core::db::{QuoteCurrency, QuoteTotal};
use moon_core::feed::{FeedMsg, SchemaKind, StrategyEditSnapshot, StrategySchemaModel};
use moon_core::strat_db::stats::{HeadRow, VersionInfo, VersionStats};
use moon_core::venue::CoreVenue;
use right_tab::RightTab;

/// Each variant reaches a different text source or window layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scene {
    Overview,
    Search,
    NoSchema,
    Sections,
    Full,
    Multi,
    Pending,
    Timeout,
    History,
    FullHistory,
    Deleted,
    Restored,
    Scheme,
    OpenPlaque,
    Matrix,
    Blocks,
    TreePage,
    FreeKeys,
    EmptyScheme,
    Distribution,
    Trades,
    LosingTrade,
    Loading,
    Errors,
    EmptyBoard,
    Settings,
    KeyPopup,
}

/// Use the schema's actual control types so both retained editors and virtual previews paint.
fn schema(row: &StrategyRow, suffix: char) -> StrategySchemaModel {
    use SchemaFieldUi::*;
    let fields = [
        ("StrategyName", "String", Edit),
        ("OrderSize", "Double", Edit),
        ("MShotPrice", "Double", Edit),
        ("Short", "Bool", Checkbox),
        ("Formula", "String", Edit),
        ("Choice", "String", Combo),
        ("Tint", "String", Color),
        ("CoinsBlackList", "String", Edit),
        ("TriggerKey", "Int32", Edit),
        ("TriggerByKey", "String", Edit),
    ]
    .into_iter()
    .map(|(name, ty, ui)| SchemaField {
        name: name.into(),
        type_name: ty.into(),
        ui,
        picklist: if ui == Combo {
            vec![format!("PICK_{suffix}"), "UNIT_01".into()]
        } else {
            Vec::new()
        },
        default: None,
    })
    .collect();
    StrategySchemaModel {
        kinds: vec![SchemaKind {
            ordinal: row.kind_ordinal,
            name: row.kind.clone(),
            sections: vec![SchemaSection {
                title: format!("WIRE_{suffix}"),
                fields,
            }],
        }],
    }
}

/// Give every private class a distinct equal-width pair. Only the second row listens.
fn strategy(index: usize, suffix: char) -> StrategyRow {
    let mut row = fixtures::strategy_row(index);
    row.folder_path = format!("DIR_{suffix}");
    row.name = if index == 0 {
        format!("RULE_{suffix}")
    } else {
        format!("NEXT_{suffix}")
    };
    row.fields = vec![
        ("StrategyName".into(), format!("LIVE_{suffix}")),
        (
            "OrderSize".into(),
            if suffix == 'A' { "721.25" } else { "722.25" }.into(),
        ),
        ("MShotPrice".into(), "9.875".into()),
        ("Short".into(), "No".into()),
        ("Formula".into(), format!("EXPR_{suffix}\nTAIL_{suffix}")),
        ("Choice".into(), format!("PICK_{suffix}")),
        (
            "Tint".into(),
            if suffix == 'A' {
                "FF112233"
            } else {
                "FF112244"
            }
            .into(),
        ),
        ("CoinsWhiteList".into(), "XALPHA".into()),
        ("CoinsBlackList".into(), format!("LIST{suffix}")),
        if index == 0 {
            ("TriggerKey".into(), "17".into())
        } else {
            ("TriggerByKey".into(), "17".into())
        },
    ];
    row
}

impl StrategiesView {
    /// Preset the generation and selection so painting never starts an asynchronous history read.
    fn history_fixture(&mut self, suffix: char, full: bool) {
        let stamp = 1_700_000_000_000;
        self.versions.collapsed = false;
        self.panels.versions_w = if full { 140. } else { 460. };
        self.versions.list = vec![VersionInfo {
            valid_from: stamp,
            valid_to: None,
            change_kind: "created".into(),
            origin: Some("local".into()),
            n_changed: 2,
            stats: Some(VersionStats {
                trades: 7,
                open_left: 0,
                profit: Some(QuoteTotal {
                    currency: QuoteCurrency::usdt(),
                    orders: 7,
                    profit: if suffix == 'A' { 91.25 } else { 92.25 },
                }),
            }),
        }];
        self.versions.sel = Some(stamp);
        let mut snapshot = strategy(0, suffix);
        snapshot.fields[0].1 = format!("SNAP_{suffix}");
        snapshot.fields[1].1 = if suffix == 'A' { "731.25" } else { "732.25" }.into();
        let key = self.selected.expect("history selection");
        snapshot.id = key.1;
        self.versions.row = Some((key, stamp, snapshot));
        self.versions.changed = HashMap::from([
            (
                "strategyname".into(),
                ("StrategyName".into(), format!("PREV_{suffix}")),
            ),
            (
                "ordersize".into(),
                (
                    "OrderSize".into(),
                    if suffix == 'A' { "741.25" } else { "742.25" }.into(),
                ),
            ),
        ]);
    }

    /// Mount as a registered singleton. Only the production render can certify this host.
    pub(crate) fn report_fixture(
        scene: Scene,
        suffix: char,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<Self>, Entity<Backend>) {
        use self::Scene::*;
        let count = if scene == Blocks { 4 } else { 1 };
        let mut config = fixtures::app_config(count);
        config.servers[0].name = format!("CORE_{suffix}");
        let backend = fixtures::synthetic_backend(config, cx);
        let venue = if scene == Search {
            CoreVenue::identify(255, "", Some(&format!("EX_{suffix}")))
        } else {
            CoreVenue::identify(2, "", None)
        };
        backend.update(cx, |b, _| {
            b.strategies_window = Some(window.window_handle().downcast().expect("Strategies root"));
            *b.session.store_mut() = fixtures::core_store(count, 0, 0, 0, 0);
            for core in 1..=count as u64 {
                b.session.seed_venue(core, venue.clone(), "USDT");
                let cd = b.session.store_mut().core_mut(core).unwrap();
                let mut row = strategy(0, suffix);
                if scene != NoSchema {
                    cd.schema = Some(schema(&row, suffix));
                }
                if matches!(scene, FreeKeys | EmptyScheme) {
                    row.fields.clear();
                    cd.apply(FeedMsg::Strategies(vec![row]));
                } else {
                    cd.apply(FeedMsg::Strategies(vec![row, strategy(1, suffix)]));
                }
                if scene == Overview {
                    cd.strategies_running = Some(false);
                    cd.strategies_running_confirmed = true;
                }
                if matches!(scene, Pending | Timeout) {
                    let mut fields = strategy(0, suffix).fields;
                    fields[0].1 = format!("WAIT_{suffix}");
                    cd.apply(FeedMsg::StrategyEdits(StrategyEditSnapshot {
                        open: vec![StrategyEditRow {
                            id: 1,
                            phase: if scene == Pending {
                                StrategyEditPhase::Pending
                            } else {
                                StrategyEditPhase::TimedOut
                            },
                            submitted_at_ms: 0,
                            fields,
                        }],
                        resolved: vec![],
                    }));
                }
            }
        });
        let view = cx.new(|cx| {
            let mut view = Self::new(backend.clone(), window, cx);
            view.deleted_gen = moon_core::strat_db::generation();
            view.deleted_inflight = true;
            view.deleted_loaded = true;
            view.panels.widths_user_set = true;
            view.panels.tree_w = 580.;
            view.prefs.params_full = matches!(scene, Full | FullHistory);
            view.prefs.group_by_venue = scene != Multi;
            view.expanded_cores.insert(1);
            view.expanded_folders.insert((1, format!("DIR_{suffix}")));
            view.expanded_deleted.insert(1);
            view.deleted.insert(
                1,
                vec![HeadRow {
                    core_uid: 1,
                    strategy_id: 3,
                    name: format!("GONE_{suffix}"),
                    kind: "Drops".into(),
                    kind_ordinal: 2,
                    folder_path: String::new(),
                    is_short: false,
                }],
            );
            if !matches!(
                scene,
                Overview
                    | Search
                    | Scheme
                    | Matrix
                    | Blocks
                    | TreePage
                    | EmptyScheme
                    | EmptyBoard
                    | Settings
                    | KeyPopup
            ) {
                let key = if scene == Deleted { (1, 3) } else { (1, 1) };
                view.selected = Some(key);
                view.sel.insert(key);
                view.versions.key = view.selected;
                view.versions.db_gen = view.deleted_gen;
            }
            match scene {
                Search => {
                    let query = format!("RULE_{suffix}, FIND_{suffix}");
                    view.filter.search = query.clone();
                    view.search
                        .update(cx, |state, cx| state.sync_value(query, cx));
                    view.filter.exchange =
                        Some(moon_core::session::core_order::section_of(Some(&venue)));
                }
                Sections | Full => {
                    view.focused_field = Some("Formula".into());
                    view.prefs.formula_helper = true;
                    // The reveal strip includes neighbours that are raw strategy text.
                    let token = format!("RARE{suffix}");
                    view.field_flash = Some(full_params::FieldFlash {
                        key: "CoinsBlackList".into(),
                        coin: token.clone(),
                        started: std::time::Instant::now(),
                        strategy: view.selected,
                        error: (scene == Sections).then(|| {
                            rust_i18n::t!("coin_bl_places.remove_failed", coin = token.as_str())
                                .to_string()
                        }),
                    });
                    view.field_edits.insert(
                        (1, 1, "CoinsBlackList".into()),
                        format!("LIST{suffix},{token}"),
                    );
                    view.field_edits
                        .insert((1, 1, "TriggerKey".into()), format!("INVALID_{suffix}"));
                }
                Multi => {
                    view.sel.insert((1, 2));
                    view.field_edits
                        .insert((1, 2, "Choice".into()), format!("OTHER_{suffix}"));
                }
                History | FullHistory | Deleted => {
                    view.history_fixture(suffix, scene == FullHistory)
                }
                Restored => {
                    view.versions.staged_note = Some((
                        (1, 1),
                        versions::StagedOutcome::Staged(1),
                        1_700_000_000_000,
                    ));
                    view.field_edits
                        .insert((1, 1, "StrategyName".into()), format!("DRAFT_{suffix}"));
                }
                Matrix | Blocks | KeyPopup | FreeKeys => {
                    view.right_tab = RightTab::Triggers;
                    view.triggers.matrix_fixture(scene == KeyPopup);
                }
                Scheme | OpenPlaque | EmptyScheme | TreePage => {
                    view.right_tab = RightTab::Triggers;
                    view.triggers.tree_page = scene == TreePage;
                }
                Trades | LosingTrade | Loading | Errors | Distribution | EmptyBoard => {
                    view.right_tab = RightTab::Distribution;
                    if scene != EmptyBoard {
                        view.distribution_fixture(scene, suffix);
                    }
                }
                Settings => view.settings_open = true,
                _ => {}
            }
            view
        });
        (view, backend)
    }
}

/// A resolved edit carries an opaque protocol snapshot. Only its changes enter the actual alert.
pub(crate) struct Adjustment(pub char);

impl Render for Adjustment {
    /// Mount the production adjustment message after arming.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        StrategiesView::edit_alert(
            StrategyEditResult::Adjusted,
            &[moon_core::feed::StrategyFieldChange {
                name: "StrategyName".into(),
                sent: format!("SENT_{}", self.0),
                saved: format!("KEPT_{}", self.0),
            }],
        )
    }
}
