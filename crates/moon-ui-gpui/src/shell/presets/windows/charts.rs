//! Convert native detached tabs to local chart blocks without sharing addresses between strips.

use gpui::{App, Context, WindowId};
use moon_core::config::{
    ChartBucket,
    layout::GeomRect,
    presets::{
        PresetMode, Sections, WindowsSection,
        ids::{self, BlockKind},
        sections::{
            blocks::{BlockEntry, BlockSettings, BlocksSection, ChartTab, CoinRef, CoreRef},
            chart_tabs::TabKind,
            windows::session::{ChartOrigin, NativeWindow, OpenWindow, WindowSession},
        },
    },
};
use uuid::Uuid;

use super::{effective, legacy, local, session};
use crate::{
    Backend,
    chart_tabs::{
        CUSTOM_NUM_BASE, blocks,
        desktop::{self, Detached, Seed},
    },
    persistence::chart_persist,
    window::{preset_window::geometry, windowing},
};

/// During startup the native chart files may still describe a previously parked desktop.
pub(crate) fn claimed(b: &Backend, group: &str) -> bool {
    session(&b.presets, group, b.workspace_mode(group).into())
        .is_some_and(|s| s.claim.is_some() && s.kept_windows.is_some())
}

/// Neither a saved Custom nor a binding on a retained strip can recreate an absent native host.
pub(crate) fn held_chart(
    b: &Backend,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
) -> bool {
    session(&b.presets, group, b.workspace_mode(group).into())
        .filter(|s| s.claim.is_some())
        .is_some_and(|s| {
            s.open
                .iter()
                .chain(s.kept_windows.iter().flatten())
                .filter_map(|item| s.origins.get(&item.window.id))
                .filter_map(|o| o.chart.as_ref())
                .any(|a| a.host == host && a.num == num && &a.bucket == bucket)
        })
}

/// Use the physical id for repeat captures. Numbers and buckets repeat across copied strips.
fn handle(b: &Backend, group: &str, address: &ChartOrigin) -> Option<WindowId> {
    b.detached_chart_windows.iter().find_map(|(g, w)| {
        let id = w.window_id();
        (g == group
            && b.preset_windows
                .charts
                .get(&id)
                .is_some_and(|d| d.address == *address))
        .then_some(id)
    })
}

/// A detached tab becomes one independent chart block. Preserve symbolic choices where present.
fn tab(b: &Backend, group: &str, origin: &ChartOrigin) -> ChartTab {
    let mut tab = blocks::chart(b, group, &origin.host)
        .and_then(|block| {
            blocks::numbered(block)
                .find(|(t, n)| *n == origin.num && blocks::bucket_for(t) == origin.bucket)
        })
        .map(|(tab, _)| tab.clone())
        .unwrap_or_else(|| ChartTab {
            id: "local".into(),
            kind: if origin.num >= CUSTOM_NUM_BASE {
                TabKind::Custom
            } else {
                TabKind::Add
            },
            set: None,
            coin: CoinRef::Stack,
            core: match &origin.bucket {
                ChartBucket::Core(id) => CoreRef::Uid(*id),
                _ => CoreRef::Active,
            },
            view: None,
            main_detects: None,
        });
    tab.set = Some(origin.num);
    tab
}

/// A stable portable instance must not compete with the original legacy strip for its settings.
fn name(b: &Backend, group: &str, id: Uuid) -> String {
    ids::issue(BlockKind::Chart, id.as_u128() as u64, &|n| {
        n == chart_persist::FIRST_HOST
            || b.preset_charts
                .get(group)
                .is_some_and(|h| h.by_name.contains_key(n))
            || b.chart_specs
                .iter()
                .any(|s| s.group == group && s.host == n)
    })
}

/// Keep the tab's selection in the new block, independent of the Main on its original strip.
fn entry(tab: ChartTab) -> BlockEntry {
    BlockEntry {
        settings: Some(BlockSettings::Chart(
            moon_core::config::presets::edit::windows::detached_chart(tab),
        )),
        ..Default::default()
    }
}

