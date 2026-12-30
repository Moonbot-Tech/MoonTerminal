//! Private dictionaries never enter an update. Enumerate configuration fields so
//! adding a new credential requires an explicit privacy decision.
use crate::{
    Backend,
    backend::core_cmds::{CmdArgs, CmdRequest, SessionLogin},
};
use moon_core::{
    config::{
        AppConfig, CoreGroup, GroupConfig, ManualStratState, ServerConfig, StratSlot,
        TelegramConfig, presets::PresetName, telegram_access::TelegramChatAccess,
    },
    problem_report::clean::KnownValues,
    session::store::ExchangeKey,
};
use moon_remote::setup::FirstAccess;

/// Compare the relatively small settings snapshot and feed counters before copying the
/// strategy and order catalogues. UI settings signatures omit credential-only edits.
pub(super) struct Vocabulary {
    values: KnownValues,
    keys: Vec<FirstAccess>,
    revisions: Vec<(u64, u64, u64)>,
}

impl Vocabulary {
    /// Compare parsed keys without serializing them on the foreground thread.
    pub(super) fn refresh(&mut self, b: &Backend) -> Option<(KnownValues, Vec<FirstAccess>)> {
        let next = vocabulary(b);
        let same_keys = self.keys.len() == next.keys.len()
            && self.keys.iter().zip(&next.keys).all(|pair| {
                matches!(
                    pair,
                    (FirstAccess::Key { key: a, .. }, FirstAccess::Key { key: b, .. }) if a == b
                )
            });
        if self.values == next.values && self.revisions == next.revisions && same_keys {
            return None;
        }
        *self = next;
        let mut values = self.values.clone();
        catalogue(b, &mut values);
        Some((values, self.keys.clone()))
    }
}

/// Copy the private strings while their owning settings and sessions are still current.
pub(super) fn collect(b: &Backend) -> (KnownValues, Vec<FirstAccess>) {
    let Vocabulary {
        mut values, keys, ..
    } = vocabulary(b);
    catalogue(b, &mut values);
    (values, keys)
}

/// Clone the large per-core lists only for a new vocabulary.
fn catalogue(b: &Backend, out: &mut KnownValues) {
    let store = b.session.store();
    for s in &b.config.servers {
        let Some(data) = store.core(s.id) else {
            continue;
        };
        for strategy in &data.strategies {
            out.strategies
                .push((s.uid, strategy.id, strategy.name.clone()));
            out.strategy_kinds.push(strategy.kind.clone());
        }
        for order in &data.orders {
            if order.strat_id != 0 && !order.strat_name.is_empty() {
                out.strategies
                    .push((s.uid, order.strat_id, order.strat_name.clone()));
            }
            out.coins.extend([order.coin.clone(), order.quote.clone()]);
            out.strategy_kinds.push(order.strat.clone());
        }
    }
}

/// Per-core counters change independently of the settings editor.
pub(super) fn vocabulary(b: &Backend) -> Vocabulary {
    let mut revisions = Vec::new();
    let mut out = KnownValues::default();
    let mut keys = Vec::new();
    settings(&b.config, &mut out);
    let configured = out.cores.len();
    if let Some(preview) = &b.preview {
        settings(preview, &mut out);
        out.historical_cores = out.cores.split_off(configured);
    }
    for preset in &b.presets.users {
        if let PresetName::Text(name) = &preset.name {
            out.own_presets.push(name.clone());
        }
    }
    // A provisional preset can survive a restart without ever entering the catalogue.
    for item in b.presets.drafts.iter() {
        if let PresetName::Text(original) = &item.preset().name {
            if !item.name.is_empty() {
                out.own_presets.push(item.name.clone());
            }
            if original != &item.name && !original.is_empty() {
                out.own_presets.push(original.clone());
            }
        }
        out.panel_labels.extend(
            item.record
                .draft
                .view()
                .blocks
                .entries
                .values()
                .filter_map(|entry| entry.label.clone()),
        );
    }
    out.workspaces.extend(b.layout.groups.keys().cloned());
    out.workspaces.extend(b.presets.groups.keys().cloned());
    // Both inherited and local labels can occur in the same window and in quoted text.
    let workspaces = std::iter::once(&b.presets.live_auto).chain(
        b.presets
            .groups
            .values()
            .flat_map(|group| [&group.live_manual, &group.live_auto]),
    );
    for workspace in workspaces {
        out.panel_labels.extend(
            workspace
                .blocks
                .entries
                .values()
                .filter_map(|entry| entry.label.clone()),
        );
    }
    out.panel_labels.extend(
        b.chart_specs
            .iter()
            .filter_map(|tab| tab.custom_label.clone()),
    );
    out.panel_labels.extend(
        moon_core::config::ChartTabKind::ALL
            .into_iter()
            .flat_map(|kind| &b.layout.auto_figures_for(kind).rows)
            .filter(|row| !row.name.is_empty())
            .map(|row| row.name.clone()),
    );
    for (host, name) in &b.layout.core_server_names {
        out.servers.push(name.clone());
        out.hosts.push(host.clone());
    }
    for (host, SessionLogin { target, first, pin }) in &b.core_cmds.logins {
        out.hosts.extend([host.clone(), target.clone()]);
        out.secrets.push(pin.clone());
        match first {
            FirstAccess::Password { user, password } => {
                out.logins.push(user.clone());
                out.secrets.push(password.to_string());
            }
            FirstAccess::Key {
                user,
                key,
                sudo_password,
            } => {
                out.logins.push(user.clone());
                out.logins.push(key.comment().to_string());
                keys.push(first.clone());
                out.secrets
                    .extend(sudo_password.iter().map(|s| s.to_string()));
            }
        }
    }
    let store = b.session.store();
    for s in &b.config.servers {
        if let Some(account) = b.session.account_identity(s.id) {
            out.secrets.extend(account.account_id);
            out.secrets
                .extend(account.binance_uid.map(|id| id.to_string()));
            out.secrets.extend(account.address);
        }
        let Some(data) = store.core(s.id) else {
            continue;
        };
        if let ExchangeKey::Set(key) = data.exchange_key() {
            out.secrets.push(key.expose().into());
        }
        if let Some(endpoint) = &data.endpoint {
            out.hosts.push(endpoint.address.to_string());
        }
        revisions.push((s.id, data.strategies_rev, data.orders_table_rev));
    }
    for moon_remote::hosts::Host {
        addr,
        fingerprint,
        admin,
        key_login,
    } in b.core_cmds.hosts.all()
    {
        out.hosts.push(addr.clone());
        if let Some((host, _)) = addr.rsplit_once(':') {
            out.hosts.push(host.to_owned());
        }
        out.secrets.push(fingerprint.clone());
        out.logins.extend(admin.iter().chain(key_login).cloned());
    }
    for facts in b.core_cmds.facts.values() {
        out.hosts.push(facts.target.clone());
        out.secrets
            .extend(facts.key.iter().map(|key| key.to_string()));
    }
    for (_, request) in &b.core_cmds.pending {
        if let CmdRequest::Run {
            args: CmdArgs::ApiKeys { key, secret },
            ..
        } = request
        {
            out.secrets.extend([key.to_string(), secret.to_string()]);
        }
    }
    Vocabulary {
        values: out,
        keys,
        revisions,
    }
}

