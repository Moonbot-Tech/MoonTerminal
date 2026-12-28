//! Change detection for the live feed's shared-settings diagnostics.

use moon_core_settings::{CoreConfig, SharedConfig, fav_markets_list};

use crate::feed::core_label;

/// Last observed settings text and marked markets, kept across feed reconnects.
#[derive(Default)]
pub(super) struct SettingsDiagLatch {
    /// The marked-markets list as `channels.settings` last reported it, so a line is written when
    /// the core's own list MOVES rather than once per settings event.
    ///
    /// `None` until the first observation, which is itself worth a line: it answers "does this core
    /// carry anything in that field at all", which is the first question asked of it.
    fav_logged: Option<String>,
    /// Every non-empty text field as `channels.settings` last reported it; see
    /// [`Self::note_settings_text`].
    text_logged: Option<Vec<String>>,
}

impl SettingsDiagLatch {
    /// Report every non-empty TEXT field of the core's safe-share snapshot to `channels.settings`,
    /// when any of them changes.
    ///
    /// The question it answers is "where does MoonBot keep the list I just edited": its own star
    /// writes SOMEWHERE, the field named for it (`trading.fav_markets`) did not move when a market
    /// was added on the core, and no amount of reading either source settles which field did. The
    /// snapshot carries exactly twenty text fields, so listing the non-empty ones is a short line
    /// that names the answer outright.
    ///
    /// Written on change only, first observation included, for the reason the blacklist line beside
    /// it is: the projection is republished on every settings event.
    ///
    /// Args:
    ///     server_id: Core the line is stamped with.
    ///     cfg: The core's safe-share snapshot, as retained.
    pub(super) fn note_settings_text(&mut self, server_id: u64, cfg: &SharedConfig) {
        if !crate::settings_diag::enabled() {
            self.text_logged = None;
            return;
        }
        let fields: [(&str, &str); 20] = [
            ("trading.fav_markets", &cfg.trading.fav_markets),
            (
                "trading.coins_black_list_text",
                &cfg.trading.coins_black_list_text,
            ),
            (
                "trading.h_pos_black_list_text",
                &cfg.trading.h_pos_black_list_text,
            ),
            (
                "trading.h_pos_black_list_add",
                &cfg.trading.h_pos_black_list_add,
            ),
            ("trading.manual_strategy", &cfg.trading.manual_strategy),
            ("trading.auto_lev_control", &cfg.trading.auto_lev_control),
            (
                "trading.clear_triggers_string",
                &cfg.trading.clear_triggers_string,
            ),
            (
                "trading.no_trades_markets_text",
                &cfg.trading.no_trades_markets_text,
            ),
            ("signals.pump_channel", &cfg.signals.pump_channel),
            ("signals.msg_keywords_long", &cfg.signals.msg_keywords_long),
            (
                "signals.msg_keywords_short",
                &cfg.signals.msg_keywords_short,
            ),
            ("signals.msg_token_tags", &cfg.signals.msg_token_tags),
            ("signals.msg_black_words", &cfg.signals.msg_black_words),
            ("signals.lower_price_words", &cfg.signals.lower_price_words),
            ("signals.strats_filter", &cfg.signals.strats_filter),
            ("signals.news_tags_filter", &cfg.signals.news_tags_filter),
            (
                "signals.news_tokens_filter",
                &cfg.signals.news_tokens_filter,
            ),
            ("visual.ai_card_model", &cfg.visual.ai_card_model),
            ("visual.ai_card_prompt", &cfg.visual.ai_card_prompt),
            ("ui.strat_editor_chapters", &cfg.ui.strat_editor_chapters),
        ];
        // Keep the original change detection, including equal-length edits. Only field keys and
        // lengths go to the sink. Text can include private strategy names and prompt contents.
        let shot: Vec<String> = fields
            .iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .map(|(name, value)| {
                let head: String = value.chars().take(300).collect();
                let cut = match head.chars().count() < value.chars().count() {
                    true => "…",
                    false => "",
                };
                format!("{name} len={} \"{head}{cut}\"", value.len())
            })
            .collect();
        if self.text_logged.as_deref() == Some(shot.as_slice()) {
            return;
        }
        crate::settings_diag::line(&format!(
            "{} settings text: {}",
            core_label(server_id),
            match shot.is_empty() {
                true => "(every text field is empty)".to_string(),
                false => fields
                    .iter()
                    .filter(|(_, value)| !value.trim().is_empty())
                    .map(|(field, value)| format!("{field} len={}", value.len()))
                    .collect::<Vec<_>>()
                    .join(" | "),
            }
        ));
        self.text_logged = Some(shot);
    }

    /// Report the core's marked-markets list to `channels.settings` when it changes.
    ///
    /// The field this terminal's star reads and writes is `trading.fav_markets`, and what MoonBot
    /// itself does with it is not settled by reading either source — the repo's own settings map
    /// marks it "под вопросом". So the question is answered the way this channel answers the two
    /// blacklist ones: by writing down what the CORE actually holds, before and after a change is
    /// made on either side.
    ///
    /// Written on change only, first observation included: the projection is republished on every
    /// compact settings event, and a line per event would bury the one that matters.
    ///
    /// Args:
    ///     server_id: Core the line is stamped with.
    ///     config: The projection just built from that core's snapshot.
    pub(super) fn note_fav_markets(&mut self, server_id: u64, config: &CoreConfig) {
        if !crate::settings_diag::enabled() {
            // Switched off: the next switch-on reports what the core holds then, not what it held
            // when the channel was last on.
            self.fav_logged = None;
            return;
        }
        if self.fav_logged.as_deref() == Some(config.fav_markets.as_str()) {
            return;
        }
        let markets = fav_markets_list(&config.fav_markets);
        crate::settings_diag::line(&format!(
            "{} fav_markets len={} count={} raw=\"{}\"",
            core_label(server_id),
            config.fav_markets.len(),
            markets.len(),
            config.fav_markets,
        ));
        self.fav_logged = Some(config.fav_markets.clone());
    }
}
