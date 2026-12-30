//! [ReportPanel] table element, sort handling, and the panel and render trait impls.

use super::state::{ReportPreferenceWrite, schedule_report_preference};
use super::*;

/// Lift the coin-suggestion list out of the filter row's paint order.
///
/// The filter row paints before the table, whose opaque body would cover a list hanging below
/// the field while the table's non-occluding hitboxes let a click fall through to a suggestion
/// the user cannot see (#949). Deferred, the list paints after the table and its occluding rows
/// take the pointer only where they are visible — the order the chart strip gets by making the
/// list a later sibling of the chart body.
pub(super) fn coin_popup_layer(popup: impl IntoElement) -> Deferred {
    deferred(crate::problem_report::covers::guarded_layer(popup))
}

impl ReportPanel {
    /// Render the report table from currently renderable data.
    ///
    /// `vis` indexes [`Self::cols`]. Empty rows keep the header and show the
    /// panel overlay. Loading with stale data may reach this function; loading
    /// without data, `NotReady`, and `Failed` are replaced by `note_el`.
    ///
    /// # Arguments
    ///
    /// * `data` - Current report snapshot and stable row identities.
    /// * `vis` - Source-column indices selected for display.
    /// * `p` - Active MoonUI palette.
    /// * `cx` - Panel context used by row and sort callbacks.
    ///
    /// # Returns
    ///
    /// The table element with caller-controlled multi-row selection.
    pub(super) fn table_el(
        &mut self,
        data: Arc<ReportData>,
        vis: &[usize],
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visible = Rc::new(vis.to_vec());
        let row_count = data.rows.len();
        let view = cx.entity();
        let view_sort = view.clone();
        let view_row = view.clone();
        let view_click = view.clone();
        let view_double = view.clone();
        let view_select_all = view.clone();
        let view_menu = view.clone();
        let backend = self.backend.clone();
        let table_state = self.table_state.clone();
        let row_cols = self.cols.clone();
        let display_zone = self.display_zone.clone();
        let axis = self.report_axis();
        self.natural_widths.refresh(
            &self.cols,
            &data.rows,
            &data.core_uids,
            vis,
            p,
            axis.as_ref(),
            &self.display_zone,
            cx,
        );
        let cols = columns::report_columns(&self.cols, vis, &self.natural_widths.widths);
        let dates_to_fit = self
            .natural_widths
            .dates_to_fit(&self.table_state.read(cx).column_widths);
        let selection = self.selection.clone();
        // Clip resized columns at the shared table host; an empty successful
        // result keeps the header and uses the panel overlay.
        // "no reports under the filter (or the DB is empty)" sends the user to widen a filter or
        // suspect their database; when the preset hid every core neither is true and neither
        // helps. The totals row directly below already says "0 of N cores".
        let marker = self.scope_marker(self.backend.read(cx));
        let empty_text = if row_count == 0
            && self.kind == ReportKind::Real
            && !marker
                .as_ref()
                .is_some_and(crate::workspace::scope_marker::ScopeMarker::hides_everything)
        {
            crate::panels::common::emulator_empty_action(
                cx.listener(|this, _, _, cx| this.set_kind(ReportKind::Emu, cx)),
                cx,
            )
        } else {
            crate::workspace::scope_marker::scope_empty_text(
                marker.as_ref(),
                t!("report.empty").to_string(),
            )
            .into_any_element()
        };
        crate::panels::common::whole_rows::host(
            "rep-table-host",
            row_count == 0,
            empty_text,
            p,
            (&self.backend, &self.block),
            None,
            MoonDataTable::new("report-table", row_count, move |ri, _window, _app| {
                let row = columns::report_data_row(
                    ri,
                    &row_cols,
                    &data,
                    &visible,
                    &backend,
                    &view_row,
                    selection.contains(data.row_keys.get(ri).copied().flatten()),
                    p,
                    axis.as_ref(),
                    &display_zone,
                    &dates_to_fit,
                );
                #[cfg(test)]
                let row = crate::panels::common::whole_rows::observe(ri, row);
                row
            })
            .state(&table_state)
            .columns(cols)
            .width_policy(MoonDataTableWidthPolicy::Preserve)
            .horizontal_scrollbar_visibility(MoonScrollbarVisibility::Always)
            .controlled_row_selection(true)
            .style(design::table_style(p))
            .on_select_row(move |row, window, app| {
                let modifiers = window.modifiers();
                view_click.update(app, |this, cx| this.select_report_row(row, modifiers, cx));
            })
            .on_double_click_row(move |row, window, app| {
                // Only a PLAIN double-click needs the compensation. With Shift or Ctrl held the two
                // clicks are a range or toggle gesture whose result must stand — forcing the row to
                // be the whole selection there would silently collapse a range the user built.
                let modifiers = window.modifiers();
                if modifiers.shift || modifiers.secondary() {
                    return;
                }
                view_double.update(app, |this, cx| {
                    // Resolved at the second press already (`on_report_press`), for the row the
                    // first press clicked; `row` here is whatever slid under the pointer since.
                    if this.double_click.resolved() {
                        return;
                    }
                    // The selection quirk does not go away, so the compensation stays and the new
                    // action is ADDED to the gesture that already fires rather than replacing it.
                    this.keep_report_row_selected(row, cx);
                    this.open_trade_detail(row, cx);
                });
            })
            .on_select_all_rows(move |_window, app| {
                view_select_all.update(app, |this, cx| this.select_all_report_rows(cx));
            })
            // Every cell opens the same row or selection menu.
            .on_right_click_row(move |row, window, app| {
                view_menu.update(app, |this, cx| this.open_row_menu(row, window, cx));
            })
            .on_sort(move |key, ascending, _window, app| {
                let key = key.to_string();
                view_sort.update(app, |t, cx| t.set_report_sort(&key, !ascending, cx));
            }),
        )
        .into_any_element()
    }

