//! Right-click context menu for strategy-tree folders and strategies. MoonUI Root owns the open
//! menu, while actions delegate to the modal and clipboard methods.

use super::super::*;
use super::ops;
use super::ui::{ContextMenu, MenuTarget};
use moon_core::feed::strategy_path;
use moon_strategy_ops::plan::{MoveStep, rows_under};
use moon_ui::{MoonContextMenuWindowExt as _, MoonWindowExt as _};
use rust_i18n::t;

/// Minimum outer width at the configured font reference size, keeping the short entries from
/// rendering as a cramped stub. Unlike the retired fixed width, a fitted minimum is multiplied by
/// the theme's text scale, so the menu now follows the font slider like the rest of the UI.
const MENU_MIN_WIDTH: f32 = 190.0;
/// Maximum outer width at that same reference size. Counted cleanup labels in every locale fit
/// inside it; the cap lets their translations widen the menu without stretching it across the pane.
const MENU_MAX_WIDTH: f32 = 560.0;

/// Pure reorder-menu model shared by folder and strategy rows.
struct ReorderEntry {
    step: MoveStep,
    key: &'static str,
    label: String,
    right_label: String,
    enabled: bool,
}

/// Presentation of a folder-delete menu action, independent of MoonUI and view state.
struct FolderDeleteEntry {
    label: String,
    disabled: bool,
    block: Option<ops::DeleteBlock>,
}

/// Build a counted empty-folder action that is unavailable when there is nothing to delete.
///
/// Args:
///     key: Locale key whose label accepts the `n` count.
///     count: Strictly empty folders in the action's current plan.
///
/// Returns:
///     The localized label and disabled state, with no single-folder block reason.
fn empty_folder_delete_entry(key: &str, count: usize) -> FolderDeleteEntry {
    FolderDeleteEntry {
        label: t!(key, n = count).to_string(),
        disabled: count == 0,
        block: None,
    }
}

/// Resolve folder deletion from the whole selection while preserving the single-folder guard.
///
/// Args:
///     selected_count: Selected folders, including the clicked row.
///     empty_count: Selected folders that the strict deletion plan can delete.
///     selection_has_core: Whether a non-deletable core root is part of the selection.
///     clicked_block: Enabled strategies beneath the clicked folder, used only for one selection.
///
/// Returns:
///     The selection-aware label, disabled state, and optional enabled-strategy reason.
fn folder_delete_entry(
    selected_count: usize,
    empty_count: usize,
    selection_has_core: bool,
    clicked_block: Option<ops::DeleteBlock>,
) -> FolderDeleteEntry {
    if selected_count > 1 {
        let mut entry = empty_folder_delete_entry("strat.menu_delete_empty_folders", empty_count);
        entry.disabled |= selection_has_core;
        return entry;
    }
    FolderDeleteEntry {
        label: t!("strat.menu_delete_folder").to_string(),
        disabled: clicked_block.is_some(),
        block: clicked_block,
    }
}

/// Keep both directions visible, explaining why an empty folder cannot store an order.
fn reorder_entries(up: bool, down: bool, empty_folder: bool) -> [ReorderEntry; 2] {
    [
        (
            MoveStep::Up,
            "move-up",
            "strat.menu_move_up",
            "strat.move_up_chord",
            up,
        ),
        (
            MoveStep::Down,
            "move-down",
            "strat.menu_move_down",
            "strat.move_down_chord",
            down,
        ),
    ]
    .map(|(step, key, label, chord, enabled)| ReorderEntry {
        step,
        key,
        label: t!(label).to_string(),
        right_label: t!(if empty_folder {
            "strat.empty_folder_reorder"
        } else {
            chord
        })
        .to_string(),
        enabled: enabled && !empty_folder,
    })
}