/// Stage a chart and its local return address as one image. A pending restore has no handle yet.
pub(super) fn capture(
    b: &Backend,
    group: &str,
    pending: bool,
    snapshot: &mut WindowSession,
    blocks: &mut BlocksSection,
    cx: &App,
) -> anyhow::Result<()> {
    let monitors = geometry::monitors(cx);
    for spec in b
        .chart_specs
        .iter()
        .filter(|s| s.group == group && s.num > 0)
    {
        let Some(rect) = spec.detached else { continue };
        let address = ChartOrigin {
            host: spec.host.clone(),
            num: spec.num,
            bucket: spec.bucket(),
        };
        let physical = handle(b, group, &address);
        if (!pending && physical.is_none())
            || b.chart_repin_request.iter().any(|(g, h, n, bucket)| {
                g == group && *h == address.host && *n == address.num && *bucket == address.bucket
            })
        {
            continue;
        }
        let id = legacy::identity(b, physical)?;
        let name = name(b, group, id);
        let relative = geometry::relative(rect, rect.display_uuid, &monitors)
            .ok_or_else(|| anyhow::anyhow!("no usable display for detached chart"))?;
        blocks
            .entries
            .insert(name.clone(), entry(tab(b, group, &address)));
        snapshot.origins.insert(
            id,
            NativeWindow {
                rect,
                chart: Some(address),
            },
        );
        snapshot.open.push(OpenWindow {
            window: legacy::panel(id, name, relative),
            slot: None,
        });
    }
    Ok(())
}

/// Materialize the local file record before the new strip constructs its bindings.
fn bind(
    b: &mut Backend,
    group: &str,
    name: &str,
    origin: &ChartOrigin,
    live: Option<&Detached>,
    cx: &App,
) {
    let Some((tab, num)) = blocks::chart(b, group, name).and_then(|block| {
        blocks::numbered(block).find(|(tab, num)| tab.kind != TabKind::Main && *num == origin.num)
    }) else {
        return;
    };
    let bucket = blocks::bucket_for(tab);
    let id = tab.id.clone();
    if tab.kind == TabKind::Add
        && let Some(live) = live
    {
        b.preset_windows.seeds.insert(
            (group.to_owned(), name.to_owned()),
            Seed {
                num,
                bucket: bucket.clone(),
                coins: live.coins(cx),
            },
        );
    }
    let old = b
        .chart_specs
        .iter()
        .find(|s| s.matches(group, &origin.host, origin.num, &origin.bucket))
        .cloned();
    chart_persist::upsert(&mut b.chart_specs, group, name, num, &bucket, |spec| {
        if let Some(old) = old {
            *spec = old;
            spec.host = name.to_owned();
            spec.core = None;
            spec.bucket = Some(bucket.clone());
        }
        spec.tab = id;
        spec.detached = None;
    });
    b.chart_specs_dirty = true;
}