    /// Only a live Report may remember a changed sort.
    pub(super) fn set_report_sort(&mut self, col: &str, sort_desc: bool, cx: &mut Context<Self>) {
        if self.block.is_preview() || (self.sort_key == col && self.sort_desc == sort_desc) {
            return;
        }
        self.sort_key = col.to_string();
        self.sort_desc = sort_desc;
        self.preference_revisions.sort = self.preference_revisions.sort.wrapping_add(1);
        self.table_state.update(cx, |state, _| {
            state.set_sort(col.to_string(), !sort_desc);
        });
        let sort_key = self.sort_key.clone();
        if self.block.writes_block(self.backend.read(cx)) {
            crate::persistence::table_persist::set_sort(
                &self.backend,
                &self.widths_id,
                Some(moon_core::config::TableSortPreference {
                    column: sort_key,
                    ascending: !sort_desc,
                }),
                cx,
            );
        } else {
            schedule_report_preference(
                cx,
                ReportPreferenceWrite::Sort {
                    key: sort_key,
                    desc: sort_desc,
                },
            );
        }
        self.request_requery(cx);
    }
}

impl EventEmitter<PanelEvent> for ReportPanel {}
impl Focusable for ReportPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Panel for ReportPanel {
    /// A covered scene needs no writer wake. Read once from the latest scope on reveal.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        crate::panels::instance::live::set_active(active, cx);
        if self.block.is_preview() {
            self.preview_timer = None;
            self.generation_refresh = Default::default();
            if active {
                self.sync_open_positions(cx);
                self.request_requery(cx);
            }
        }
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }
    /// Respect the title choice of this instance when it stands alone.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }
    fn panel_name(&self) -> &'static str {
        "Report"
    }
    /// Visible tab caption. `panel_name` is the stable persistence key and stays untouched.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group("Report", &self.group)
    }
    /// Keep a weak view for the scene without changing the dock's ownership.
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::panels::instance::live::attached(&self.block.name, &dock_area, cx);
        self.dock = Some(dock_area);
    }
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        Some(vec![
            crate::persistence::table_persist::reset_button(
                self.block.element_id("report-reset-widths"),
                &self.table_state,
            ),
            crate::panels::detach_button(
                self.block.name.clone(),
                self.group.clone(),
                self.backend.clone(),
                self.dock.clone(),
                cx,
            ),
        ])
    }
}

