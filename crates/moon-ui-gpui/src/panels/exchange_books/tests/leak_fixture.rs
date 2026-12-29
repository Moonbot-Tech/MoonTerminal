//! Reuse the populated multi-venue depth stand with independent private values.

use super::{Case, Probe, model};
use crate::panels::ExchangeBooksPanel;
use gpui::{AnyView, App, AppContext};

impl ExchangeBooksPanel {
    /// Change the header amount independently of the amounts inside individual book columns.
    pub(crate) fn books_fixture(suffix: char, amount: f64, cx: &mut App) -> AnyView {
        let mut books = model(Case::OwnSize);
        books.size = Some(amount + 500.);
        for (index, column) in books.columns.iter_mut().enumerate() {
            column.selected.name = format!("C{index}{suffix}");
            column.selected.size_usdt = Some(amount);
        }
        cx.new(|_| Probe::with_books(books)).into()
    }
}