/// A marked AUTO or an active managed desktop detaches into its local layer only.
pub(crate) fn detach_chart(
    b: &mut Backend,
    group: &str,
    chart: Detached,
    rect: GeomRect,
    cx: &mut Context<Backend>,
) -> bool {
    if !b.presets_writable {
        return false;
    }
    super::flush_moves(b, cx);
    let mode = b.workspace_mode(group).into();
    let mut set = effective(&b.presets, group, mode).unwrap_or_default();
    let main = super::bridge::wish(&b.presets, group, mode).unwrap_or_else(|| match mode {
        PresetMode::Manual => b
            .dock_states
            .get(group)
            .map(|state| super::topology::raw_pixels(&state.dock))
            .unwrap_or_default(),
        PresetMode::Auto => b
            .auto_dock_topology()
            .map(super::topology::named_pixels)
            .unwrap_or_default(),
    });
    if !set.can_add_panel(&main) {
        super::notice(
            b,
            group,
            Some(rust_i18n::t!("editor.limit").to_string()),
            cx,
        );
        return false;
    }
    let Ok(key) = legacy::identity(b, None) else {
        return false;
    };
    let Some(relative) = geometry::relative(rect, rect.display_uuid, &geometry::monitors(cx))
    else {
        return false;
    };
    let name = name(b, group, key);
    let child = legacy::panel(key, name.clone(), relative);
    let id = b.presets.active(group, mode);
    let entry = entry(tab(b, group, &chart.address));
    b.edit_block(group, &name, |e| *e = entry, cx);
    bind(b, group, &name, &chart.address, Some(&chart), cx);
    let image = local(&mut b.presets, group, mode).get_or_insert_with(WindowSession::default);
    image.origins.insert(
        key,
        NativeWindow {
            rect,
            chart: Some(chart.address),
        },
    );
    image.open.push(OpenWindow {
        window: child.clone(),
        slot: None,
    });
    set.windows.push(child);
    let group_state = b.presets.group_mut(group);
    let blocks = match mode {
        PresetMode::Manual => &group_state.live_manual.blocks,
        PresetMode::Auto => &group_state.live_auto.blocks,
    };
    let fields = Sections::from([
        ("blocks".into(), serde_json::json!(blocks)),
        ("windows".into(), serde_json::json!(set)),
    ]);
    b.presets.remember(group, &id, fields);
    b.preset_switch_pending = true;
    b.preset_windows.files_dirty = true;
    super::publish(b, group, cx);
    true
}

/// Clear the two native file markers and retire the callback before actually closing the host.
pub(super) fn park(
    b: &mut Backend,
    group: &str,
    prior: &WindowSession,
    target: Option<&WindowsSection>,
    cx: &mut Context<Backend>,
) {
    let mut close = Vec::new();
    for item in prior.kept_windows.iter().flatten() {
        let id = &item.window.id;
        let Some(origin) = prior.origins.get(id) else {
            continue;
        };
        let Some(address) = &origin.chart else {
            continue;
        };
        let native = handle(b, group, address);
        let chart = native.and_then(|id| b.preset_windows.charts.remove(&id));
        if let Some(id) = native {
            b.preset_windows.identities.get_mut().remove(&id);
            b.detached_chart_windows.retain(|(_, handle)| {
                if handle.window_id() == id {
                    close.push(*handle);
                    false
                } else {
                    true
                }
            });
        }
        if let Some(spec) = b
            .chart_specs
            .iter_mut()
            .find(|s| s.matches(group, &address.host, address.num, &address.bucket))
            && spec.detached.take().is_some()
        {
            b.chart_specs_dirty = true;
        }
        if let Some(w) = target.and_then(|set| set.get(*id))
            && let Some(name) = w
                .dock
                .panel_names()
                .into_iter()
                .find(|n| ids::kind_of(n) == Some(BlockKind::Chart))
        {
            bind(b, group, &name, address, chart.as_ref(), cx);
        }
        if let Some(chart) = chart {
            cx.defer(move |app| chart.suspend(app));
        }
    }
    if !close.is_empty() {
        cx.defer(move |app| windowing::close_all(close, app));
    }
}