/// The "Paste here" row, shared by every branch that can receive a paste.
///
/// ALWAYS listed, never hidden: a menu that silently drops an entry when the clipboard is empty
/// leaves the operator wondering whether the feature exists at all. Disabled with the reason
/// instead, which is the rule every other unavailable action in this window follows.
fn paste_here_item(
    view: &Entity<StrategiesView>,
    core: CoreId,
    target: String,
    paste_block: Option<ops::PasteBlock>,
) -> MoonMenuItem {
    let mut item = MoonMenuItem::with_key("paste-here", t!("strat.menu_paste_here").to_string())
        .disabled(paste_block.is_some());
    if let Some(block) = paste_block {
        item = item.right_label(t!(block.reason_key()).to_string());
    }
    item.on_click({
        let view = view.clone();
        move |_, window, app| {
            window.close_context_menu(app);
            let target = target.clone();
            view.update(app, |this, cx| {
                // Reported, like every other paste door. Discarding the count here was how the one
                // gesture that most looks like it did something - right-click, "Paste here" - ended
                // up being the only one that said nothing.
                this.retire_replaced_cut(cx);
                let moving = this.cut.is_some();
                let landed = this.paste_into(core, target, cx);
                let note = match (landed, moving) {
                    (0, _) => tree::ui::TreeNote::nothing_pasted(cx),
                    (n, true) => tree::ui::TreeNote::Moved { strategies: n },
                    (n, false) => tree::ui::TreeNote::Pasted {
                        strategies: n,
                        cores: 1,
                    },
                };
                note.say(window, cx);
                cx.notify();
            });
        }
    })
}

/// The "Cut" row, shared by the strategy and folder branches so they cannot drift.
fn cut_item(view: &Entity<StrategiesView>) -> MoonMenuItem {
    MoonMenuItem::with_key("cut", t!("strat.menu_cut").to_string())
        .right_label(t!("strat.cut_chord").to_string())
        .on_click({
            let view = view.clone();
            move |_, window, app| {
                window.close_context_menu(app);
                view.update(app, |this, cx| this.cut_tree_target(window, cx));
            }
        })
}

/// The "Move to folder..." row.
///
/// Disabled with a reason when the selection spans several cores: a move rewrites `folder_path`
/// within ONE core, and moving between cores is the cut/paste path instead.
fn move_to_folder_item(
    view: &Entity<StrategiesView>,
    core: CoreId,
    spans_cores: bool,
) -> MoonMenuItem {
    let mut item = MoonMenuItem::with_key(
        "move-to-folder",
        t!("strat.menu_move_to_folder").to_string(),
    )
    .disabled(spans_cores);
    if spans_cores {
        item = item.right_label(t!("strat.reason_several_cores").to_string());
    }
    item.on_click({
        let view = view.clone();
        move |_, window, app| {
            window.close_context_menu(app);
            view.update(app, |this, cx| this.open_move_for_target(core, window, cx));
        }
    })
}