impl Render for ReportPanel {
    /// Render Report controls, recovery/read notices, table, totals, and standalone window chrome.
    ///
    /// Args:
    ///     window: Owning window used to flush retained strategy-combobox updates.
    ///     cx: Panel render context.
    ///
    /// Returns:
    ///     The complete Report surface. Covered controls still participate in wrapping.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Render, "report")
            .with_window(|| window.window_handle().window_id().as_u64());
        crate::diag::bump(&crate::diag::REPORT_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::REPORT_RENDER_US);
        if !self.block.is_preview()
            && !crate::shell::editor::gate::is_edited(self.backend.read(cx), window.window_handle())
        {
            crate::hotkeys::restore_root_focus(&self.focus, window, cx);
        }
        self.sync_display_zone_fields(window, cx);
        // Keep the restore refresh due until the host can show it. In-flight reads publish
        // before the follow-up so the restored window can draw the last completed snapshot.
        if crate::window::windowing::minimized_state(window) != Some(true) {
            if !self.query_inflight && self.generation_refresh.take_due() {
                self.needs_query = true;
            }
            self.schedule_requery(cx);
        }
        self.flush_strategy_select_sync(window, cx);
        let p = MoonPalette::active(cx);
        let border = rgb(p.border);

        // Coin field using the shared chart-style search widget, such as `BTC - Bybit1`.
        // Unlike chart search, selecting a result does not open that market. It inserts the base
        // token into the textual report filter, backed by SQL `coin LIKE`, and requests a refresh.
        // Partial manual input still works; the popup is only a suggestion layer.
        let coin_spot = crate::controls::coin_search::FieldSpot::default();
        let coin_popup = self.coin_popup_open.then(|| {
            // Suggest the coins of the cores whose trades this Report reads, not the whole
            // group's (#1687): with one Auto core selected, another core's markets are coins the
            // filter can never match here. An unscoped Report (empty list) keeps the group search.
            // A sole core is named once above the rows, as the chart's own field does on Main.
            let (results, server_context) = {
                let b = self.backend.read(cx);
                let query = self.coin.read(cx).value();
                let mut cores = self.query_core_uids(b);
                if cores.is_empty() {
                    let hits = crate::controls::coin_search::search(b, &self.group, None, &query);
                    (hits, None)
                } else {
                    moon_core::session::core_order::CoreOrder::new(&b.config)
                        .sort_by(&mut cores, |id| *id);
                    let server = match cores.as_slice() {
                        [core] => crate::controls::coin_search::single_server_context(
                            b,
                            &self.group,
                            Some(&moon_core::config::ChartBucket::Core(*core)),
                        )
                        .map(|name| crate::display_text::flatten_lines(&name)),
                        _ => None,
                    };
                    let hits = crate::controls::coin_search::search_in_cores(
                        b,
                        cores,
                        &query,
                        crate::controls::coin_search::COIN_SEARCH_LIMIT,
                    );
                    (hits, server)
                }
            };
            let view = cx.entity();
            let view_expand = cx.entity();
            let coin_input = self.coin.clone();
            let backend_pick = self.backend.clone();
            // Always a query list: this field filters a report COLUMN, not a set of charts.
            let popup = crate::controls::coin_search::render_popup(
                "rep-coin-search",
                crate::controls::coin_search::CoinResults::Query(results),
                &HashSet::new(),
                &self.coin_expanded,
                false,
                // This field filters a report COLUMN rather than opening a chart, so it is scoped
                // to no core: a row resolves to the first core carrying the instrument, which is
                // the row this list showed first before grouping.
                None,
                server_context,
                // No tabs: this field filters a report column and opens nothing.
                None,
                p,
                cx,
                move |core, market, window, app| {
                    // The filter is textual and runs as SQL `coin LIKE` against the token the CORE
                    // wrote into the report, so the coin has to be the core's own spelling —
                    // `SOL_RP`, not a reading of the market name. Core is selected separately.
                    // Update the mirror before `set_value` so the resulting Change event does not
                    // reopen the popup.
                    // The DISPLAY coin, without a contract tail, plus the trailing space that
                    // asks for an exact ticker: a pick names one coin, so `IO ` keeps BIO and IOTA
                    // out, while the exact match still admits the core's `SOL_RP` and `SOL_0925`
                    // tails of a picked `SOL`. The field then shows the state a typed space would.
                    let base = format!(
                        "{} ",
                        backend_pick
                            .read(app)
                            .session
                            .market_source()
                            .market_label(core, &market)
                            .display_coin()
                    );
                    view.update(app, |this, cx| {
                        this.set_coin_filter_text(base.clone(), window, cx)
                    });
                    // The pick closed the list; holding the keyboard afterwards would eat the
                    // editing shortcuts the hotkeys are bound to. See `release_focus`.
                    crate::controls::coin_search::release_focus(&coin_input, window, app);
                },
                |_core, _market, _app| {},
                move |key, app| {
                    view_expand.update(app, |this, cx| this.toggle_coin_expanded(key, cx));
                },
                |_window, _app| {},
            )
            .absolute()
            .top_full()
            .left_0()
            .mt(px(2.0));
            let report = cx.weak_entity();
            coin_popup_layer(crate::controls::coin_search::dismissible(
                popup,
                &coin_spot,
                crate::controls::coin_search::ClosingPress::Passes,
                &self.backend,
                window,
                cx,
                move |window, app| {
                    let _ = report.update(app, |this, cx| {
                        this.close_coin_popup(cx);
                        crate::controls::coin_search::release_focus(&this.coin, window, cx);
                    });
                },
            ))
        });
        // A trailing space is invisible, so exact mode carries a visible `=` beside the field.
        let coin_exact = moon_core::db::report_coin_is_exact(
            &crate::controls::coin_search::normalize_layout(&self.coin_query),
        );
        let coin_field = div()
            .id("rep-coin-field")
            .relative()
            .tooltip(crate::panels::common::text_tooltip(
                t!("report.filter.coin_tip").to_string(),
            ))
            .child(
                h_flex()
                    .relative()
                    .items_center()
                    .gap_1()
                    .child(
                        div().w(design::ui_px(cx, 90.0)).child(
                            crate::problem_report::covers::covered_input(
                                &self.coin,
                                MoonInput::new("rep-coin")
                                    .state(&self.coin)
                                    .placeholder(t!("report.filter.coin_ph").to_string())
                                    .size(design::INPUT_SIZE)
                                    .cleanable(true),
                            ),
                        ),
                    )
                    .child(coin_spot.probe())
                    .when(coin_exact, |row| {
                        row.child(
                            div()
                                .font_family(design::mono())
                                .text_color(rgb(p.accent))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("="),
                        )
                    }),
            )
            .children(coin_popup);