/// A remembered window has no native file marker to drive a fresh detach. Return the original
/// stack to its lender's detached collection before the new strip constructs its bindings.
pub(crate) fn reopen(
    backend: &gpui::Entity<Backend>,
    owner: &super::Binding,
    item: &OpenWindow,
    cx: &mut App,
) {
    let b = backend.read(cx);
    let Some(address) = session(&b.presets, &owner.group, owner.mode)
        .and_then(|image| image.origins.get(&item.window.id))
        .and_then(|origin| origin.chart.clone())
    else {
        return;
    };
    let Some((name, bucket)) = item.window.dock.panel_names().into_iter().find_map(|name| {
        let block = blocks::chart(b, &owner.group, &name)?;
        let (tab, _) =
            blocks::numbered(block).find(|(t, n)| *n == address.num && t.kind != TabKind::Main)?;
        Some((name, blocks::bucket_for(tab)))
    }) else {
        return;
    };
    backend.update(cx, |b, _| {
        b.chart_repin_request.retain(|(group, host, n, bucket)| {
            group != &owner.group
                || host != &address.host
                || *n != address.num
                || *bucket != address.bucket
        });
    });
    let lender = desktop::borrow_again(backend, &owner.group, &address, cx);
    if address.num >= CUSTOM_NUM_BASE {
        // While this window was away its owner may have changed the set on the original strip.
        // Keep the child's own view and tab identity when refreshing the shared membership.
        backend.update(cx, |b, _| {
            let Some(source) = b
                .chart_specs
                .iter()
                .find(|s| s.matches(&owner.group, &address.host, address.num, &address.bucket))
                .filter(|s| s.custom_coins.is_some())
                .cloned()
            else {
                return;
            };
            chart_persist::upsert(
                &mut b.chart_specs,
                &owner.group,
                &name,
                address.num,
                &bucket,
                |s| {
                    s.custom_coins = source.custom_coins;
                    s.custom_label = source.custom_label;
                    s.compare_anchor = source.compare_anchor;
                    s.compare_orderbook_only = source.compare_orderbook_only;
                },
            );
            b.chart_specs_dirty = true;
        });
    } else if let Some(lender) = lender {
        let key = (owner.group.clone(), name);
        let seed = Seed {
            num: address.num,
            bucket,
            coins: lender.coins(cx),
        };
        backend.update(cx, |b, _| {
            b.preset_windows.seeds.insert(key, seed);
        });
    }
}

/// A chart created by detach owns a temporary, local strip. Never remove an editor window's
/// own durable settings or the original lender's spec when the user returns its chart.
pub(super) fn release(
    b: &mut Backend,
    host: &super::Live,
    address: &ChartOrigin,
    cx: &mut Context<Backend>,
) {
    let binding = &host.binding;
    let group = &binding.group;
    let id = &binding.claim.preset;
    let mode = binding.mode;
    let names = host.item.window.dock.panel_names();
    let [name] = names.as_slice() else { return };
    if name == &address.host || ids::kind_of(name) != Some(BlockKind::Chart) {
        return;
    }
    let defaults = b
        .presets
        .defaults(group, id, |p| super::super::factory(mode, p));
    if super::model::effective(&defaults, mode)
        .ok()
        .flatten()
        .is_some_and(|set| set.panel_names().any(|panel| &panel == name))
    {
        return;
    }
    b.edit_block(group, name, |entry| *entry = BlockEntry::default(), cx);
    let state = b.presets.group_mut(group);
    let live = match mode {
        PresetMode::Manual => &mut state.live_manual,
        PresetMode::Auto => &mut state.live_auto,
    };
    live.blocks.shown.retain(|key| key != name);
    let fields = Sections::from([("blocks".into(), serde_json::json!(&live.blocks))]);
    b.presets.remember(group, id, fields);
    b.chart_specs
        .retain(|s| s.group != *group || s.host != *name);
    b.chart_specs_dirty = true;
    b.preset_windows
        .seeds
        .remove(&(group.clone(), name.clone()));
}

/// Restore markers synchronously so a shutdown before the native open still restarts correctly.
pub(super) fn restore(b: &mut Backend, group: &str, chart: &ChartOrigin, rect: GeomRect) {
    chart_persist::upsert(
        &mut b.chart_specs,
        group,
        &chart.host,
        chart.num,
        &chart.bucket,
        |s| s.detached = Some(rect),
    );
    b.chart_specs_dirty = true;
}

/// Restore after the new strip order and journal have both been published.
pub(super) fn resume(group: &str, cx: &mut Context<Backend>) {
    let backend = cx.entity();
    let group = group.to_owned();
    cx.defer(move |app| desktop::resume(&backend, &group, app));
}