impl StrategiesView {
    /// Build reorder actions from the same availability and command path as the footer.
    fn reorder_menu_items(&self, cx: &Context<Self>, empty_folder: bool) -> Vec<MoonMenuItem> {
        let backend = self.backend.read(cx);
        let (up, down) =
            self.move_availability(backend.session.store(), backend.session.core_venues());
        reorder_entries(up, down, empty_folder)
            .into_iter()
            .map(|entry| {
                let view = cx.entity();
                MoonMenuItem::with_key(entry.key, entry.label)
                    .right_label(entry.right_label)
                    .disabled(!entry.enabled)
                    .on_click(move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| this.move_selection(entry.step, cx));
                    })
            })
            .collect()
    }
    /// Open the menu with paste availability resolved from the current text and destination schema.
    pub(super) fn open_menu(
        &mut self,
        menu: ContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.op = None;
        self.op_input = None;
        let pos = menu.pos;
        let paste_block = match self.clipboard_for_core(menu.core, cx) {
            Some(_) => None,
            None => Some(ops::PasteBlock::of(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
            )),
        };
        let items = self.context_menu_items(&menu, paste_block, cx);
        // Fitted, not fixed: the longest entry did not fit the fixed 190 px level, and a row that
        // overruns its level no longer lays out like the rows that fit it.
        window.open_fitted_moon_context_menu(
            cx,
            "strategies-context-menu",
            pos,
            items,
            MENU_MIN_WIDTH,
            MENU_MAX_WIDTH,
        );
        cx.notify();
    }

    /// Resolve the clicked row's menu using the current selection and core snapshot.
    fn context_menu_items(
        &self,
        menu: &ContextMenu,
        paste_block: Option<ops::PasteBlock>,
        cx: &Context<Self>,
    ) -> Vec<MoonMenuItem> {
        let core = menu.core;
        let view = cx.entity();

        let mut items: Vec<MoonMenuItem> = Vec::new();
        match &menu.target {
            MenuTarget::Folder(path) => {
                let empty_folder = self
                    .backend
                    .read(cx)
                    .session
                    .store()
                    .core(core)
                    .is_none_or(|data| !ops::has_row_under(&data.strategies, path));
                items.extend(self.reorder_menu_items(cx, empty_folder));
                let pp = path.clone();
                items.push(
                    MoonMenuItem::with_key("rename-folder", t!("strat.menu_rename").to_string())
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                view.update(app, |this, cx| {
                                    this.open_rename_folder(core, pp.clone(), window, cx);
                                });
                            }
                        }),
                );
                items.push(
                    MoonMenuItem::with_key("copy-folder", t!("strat.menu_copy").to_string())
                        .right_label(t!("strat.copy_chord").to_string())
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                view.update(app, |this, cx| this.copy_tree_target(cx));
                            }
                        }),
                );
                items.push(cut_item(&view));
                items.push(move_to_folder_item(&view, core, false));
                items.push(paste_here_item(
                    &view,
                    core,
                    strategy_path::join_path(path),
                    paste_block,
                ));
                let t = strategy_path::join_path(path);
                items.push(
                    MoonMenuItem::with_key(
                        "new-strategy-here",
                        t!("strat.menu_new_strategy_here").to_string(),
                    )
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.open_create_strategy(core, t.clone(), window, cx);
                            });
                        }
                    }),
                );
                let t = strategy_path::join_path(path);
                items.push(
                    MoonMenuItem::with_key(
                        "new-folder-here",
                        t!("strat.menu_new_folder_here").to_string(),
                    )
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.open_create_folder(core, t.clone(), window, cx);
                            });
                        }
                    }),
                );
                let selected = selected_folders(self);
                let multi_select = selected.len() > 1;
                let empty_count = if multi_select {
                    self.empty_folder_plan(&selected, cx).targets.len()
                } else {
                    0
                };
                let folder_block = if multi_select {
                    None
                } else {
                    let store = self.backend.read(cx).session.store();
                    store
                        .core(core)
                        .map(|cd| ops::delete_block(&rows_under(&cd.strategies, path)))
                        .unwrap_or(None)
                };
                let delete_entry = folder_delete_entry(
                    selected.len(),
                    empty_count,
                    selected.iter().any(|(_, path)| path.is_empty()),
                    folder_block,
                );
                let mut delete_folder = MoonMenuItem::with_key("delete-folder", delete_entry.label)
                    .tone(MoonTone::Danger)
                    .disabled(delete_entry.disabled);
                if let Some(block) = delete_entry.block {
                    delete_folder = delete_folder
                        .right_label(t!("strat.reason_enabled", n = block.enabled).to_string());
                }
                items.push(delete_folder.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| {
                            this.request_delete_target(window, cx);
                        });
                    }
                }));
            }
            MenuTarget::Strategy(id) => {
                // Acts on the SELECTION, which already contains this row: opening the menu on an
                // unselected strategy focuses it first (`strategy_row`). So right-clicking one row
                // moves that row, and right-clicking inside a multi-selection moves the block.
                items.extend(self.reorder_menu_items(cx, false));
                let keys = selected_keys(self);
                let selected_count = keys.len();
                // A move rewrites folder_path within ONE core; a selection spanning several has no
                // single destination list to offer.
                let spans_cores = keys.iter().any(|(c, _)| *c != core);
                let mut rename =
                    MoonMenuItem::with_key("rename-strategy", t!("strat.menu_rename").to_string())
                        .right_label(t!("strat.rename_chord").to_string())
                        .disabled(selected_count != 1);
                if selected_count != 1 {
                    // A rename edits ONE name; saying which count blocked it is more use than a
                    // greyed row with no explanation.
                    rename = rename
                        .right_label(t!("strat.reason_multi", n = selected_count).to_string());
                }
                let strategy_id = *id;
                items.push(rename.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| {
                            this.open_rename_strategy(core, strategy_id, window, cx);
                        });
                    }
                }));
                items.push(
                    MoonMenuItem::with_key("copy-strategy", t!("strat.menu_copy").to_string())
                        .right_label(t!("strat.copy_chord").to_string())
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                view.update(app, |this, cx| {
                                    this.copy_selection(cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
                items.push(cut_item(&view));
                items.push(move_to_folder_item(&view, core, spans_cores));
                // Prefill the case-insensitive substring search with the clicked strategy's full
                // name; additional names containing it may also match.
                let store = self.backend.read(cx).session.store();
                if let Some(name) = row(store, core, *id).map(|r| r.name.clone()) {
                    items.push(
                        MoonMenuItem::with_key(
                            "find-by-name",
                            t!("strat.menu_find_by_name").to_string(),
                        )
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                view.update(app, |this, cx| {
                                    this.search_by_name(name.clone(), window, cx);
                                });
                            }
                        }),
                    );
                }
                let sel_block = {
                    let store = self.backend.read(cx).session.store();
                    let rows = self.selection_rows(store);
                    let refs: Vec<&StrategyRow> = rows.iter().map(|(_, r)| r).collect();
                    ops::delete_block(&refs)
                };
                let mut delete_strategy = MoonMenuItem::with_key(
                    "delete-strategy",
                    t!("strat.menu_delete_strategy").to_string(),
                )
                .tone(MoonTone::Danger)
                .disabled(sel_block.is_some());
                if let Some(block) = sel_block {
                    delete_strategy = delete_strategy
                        .right_label(t!("strat.reason_enabled", n = block.enabled).to_string());
                }
                items.push(delete_strategy.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| {
                            this.request_delete_selection(window, cx);
                        });
                    }
                }));
            }
            MenuTarget::Core => {
                let visible = {
                    let backend = self.backend.read(cx);
                    visible_strategy_cores(self, backend).iter().count()
                };
                let empty_core = self
                    .backend
                    .read(cx)
                    .session
                    .store()
                    .core(core)
                    .is_none_or(|cd| cd.strategies.is_empty());

                items.push(paste_here_item(&view, core, String::new(), paste_block));
                let mut all = MoonMenuItem::with_key(
                    "paste-all-cores",
                    t!("strat.menu_paste_all_cores", n = visible).to_string(),
                )
                .disabled(paste_block.is_some());
                if let Some(block) = paste_block {
                    all = all.right_label(t!(block.reason_key()).to_string());
                }
                items.push(all.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| {
                            this.paste_into_all_visible(window, cx);
                            cx.notify();
                        });
                    }
                }));
                let empty_count = {
                    let folders = self.all_empty_folder_candidates(cx);
                    self.empty_folder_plan(&folders, cx).targets.len()
                };
                let delete_entry =
                    empty_folder_delete_entry("strat.menu_delete_empty_all_cores", empty_count);
                items.push(
                    MoonMenuItem::with_key("delete-empty-folders-all-cores", delete_entry.label)
                        .tone(MoonTone::Danger)
                        .disabled(delete_entry.disabled)
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                view.update(app, |this, cx| {
                                    this.request_delete_all_empty_folders(window, cx);
                                });
                            }
                        }),
                );
                items.push(MoonMenuItem::separator());
                items.push(
                    MoonMenuItem::with_key(
                        "new-strategy-here",
                        t!("strat.menu_new_strategy_here").to_string(),
                    )
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.open_create_strategy(core, String::new(), window, cx);
                            });
                        }
                    }),
                );
                items.push(
                    MoonMenuItem::with_key(
                        "new-folder-here",
                        t!("strat.menu_new_folder_here").to_string(),
                    )
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.open_create_folder(core, String::new(), window, cx);
                            });
                        }
                    }),
                );
                // An empty path is what `copy_folder` already spells as "this whole core", so the
                // core-wide copy needs no second implementation.
                let mut copy_core =
                    MoonMenuItem::with_key("copy-core", t!("strat.menu_copy_core").to_string())
                        .disabled(empty_core);
                if empty_core {
                    copy_core = copy_core.right_label(t!("strat.reason_empty").to_string());
                }
                items.push(copy_core.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        view.update(app, |this, cx| {
                            this.copy_folder(core, Vec::new(), cx);
                            cx.notify();
                        });
                    }
                }));
                let plan = self.refresh_plan(&self.refresh_targets(core), cx);
                let mut refresh = MoonMenuItem::with_key(
                    "refresh-from-core",
                    match plan.ready.len() {
                        0 | 1 => t!("strat.menu_refresh").to_string(),
                        n => t!("strat.menu_refresh_many", n = n).to_string(),
                    },
                )
                .disabled(plan.ready.is_empty());
                if let Some(hint) = plan.hint() {
                    refresh = refresh.right_label(hint);
                }
                items.push(refresh.on_click({
                    let view = view.clone();
                    move |_, window, app| {
                        window.close_context_menu(app);
                        let cores = plan.ready.clone();
                        view.update(app, |this, cx| this.request_refresh(cores, window, cx));
                    }
                }));
                items.push(MoonMenuItem::separator());
                if self.rail_expanded_core != Some(core) {
                    let open = self.expanded_cores.contains(&core);
                    let (key, label) = match open {
                        true => ("collapse-core", t!("strat.menu_collapse_core")),
                        false => ("expand-core", t!("strat.menu_expand_core")),
                    };
                    items.push(MoonMenuItem::with_key(key, label.to_string()).on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.toggle_core_expanded(core);
                                this.persist_session(cx);
                                cx.notify();
                            });
                        }
                    }));
                }
            }
            MenuTarget::DeletedFolder => {
                let rows: Vec<(u64, String)> = self
                    .deleted
                    .get(&core)
                    .map(|v| {
                        v.iter()
                            .map(|h| (h.strategy_id as u64, h.name.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                let n = rows.len();
                let ids: Vec<u64> = rows.iter().map(|(id, _)| *id).collect();
                items.push(
                    MoonMenuItem::with_key(
                        "forget-all",
                        t!("strat.menu_forget_all", n = n).to_string(),
                    )
                    .tone(MoonTone::Danger)
                    .disabled(n == 0)
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            let ids = ids.clone();
                            view.update(app, |this, cx| {
                                let label = t!("strat.count_strategies", n = ids.len()).to_string();
                                this.request_forget(core, ids, label, window, cx);
                            });
                        }
                    }),
                );
                let cores = visible_strategy_cores(self, self.backend.read(cx));
                let ids: Vec<_> = cores.iter().map(|(core, _)| *core).collect();
                let plan = super::super::forget::ForgetPlan::capture(&ids, &self.deleted);
                items.push(
                    MoonMenuItem::with_key(
                        "forget-all-cores",
                        t!("strat.menu_forget_all_cores", n = plan.count()).to_string(),
                    )
                    .tone(MoonTone::Danger)
                    .disabled(!plan.available())
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.request_forget_all(plan.clone(), window, cx);
                            });
                        }
                    }),
                );
            }
            MenuTarget::DeletedStrategy(id) => {
                // Restore under the original ID so version history and order profit remain joined
                // through `strategyid`.
                let id = *id;
                items.push(
                    MoonMenuItem::with_key(
                        "restore-strategy",
                        t!("strat.menu_restore").to_string(),
                    )
                    .on_click({
                        let view = view.clone();
                        move |_, window, app| {
                            window.close_context_menu(app);
                            view.update(app, |this, cx| {
                                this.restore_deleted_strategy(core, id, cx);
                            });
                        }
                    }),
                );
                let name = self
                    .deleted
                    .get(&core)
                    .and_then(|v| v.iter().find(|h| h.strategy_id as u64 == id))
                    .map(|h| h.name.clone())
                    .unwrap_or_default();
                items.push(
                    MoonMenuItem::with_key("forget-strategy", t!("strat.menu_forget").to_string())
                        .tone(MoonTone::Danger)
                        .on_click({
                            let view = view.clone();
                            move |_, window, app| {
                                window.close_context_menu(app);
                                let name = name.clone();
                                view.update(app, |this, cx| {
                                    this.request_forget(core, vec![id], name, window, cx);
                                });
                            }
                        }),
                );
            }
        }

        items
    }
}

#[cfg(test)]
mod tests;
