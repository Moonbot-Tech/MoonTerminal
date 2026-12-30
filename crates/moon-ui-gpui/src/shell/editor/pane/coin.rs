//! A read-only market lookup shared by charts, exchange books and coin-change tiles.

use std::{collections::HashSet, rc::Rc};

use gpui::{App, Context, InteractiveElement, ParentElement, Styled, div};
use moon_core::config::presets::sections::blocks::CoinRef;
use moon_ui::{MoonButton, MoonInput};
use rust_i18n::t;

use super::form::{self, Form};
use crate::{controls::coin_search, design, shell::editor::Editor};

/// One window has one group and one query, shared by chart and book forms.
#[derive(Default)]
pub(super) struct Matches {
    query: Option<String>,
    rows: Vec<(String, String)>,
}

impl Matches {
    /// Pointer movement must never walk the group's market catalogues.
    pub fn refresh(&mut self, editor: &Editor, query: &str, cx: &App) {
        let query = query.trim();
        if self.query.as_deref() == Some(query) {
            return;
        }
        self.query = Some(query.to_owned());
        self.rows.clear();
        let b = editor.backend.read(cx);
        let mut seen = HashSet::new();
        if query.is_empty() {
            for (core, market) in b.recent_coins() {
                if b.config
                    .servers
                    .iter()
                    .any(|s| s.group == editor.group && s.id == core)
                    && seen.insert(market.clone())
                {
                    self.rows.push((market.clone(), market));
                }
            }
        } else {
            #[cfg(test)]
            super::super::tests::SEARCHES.with(|n| n.set(n.get() + 1));
            let text = coin_search::normalize_layout(query);
            for hit in coin_search::search(b, &editor.group, None, &text) {
                if seen.insert(hit.market.clone()) {
                    self.rows.push((hit.market, hit.label.pair()));
                }
            }
        }
    }
}

/// A fixed market is stored by its catalog key even when the search label is a human-readable pair.
pub(super) fn field(
    form: &mut Form<'_>,
    coin: CoinRef,
    change: impl Fn(&mut Editor, &str, CoinRef, &mut Context<Editor>) + 'static,
) {
    let label = match &coin {
        CoinRef::Shared => t!("dock.twin.shared_coin").to_string(),
        CoinRef::Stack => t!("dock.twin.stack_coin").to_string(),
        CoinRef::Fixed(market) => market.clone(),
    };
    let fixed_only = form.kind == moon_core::config::presets::ids::BlockKind::Tile;
    if !form.disclosure(
        "coin",
        t!("dock.coins.coin").to_string(),
        label,
        fixed_only.then_some(crate::problem_report::covers::Kind::Whole),
        form.editor.saving,
    ) {
        return;
    }
    let pane = &form.screen.read(form.cx).pane;
    let input = &pane.market;
    let matches = &pane.matches;
    let searching = matches.query.as_deref().is_some_and(|q| !q.is_empty());
    let mut options = if fixed_only {
        Vec::new()
    } else {
        vec![
            (CoinRef::Shared, t!("dock.twin.shared_coin").to_string()),
            (CoinRef::Stack, t!("dock.twin.stack_coin").to_string()),
        ]
    };
    if !searching && let CoinRef::Fixed(market) = &coin {
        options.push((coin.clone(), market.clone()));
    }
    for (market, label) in &matches.rows {
        if searching || !matches!(&coin, CoinRef::Fixed(fixed) if fixed == market) {
            options.push((CoinRef::Fixed(market.clone()), label.clone()));
        }
    }
    form.add(
        div()
            .w_full()
            .h(design::ui_px(form.cx, 32.))
            .flex_none()
            .debug_selector(|| "editor-market-input".into())
            .child(crate::problem_report::covers::covered_input(
                input,
                MoonInput::new("editor-market")
                    .state(input)
                    .cleanable(true)
                    .disabled(form.editor.saving)
                    .size(design::INPUT_SIZE)
                    .placeholder(t!("chart.coin.search").to_string()),
            )),
    );
    let change = Rc::new(change);
    for (i, (value, label)) in options.into_iter().enumerate() {
        let weak = form.screen.downgrade();
        let name = form.name.to_owned();
        let change = change.clone();
        form.add(crate::problem_report::covers::covered_if(
            fixed_only,
            MoonButton::new(("editor-market-choice", i))
                .full_width()
                .small()
                .ghost()
                .selected(value == coin)
                .disabled(form.editor.saving)
                .label(form.button_text(&label, false))
                .tooltip(label)
                .on_click(move |_, w, cx| {
                    w.blur();
                    let _ = weak.update(cx, |s, cx| {
                        s.pane.dismiss();
                        form::update(&s.editor, &name, cx, |e, n, cx| {
                            change(e, n, value.clone(), cx)
                        });
                        cx.notify();
                    });
                }),
        ));
    }
    if searching && matches.rows.is_empty() {
        form.add(t!("editor.not_found").to_string());
    }
}
