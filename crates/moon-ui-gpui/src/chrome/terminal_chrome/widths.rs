//! One set of passive GPUI measurements per shell. Never retain elements or their actions.

use super::*;

/// A selector, badge or update can change width without any window resize.
#[derive(PartialEq)]
pub(super) struct Labels {
    pub style: crate::chrome::MeasureStyle,
    pub width: f32,
    pub mode: WorkspaceMode,
    pub preset: String,
    pub core: CoreFace,
    pub trade_emu: Option<bool>,
    pub update: crate::update::UpdateState,
    pub market: Option<(String, bool)>,
    pub overview: bool,
    pub edited: bool,
}

/// A missing account and an account with no usable balance have different placeholders.
type Account = Option<Option<(BalanceState, f64, f64)>>;

/// The combined fixed width suffices until a placement can move independently.
struct Measurements {
    labels: Labels,
    account: Account,
    ticker: Ticker,
    needs: HeaderNeeds,
    brand: f32,
    core: f32,
    update: f32,
}

/// The shell can defer its header to a nested region. Keep measurements with the
/// window so the eager and deferred paths see the same last layout.
#[derive(Default)]
pub(crate) struct HeaderWidths(Option<Box<Measurements>>);

impl HeaderWidths {
    /// A price change only invalidates the two ticker samples. Never include a
    /// previous fit decision, strategy stretch or popup corner in the next fit.
    pub(super) fn measure(
        &mut self,
        labels: Labels,
        account: Account,
        ticker: &Ticker,
        clock: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> (HeaderNeeds, f32, f32, f32) {
        if let Some(last) = &mut self.0
            && last.labels == labels
        {
            if last.account != account {
                last.needs.balance = HeaderNeeds::balance_widths(account, window, cx);
                last.account = account;
            }
            if &last.ticker != ticker {
                last.needs.ticker = HeaderNeeds::ticker_widths(ticker, window, cx);
                last.ticker.clone_from(ticker);
            }
            last.needs.clock = clock.ceil();
            return (last.needs, last.brand, last.core, last.update);
        }

        let p = MoonPalette::active(cx);
        let width = labels.width;
        let faces = fixed_faces(
            (mode_label(labels.mode), labels.preset.clone()),
            labels.core.render(width, p, cx),
            labels.trade_emu,
            &labels.update,
            width,
            cx,
        );
        let market = labels
            .market
            .as_ref()
            .map(|(text, picker)| crate::chrome::market_badge::badge_face(text, *picker, cx));
        let needs = HeaderNeeds::measure(faces, market, account, ticker, clock, window, cx);
        let mut brand = 0.;
        let mut core = 0.;
        let mut update = 0.;
        if labels.edited {
            let mark = header_brand(div(), false, p, cx);
            brand = fit::natural_width("measure-mark", mark, window, cx);
            core = fit::natural_width("measure-core", labels.core.render(width, p, cx), window, cx);
            if let Some(label) = update_button::update_button_label(&labels.update) {
                let sample = update_button::cluster(
                    label,
                    &labels.update,
                    String::new(),
                    p,
                    cx,
                    width,
                    |_, _, _| {},
                );
                update = fit::natural_width("measure-update", sample, window, cx);
            }
        }
        self.0 = Some(Box::new(Measurements {
            labels,
            account,
            ticker: ticker.clone(),
            needs,
            brand,
            core,
            update,
        }));
        (needs, brand, core, update)
    }
}
