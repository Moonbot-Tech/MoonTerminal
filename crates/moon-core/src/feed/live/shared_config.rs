//! Keeps the live feed's automation hold and diagnostics around the shared-config writer.

pub(super) use moon_core_settings::core_config_from_proto;
use moon_core_settings::{CoreConfig, CoreConfigEditEvent, FieldMask, SharedConfig};
use moonproto::MoonClient;

use crate::feed::core_label;

mod automation;

/// Per-core feed adapter that holds queued edits while an automation write awaits its echo.
pub(in crate::feed) struct SharedConfigSequence {
    seq: moon_core_settings::SharedConfigSequence,
    automation: Option<automation::PendingAutomation>,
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

impl SharedConfigSequence {
    /// Create a writer with no pending work or diagnostic observations.
    pub(in crate::feed) fn new() -> Self {
        Self {
            seq: moon_core_settings::SharedConfigSequence::new(),
            automation: None,
            fav_logged: None,
            text_logged: None,
        }
    }

    /// End the automation observation and keep ordinary edits queued for the new connection.
    pub(in crate::feed) fn prepare_reconnect(&mut self) {
        self.cancel_automation("connection changed before settings confirmation");
        self.seq.prepare_reconnect();
    }

    /// Drop work belonging to the previous core instance.
    pub(in crate::feed) fn forget_queue(&mut self) {
        self.cancel_automation("core changed before settings confirmation");
        self.seq.forget_queue();
    }

    /// Queue the edited projection with the fields the surface intended to change.
    pub(super) fn enqueue(&mut self, config: CoreConfig, touched: FieldMask) {
        self.seq.enqueue(config, touched);
    }

    /// Queue an absolute marked-market decision for the next full snapshot.
    pub(super) fn enqueue_fav_market(&mut self, market: String, on: bool) {
        self.seq.enqueue_fav_market(market, on);
    }

    /// Let the current writer compare its request with the new full snapshot.
    pub(super) fn observe_update(&mut self) {
        self.seq.observe_update();
        if let Some(pending) = &mut self.automation {
            pending.updated = true;
        }
    }

    /// Report queued edits stalled behind the compact settings channel.
    pub(super) fn note_gated(&mut self, server_id: u64) {
        self.seq.note_gated(&core_label(server_id));
    }

    /// Observe automation first, then let a later feed turn drive ordinary writes.
    pub(super) fn drive(
        &mut self,
        client: &MoonClient,
        server_id: u64,
        events: &mut Vec<CoreConfigEditEvent>,
    ) {
        if self.automation_pending() {
            self.drive_automation(client);
            // Re-enter through the compact-idle gate before starting a queued ordinary edit.
            return;
        }
        self.seq.drive(client, &core_label(server_id), events);
    }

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
        // The LENGTH beside the text, and the text cut: one of these fields is an AI prompt that
        // would flood the file, while what is being looked for is a short list — and a length that
        // grew between two lines names the field even when its value was cut.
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
            "core={} settings text: {}",
            crate::feed::core_label(server_id),
            match shot.is_empty() {
                true => "(every text field is empty)".to_string(),
                false => shot.join(" | "),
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
        let markets = crate::feed::fav_markets_list(&config.fav_markets);
        crate::settings_diag::line(&format!(
            "core={} fav_markets len={} count={} raw=\"{}\"",
            crate::feed::core_label(server_id),
            config.fav_markets.len(),
            markets.len(),
            config.fav_markets,
        ));
        self.fav_logged = Some(config.fav_markets.clone());
    }
}
