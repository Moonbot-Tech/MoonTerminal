//! The auto-figures popup of the Levels tab: the chart's own popup, opened for the rows this tab
//! picks coins by.
//!
//! The popup hangs in the page's row, so whatever it reads while drawing the page follows. It is
//! drawn from what the page holds instead — the list read when it opens, after an edit made in it and
//! once a second for an edit made elsewhere — and `Backend` is read outside the draw only.

use gpui::*;
use moon_core::config::ChartTheme;
use moon_core::config::auto_figures::{AutoFigureSet, AutoFiguresCfg};

use super::LevelView;
use crate::Backend;
use crate::chart_tabs::auto_figures_popup::{FigureSetHost, stored_cfg};

impl LevelView {
    /// Take the list as it is stored now into the popup, if it is up and shows another.
    pub(super) fn reread_figures(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.figures_popup else {
            return;
        };
        let stored = stored_cfg(&self.backend, AutoFigureSet::LevelGrid, cx);
        if stored != *shown {
            self.figures_popup = Some(stored);
            cx.notify();
        }
    }
}

impl FigureSetHost for LevelView {
    fn figure_backend(&self) -> &Entity<Backend> {
        &self.backend
    }

    fn figure_set(&self, _cx: &App) -> AutoFigureSet {
        AutoFigureSet::LevelGrid
    }

    fn figure_popup_open(&self) -> bool {
        self.figures_popup.is_some()
    }

    fn report_figure_popup(&mut self, open: bool, cx: &mut Context<Self>) {
        self.show_figure_popup(open, cx);
    }

    fn show_figure_popup(&mut self, show: bool, cx: &mut Context<Self>) {
        if show != self.figure_popup_open() {
            self.figures_popup =
                show.then(|| stored_cfg(&self.backend, AutoFigureSet::LevelGrid, cx));
            cx.notify();
        }
    }

    fn figure_set_written(&mut self, cx: &mut Context<Self>) {
        self.adopt(cx);
        self.reread_figures(cx);
    }

    fn figure_cfg(&self, cx: &App) -> AutoFiguresCfg {
        match &self.figures_popup {
            Some(shown) => shown.clone(),
            None => stored_cfg(&self.backend, AutoFigureSet::LevelGrid, cx),
        }
    }

    fn figure_theme(&self, _cx: &App) -> ChartTheme {
        self.style.theme.clone()
    }
}
