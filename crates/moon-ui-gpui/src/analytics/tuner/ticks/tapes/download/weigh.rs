//! What the order in the form would take. The archives are asked about every coin, which takes from a
//! second to a minute, so it is asked a moment after the last change, the question before is given up
//! at once, and an answer that is of another order is never shown.

use std::time::Duration;

use gpui::*;
use moon_core::market::tape_download::{Estimate, NoEstimate};
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::form::Asked;
use super::{DownloadWindow, words};
use crate::backend::tape_download::Estimating;
use crate::design;

/// How long after a change the archives are asked: a name is typed by then.
const PAUSE: Duration = Duration::from_millis(500);

/// How often it is looked how many coins are asked about.
const LOOK: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Weigh {
    /// `None` until the archives have answered about the order as it stands.
    answer: Option<Result<Estimate, NoEstimate>>,
    /// The question under way; let go of, it is given up.
    asking: Option<Estimating>,
    /// Waits for the answer and tells of the progress; it ends with the order it asks about.
    follows: Option<Task<()>>,
}

impl Weigh {
    /// Whether the answer tells of trouble that may be over by now: no connection, or no room.
    pub(super) fn may_have_passed(&self) -> bool {
        match &self.answer {
            Some(Ok(estimate)) => words::lacks_room(estimate),
            Some(Err(_)) => true,
            None => false,
        }
    }

    fn asked(&self) -> usize {
        self.asking.as_ref().map_or(0, Estimating::asked)
    }
}

impl DownloadWindow {
    /// Ask anew what the order would take. What was known is of another one.
    pub(super) fn weigh(&mut self, cx: &mut Context<Self>) {
        self.form.weigh = Weigh::default();
        let Ok(Asked { order, markets }) = self.form.ask(cx) else {
            return;
        };
        self.form.weigh.follows = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            executor.timer(PAUSE).await;
            let ask = this.update(cx, |this, cx| {
                let downloads = &this.downloads;
                let mut asking = downloads.update(cx, |of, cx| of.estimate(order, markets, cx));
                let none = Task::ready(Err(NoEstimate::Cancelled));
                let answer = std::mem::replace(&mut asking.answer, none);
                this.form.weigh.asking = Some(asking);
                answer
            });
            let Ok(answer) = ask else {
                return;
            };
            let looks = this.update(cx, |_, cx| Self::follow_question(cx));
            let answer = answer.await;
            drop(looks);
            let _ = this.update(cx, |this, cx| {
                this.form.weigh.answer = Some(answer);
                this.form.weigh.asking = None;
                cx.notify();
            });
        }));
    }

    /// Tell how many coins are asked about, as that grows.
    fn follow_question(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut seen = 0;
            loop {
                executor.timer(LOOK).await;
                let look = this.update(cx, |this, cx| {
                    let asked = this.form.weigh.asked();
                    if std::mem::replace(&mut seen, asked) != asked {
                        cx.notify();
                    }
                });
                if look.is_err() {
                    return;
                }
            }
        })
    }

    /// Why the order as it stands cannot be given. Only an answer about this very order holds it back:
    /// while the archives are asked it can be given, and the download looks at the room itself.
    pub(super) fn held_back(&self, asked: &Asked) -> Option<String> {
        let Some(Ok(estimate)) = &self.form.weigh.answer else {
            return None;
        };
        words::held_back(estimate, asked.markets.len(), &asked.order.conditions)
    }

    /// The weight in words, or how far the question is.
    pub(super) fn weighed(&self, asked: &Asked, p: MoonPalette, cx: &App) -> AnyElement {
        let weigh = &self.form.weigh;
        let of = asked.markets.len();
        let lines = match &weigh.answer {
            None => {
                let text = match weigh.asked() {
                    0 => t!("backtest_download.weigh.counting").to_string(),
                    n => t!("backtest_download.weigh.counting_n", n = n, of = of).to_string(),
                };
                vec![words::Told::plain(text)]
            }
            Some(Err(why)) => vec![words::Told::warning(words::no_estimate(why), None)],
            Some(Ok(estimate)) => words::estimate(estimate, of, &asked.order.conditions),
        };
        v_flex()
            .debug_selector(|| "tape-download-weigh".into())
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 2.0))
            .children((lines.into_iter()).map(|of| words::line(of.text, of.tip, of.warns, p)))
            .into_any_element()
    }
}