        // Each divider travels with the section AFTER it, so wrapping can never strand a rule at
        // the right edge. Sections stay atomic and move to the next line instead of introducing a
        // horizontal scrollbar or splitting controls that describe one filter concept.
        let separated = |section: Div| {
            h_flex()
                .flex_none()
                .items_center()
                .gap(design::ui_px(cx, design::CHROME_GAP))
                .child(design::chrome_divider(cx, p))
                .child(section)
        };
        // Shrink before wrapping: while the row still fits one line the two selectors keep their
        // words, and the moment it does not they drop to an icon and a count while the scope
        // caption moves its differences into its tooltip — a second line is the answer only once
        // that has already been given up. `wrap_fit` owns the decision; here the
        // leading section reports one line's height and the row reports its own size.
        let compact = self.wrap_fit.compact();
        let scope_choices = self.scope_choices();
        let line = crate::controls::wrap_fit::LineHeight::default();
        let (core_combo, core_fit) = self.core_combo(compact, cx);
        let core_filters = crate::controls::wrap_fit::measured_section(
            design::chrome_section(cx).child(crate::shell::editor::corner_control(core_combo, cx)),
            &line,
        );
        // "Enabled only" travels in the strategy section: it narrows by the same identity the
        // selector picks, so the two must never wrap apart.
        let strategy_filter = design::chrome_section(cx)
            .child(crate::shell::editor::corner_control(
                self.strategy_combo(compact, cx),
                cx,
            ))
            .child(crate::shell::editor::corner_control(
                self.enabled_strategies_toggle(cx),
                cx,
            ));
        let strategy_mask = self
            .strategy_name_mask_field(cx)
            .map(|field| design::chrome_section(cx).child(field));
        // The one fact the row's own measurement cannot carry beyond its selectors' widths:
        // whether the mask field is one of its sections at all.
        let strategy_mask_present = strategy_mask.is_some();
        // No caption beside the coin field: its placeholder names it without consuming row width.
        // The period leads and the scope dropdown follows it: "which days" is read before "which
        // of their trades".
        let trade_filters = design::chrome_section(cx)
            .child(crate::shell::editor::corner_control(coin_field, cx))
            .child(crate::shell::editor::corner_control(
                self.period_combo(cx),
                cx,
            ));
        let scope_filters = design::chrome_section(cx).child(crate::shell::editor::corner_control(
            self.scope_control.clone(),
            cx,
        ));
        // Manual bounds exist in windows and on an Auto tab (`date_bounds_visible`). Each caption
        // stays attached to its field, while From and To remain independent sections so a narrow
        // host can wrap between them.
        let dates_shown = self.date_bounds_visible(self.backend.read(cx));
        self.dates_rendered = dates_shown;
        let date_filters = dates_shown.then(|| {
            let from = design::chrome_section(cx)
                .child(
                    div()
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text_soft))
                        .child(t!("report.filter.from").to_string()),
                )
                .child(
                    div()
                        .w(px(date_range::field_width(cx)))
                        .whitespace_nowrap()
                        .child(
                            MoonDateTimePicker::new("rep-from", &self.from)
                                .placeholder(t!("report.filter.date_ph").to_string())
                                .cleanable(true)
                                .render(),
                        ),
                );
            let to = design::chrome_section(cx)
                .child(
                    div()
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text_soft))
                        .child(t!("report.filter.to").to_string()),
                )
                .child(
                    div()
                        .w(px(date_range::field_width(cx)))
                        .whitespace_nowrap()
                        .child(
                            MoonDateTimePicker::new("rep-to", &self.to)
                                .placeholder(t!("report.filter.date_ph").to_string())
                                .cleanable(true)
                                .render(),
                        ),
                );
            [from, to]
        });
        let actions = design::chrome_section(cx)
            .child(crate::shell::editor::corner_control(
                self.export_menu(cx),
                cx,
            ))
            .child(crate::shell::editor::corner_control(
                self.columns_menu(cx),
                cx,
            ));
        let filters = h_flex()
            .track_focus(&self.filter_focus)
            .w_full()
            .flex_wrap()
            .gap(design::ui_px(cx, design::CHROME_GAP))
            .items_center()
            .px_2()
            .py_1()
            .child(core_filters)
            .child(separated(strategy_filter))
            .children(strategy_mask.map(separated))
            .child(separated(trade_filters))
            .children(date_filters.into_iter().flatten().map(separated))
            .child(separated(scope_filters))
            // Export and Columns retain the trailing edge without a flexible wrapping spacer.
            .child(separated(actions).ml_auto());
        let filters = crate::controls::wrap_fit::measured_row(
            filters,
            &line,
            cx.entity(),
            self.wrap_fit,
            crate::controls::wrap_fit::RowFit {
                // Only rule 4 reads it, and only a COMPACT row reaches that rule: measuring the
                // saving on a full row would be two text fits per frame for a number nothing looks
                // at. The compact width comes from the same frame that drew it.
                saving: if compact {
                    controls::compact_row_saving(
                        cx,
                        core_fit.full_w,
                        core_fit.compact_w,
                        self.strategy_full_width(cx),
                        controls::scope_compact_saving(
                            cx,
                            &controls::scope_differences(&scope_choices),
                        ),
                    )
                } else {
                    0.0
                },
                signature: controls::filter_row_signature(
                    cx,
                    dates_shown,
                    strategy_mask_present,
                    core_fit.full_w,
                    controls::FilterRowLabels::of(&self.period, &scope_choices),
                ),
            },
            |panel, fit| panel.wrap_fit = fit,
        );

        // Apply the host's display lens without changing the user's persisted visibility set.
        let hide_core_name = self.hide_core_name_column(self.backend.read(cx));
        let vis = columns::effective_visible_columns(&self.cols, &self.visible, hide_core_name)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        // Resolve `LoadState` before inspecting schema or visibility. A failed
        // or not-ready read can coexist with an empty cached schema and must show
        // its database note, not the user-preference message for hidden columns.
        // Loaded empty rows keep the table's header and overlay, so this view
        // deliberately never classifies `Note::Empty`.
        let table_el: AnyElement = match self.data.view(|_| false) {
            Err(note) => note_el("rep-table-note", note, 12.0, p, cx),
            // A successful read with no report columns means the core schema is
            // not available yet.
            Ok(_) if self.cols.is_empty() => note_el("rep-table-note", Note::NotReady, 12.0, p, cx),
            // Columns exist, so an empty visible set is a user preference.
            Ok(_) if vis.is_empty() => div()
                .p_3()
                .text_color(rgb(p.text_soft))
                .child(t!("report.all_cols_hidden").to_string())
                .into_any_element(),
            Ok(data) => self.table_el(data.clone(), &vis, p, cx),
        };
        // Both the driver detail and the recovery hint can contain local paths.
        let table_el = if matches!(self.data, LoadState::Failed(_)) {
            crate::problem_report::covers::covered_whole(table_el)
        } else {
            table_el
        };
        // These states permit reads, so their notice must accompany ready content as well.
        // A query failure must not hide the separate fact that new trades are not recorded.
        // The way out of an incomplete check rides under its notice, and a failed attempt keeps
        // history readable and offers it again.
        let recovery_notice = self
            .recovery_notice
            .filter(|notice| match notice {
                db::report_recovery::RecoveryNotice::CheckRunning => true,
                db::report_recovery::RecoveryNotice::RecordingStopped { .. }
                | db::report_recovery::RecoveryNotice::CheckIncomplete { .. } => true,
                db::report_recovery::RecoveryNotice::FreshReplicaFailed => true,
                // A failed read already carries the same text through its access-denied note.
                // `Failed` reaches readable history when a set-aside could not be withdrawn: the
                // files are back, but recording is off and the next start finishes the move.
                db::report_recovery::RecoveryNotice::Recovered { .. }
                | db::report_recovery::RecoveryNotice::Failed { .. }
                | db::report_recovery::RecoveryNotice::FreshReplicaRunning
                | db::report_recovery::RecoveryNotice::FreshReplicaStarted { .. } => {
                    !matches!(self.data, LoadState::Failed(_))
                }
                _ => false,
            })
            .map(|notice| {
                let (title, detail) = crate::report_notice::recovery_notice_text(Some(notice));
                let action = crate::report_notice::fresh_replica_action(
                    "rep-fresh-replica",
                    cx.entity().downgrade(),
                    cx,
                );
                v_flex()
                    .flex_none()
                    .gap(design::ui_px(cx, 6.0))
                    .px(design::ui_px(cx, 12.0))
                    .py(design::ui_px(cx, 6.0))
                    .child(moon_ui::MoonAlert::info("rep-recovered-note", detail).title(title))
                    .children(action)
            })
            .map(crate::problem_report::covers::covered_whole);

        // Exact totals over the full filtered period. WHY the row is split into a never-yielding
        // head and one clipping tail is stated once, in `totals.rs`'s module doc; what only this
        // file knows is how that split is expressed in flex, below.
        // The row doubles as the selection bar: while rows are selected it carries their commands
        // and uses an accent tint to distinguish the active selection state.
        let selection_actions = self.selection_actions(p, cx);
        let marker = self.scope_marker(self.backend.read(cx));
        // The full-summary flag is on the snapshot, captured with its filter. A live scope read
        // here would label the previous totals with the selection the user just made.
        let mut facts = totals::footer_facts(
            self.data.data().map(Arc::as_ref),
            matches!(self.data, LoadState::Failed(_)),
            &self.valuation_status,
            moon_core::util::now_unix_ms_i64(),
            marker.as_ref(),
        );
        let b = self.backend.read(cx);
        if let Some(scope) = self.report_scope(b)
            && (scope.ids().is_empty() || self.data.data().is_none())
            && let Some(message) = self.block.missing(b, &scope)
        {
            facts.essential = vec![totals::fact(message, totals::FactTone::Soft, false)];
            facts.tail.clear();
            facts.trailing.clear();
        }
        let base_tip = totals::footer_tooltip(&facts);
        // The closing hint line lives in the tooltip only, never on the row itself.
        let tip: SharedString = match &marker {
            Some(marker) if marker.hides_anything() => {
                marker.tooltip(std::slice::from_ref(&base_tip))
            }
            _ => base_tip,
        }
        .into();
        let body = design::t_body(cx);
        // Read here, not inside `fact_el`: that closure cannot borrow `cx`.
        let facet = design::is_facet(cx);
        // Every fact is `flex_none`, which is load-bearing in the tail alone: earlier facts retain
        // their intrinsic widths while overflow clips the tail at its right edge.
        let fact_el = move |index: usize, fact: totals::FooterFact| {
            let color = match fact.tone {
                totals::FactTone::Soft | totals::FactTone::Untrusted => {
                    design::footer_tone_color(p, MoonTone::Muted)
                }
                // Through the accessors: the light theme needs its darker tokens to stay legible,
                // and this match is the one place the footer picks a money colour.
                totals::FactTone::Positive => design::footer_tone_color(p, MoonTone::Positive),
                totals::FactTone::Negative => design::footer_tone_color(p, MoonTone::Danger),
                totals::FactTone::Alarm => design::danger_color(p),
                totals::FactTone::Warn => p.orange,
            };
            let el = div()
                .id(index)
                .when(fact.spelled.is_some() && index == 0, |el| {
                    el.debug_selector(|| "report-total-count".into())
                })
                .flex_none()
                .text_size(body)
                .text_color(rgb(color))
                // A theme-token border creates hierarchy without becoming localized/spoken text.
                .when(fact.section_start, |chip| {
                    let chip = chip.pl_2().border_l_1().border_color(rgb(p.border));
                    // Facet skin: the rule before a section fades toward its ends.
                    if facet {
                        design::facet_left_rule(
                            chip,
                            design::facet_ink(p, design::FACET_CHROME_RULE),
                        )
                    } else {
                        chip
                    }
                })
                // `footer_text_style`'s Total branch does nothing past what this row already sets
                // (`t_body` + `color`) besides SEMIBOLD, and it cannot be called here: `fact_el` is
                // a `move` closure over `cx: &mut Context<Self>` (not `Copy`), so routing this arm
                // through the helper would move `cx` into the closure and strand every later use of
                // it in `render` (`footer_row(cx)` included). SEMIBOLD applied directly instead.
                .when(fact.bold, |chip| chip.font_weight(FontWeight::SEMIBOLD))
                .child(if fact.amount {
                    crate::problem_report::covers::covered_sum(fact.text)
                } else {
                    fact.text.into_any_element()
                });
            match fact.tip {
                // A fact carrying diagnostics keeps its own tooltip; hovering it wins over the
                // group's, so the codes stay one hover away without crowding the visible row.
                Some(text) => el
                    .tooltip(crate::panels::common::text_tooltip(text))
                    .into_any_element(),
                None => el.into_any_element(),
            }
        };
        let fact_group = |id: &'static str, tip: SharedString, group: Vec<totals::FooterFact>| {
            h_flex()
                .id(id)
                .items_center()
                .gap_2()
                .tooltip(crate::panels::common::text_tooltip(tip))
                .children(group.into_iter().enumerate().map(|(index, fact)| {
                    crate::panels::common::whole_rows::figure(fact_el(index, fact))
                }))
        };
        // Head and tail are DIRECT children of the row, never nested in a shared box. Nested, the
        // wrapper would take a zero flex basis and be allocated only the width the commands leave,
        // while its `flex_none` head kept painting at full width — straight over the command
        // buttons. As siblings the row lays them out sequentially, so the worst case is a clean
        // overflow off the panel's clipped edge rather than overlapping glyphs. The tooltip rides
        // the two groups, not the row, which also keeps it from rising over a command button.
        let essential = fact_group("rep-totals-head", tip.clone(), facts.essential).flex_none();
        // Zero flex basis: the tail grows into whatever the commands leave and contributes nothing
        // to shrink, so a shortfall lands on the commands.
        let clipping = fact_group("rep-totals-tail", tip.clone(), facts.tail)
            .flex_1()
            .min_w_0()
            .overflow_hidden();
        // Pinned right: the shown-rows tally describes the grid, not the money, so it sits at the
        // far edge. `ml_auto` inside the row, not inside the tail — nested in the clipping box it
        // would be pushed out of view instead of holding the edge.
        //
        // It yields that edge entirely while rows are selected: the selection commands take it,
        // and the width the tally gives back goes to the clipping tail, which is where the money
        // that a selection is about to act on lives. The fact still reaches the row tooltip.
        let shown = selection_actions.is_none().then(|| {
            fact_group("rep-totals-shown", tip, facts.trailing)
                .flex_none()
                .ml_auto()
        });
        let totals = crate::panels::footer_row(cx)
            .overflow_hidden()
            .when(selection_actions.is_some(), |row| {
                row.bg(rgba_from(p.accent, 0.08))
            })
            .when(
                matches!(self.data, LoadState::Loading { stale: Some(_) }),
                |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_color(rgb(p.orange))
                            .child(t!("profit_monitor.refreshing").to_string()),
                    )
                },
            )
            .child(essential)
            .child(clipping)
            .children(shown)
            // No commands in the no-data arms: a read that fails or has not landed clears the
            // selection first (`query.rs`, the `Err` arm), so this is `None` there.
            .children(selection_actions);

        let root = v_flex()
            .id(self.block.element_id("report-panel"))
            .size_full()
            .relative()
            .track_focus(&self.focus)
            // Presses reach the double-click tracker from both sides: inside the panel before any
            // child (capture), outside it so a series this panel never saw cannot pair up. A press
            // on an occluding overlay drawn over the panel reaches neither — see `double_click`.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.on_report_press(event, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.double_click.press_elsewhere();
            }))
            .on_key_down(cx.listener(Self::on_report_key))
            .on_action(cx.listener(Self::on_report_copy))
            // Set monospace on the panel root, as in Orders, Assets, Analytics, and Screener.
            // Detached panels do not inherit it from the shell header; without this, Report would
            // render in Inter and diverge from the docked view and monospace-based core-selector
            // width measurement.
            .font_family(design::mono())
            // Facet skin: the body stays unfilled — the dock's surface shows through in a tab,
            // the window backdrop in the standalone window.
            .when(!design::is_facet(cx), |this| this.bg(rgb(p.table_body)))
            .when(self.standalone, |this| {
                this.child(window::report_header(
                    p,
                    &self.table_state,
                    self.standalone_title(),
                    cx,
                ))
            })
            .when(self.block.filters_visible(self.backend.read(cx)), |row| {
                row.child(filters)
            })
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).bg(border),
            ))
            .children(recovery_notice)
            .child(table_el)
            // The comment of the current row, directly above the totals: full width, so a long
            // comment wraps to as many lines as it needs instead of being truncated in its cell.
            // It sits ABOVE the rule that closes the table, not below it, so showing it adds
            // exactly its own height — the pane sizes itself in whole table rows, and a stray
            // pixel of rule would put the table's unused tail back out of step.
            // Only where a table exists to click: on a failed or not-ready read, or with every
            // column hidden, the panel already carries its own note and the pane would be a strip
            // that can never fill. A core whose schema has no `comment` column gets no pane at all
            // rather than one that can only ever say "no comment".
            .when(
                self.show_comment
                    && self.selection.current().is_some()
                    && self.data.data().is_some()
                    && !vis.is_empty()
                    && self.cols.iter().any(|column| column == "comment"),
                |this| {
                    this.child(crate::problem_report::covers::covered_whole(
                        self.comment_pane(p, cx),
                    ))
                },
            )
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).bg(border),
            ))
            .child(totals);
        if self.standalone {
            root.child(
                MoonWindowFrame::tool("report-window-frame-hit", 0.0)
                    .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(window::REPORT_HEADER_H)
                    .leading_inset(design::titlebar_leading_inset())
                    .show_controls(design::show_custom_window_controls())
                    .hit_overlay(),
            )
            .children(crate::problem_report::covers::host_stamp(
                &self.backend,
                crate::problem_report::covers::Host::Panel("Report"),
                window,
                cx,
            ))
        } else {
            root
        }
    }
}

#[cfg(test)]
mod tests;