/// Encode parsed keys on the worker. The original pasted container is not retained.
pub(super) fn include_keys(values: &mut KnownValues, keys: Vec<FirstAccess>) -> Option<()> {
    for login in keys {
        if let FirstAccess::Key { key, .. } = login {
            let encoded = key.to_openssh(Default::default()).ok()?;
            values.secrets.extend(encoded.lines().map(str::to_owned));
        }
    }
    Some(())
}

/// Settings may be staged in a preview, but a pasted credential from either copy is private.
fn settings(config: &AppConfig, out: &mut KnownValues) {
    // AppConfig keeps its UID issuer private to config. Destructure the public
    // credential and identity records below instead of widening that authority.
    let servers = &config.servers;
    let groups = &config.groups;
    let core_groups = &config.core_groups;
    let telegram = &config.telegram;
    for GroupConfig {
        name,
        active: _,
        icon: _,
        trade: _,
    } in groups
    {
        out.workspaces.push(name.clone());
    }
    for CoreGroup { name, cores: _ } in core_groups {
        out.groups.push(name.clone());
    }
    let TelegramConfig {
        token,
        authorized_chat_ids,
        owner_chat_id,
        chat_access,
        mini_app_enabled: _,
        bot: _,
    } = telegram;
    out.secrets.push(token.expose().into());
    out.secrets.extend(
        authorized_chat_ids
            .iter()
            .chain(owner_chat_id)
            .map(ToString::to_string),
    );
    for TelegramChatAccess {
        chat_id,
        name,
        core_uids: _,
    } in chat_access
    {
        out.secrets.push(chat_id.to_string());
        out.logins.push(name.clone());
    }
    for server in servers {
        let ServerConfig {
            id: _,
            uid,
            name,
            active: _,
            feed: _,
            key,
            replacement_key,
            endpoint_override,
            endpoint_to_station: _,
            group,
            market: _,
            color: _,
            synthetic: _,
            chart_bundle,
            default_alert_strategy: _,
            own_trade_config: _,
            strat_slots,
            manual_strategy,
            trade: _,
            transport: _,
            workspace_membership: _,
            total_mode: _,
        } = server;
        out.cores.push((*uid, name.clone()));
        out.groups.push(group.clone());
        out.workspaces.push(chart_bundle.clone());
        out.secrets.push(key.expose().into());
        if let Some(key) = replacement_key {
            out.secrets.push(key.expose().into());
        }
        out.hosts.push(endpoint_override.clone());
        if let Ok(Some(endpoint)) = moon_core::config::parse_endpoint_override(endpoint_override)
            && let Some(host) = endpoint.host
        {
            out.hosts.push(host.to_string());
        }
        if let Some(ManualStratState {
            on: _,
            strategy,
            id,
            mb_logic: _,
        }) = manual_strategy
        {
            out.strategies.push((*uid, *id, strategy.clone()));
        }
        for StratSlot { strategy, show: _ } in strat_slots.iter().flatten() {
            if !strategy.is_empty() {
                out.strategies.push((*uid, 0, strategy.clone()));
            }
        }
    }
}

/// Expand public market vocabulary on the worker, once per shared catalogue.
pub(super) fn complete(out: &mut KnownValues, source: &moon_core::market::MarketDataSource) {
    let mut seen = std::collections::HashSet::new();
    for (id, _) in &out.cores {
        if let Some(rev) = source.catalog_revision(*id)
            && seen.insert(rev)
            && let Some(coins) = source.tradable_coins(*id)
        {
            out.coins.extend(coins);
        }
    }
    for preset in crate::presets::builtin::BUILTINS.iter() {
        if let PresetName::Key(key) = &preset.name {
            for lang in moon_core::config::Language::ALL {
                out.shipped_presets
                    .push(rust_i18n::t!(key.as_str(), locale = lang.code()).to_string());
            }
        }
    }
    out.strategies.sort_unstable();
    out.strategies.dedup();
    out.strategy_kinds.sort_unstable();
    out.strategy_kinds.dedup();
}
