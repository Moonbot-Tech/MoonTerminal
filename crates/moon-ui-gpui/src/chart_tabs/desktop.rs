//! Handoff between ordinary chart windows, retained stacks and a preset-owned chart block.

use gpui::{App, Context, DisplayId, Entity, WeakEntity};
use moon_core::config::{
    ChartBucket,
    presets::{
        PresetMode,
        sections::windows::session::{ChartOrigin, OpenWindow, WindowSession},
    },
};
use moon_core::session::CoreId;

use super::{AddChartStack, ChartTabs, coin_search, windows::FIRST_DETACH_GEOM};
use crate::{Backend, shell::presets::windows, window::windowing};

/// The close callback must still be able to identify a borrowed stack after its strip moves.
pub(crate) struct Detached {
    pub address: ChartOrigin,
    pub panel: WeakEntity<AddChartStack>,
    /// A button may render while the stack is already being updated.
    pub(super) panes: Vec<super::active::ActiveChart>,
}

impl Detached {
    /// Capture the origin at registration. Looking up the current Main would lose copied strips.
    pub(super) fn new(
        num: u32,
        bucket: &ChartBucket,
        panel: &Entity<AddChartStack>,
        cx: &App,
    ) -> Self {
        Self {
            address: ChartOrigin {
                host: panel.read(cx).origin_host.clone(),
                num,
                bucket: bucket.clone(),
            },
            panel: panel.downgrade(),
            panes: panel.read(cx).visible_panes(cx),
        }
    }

    /// An Add has no durable membership. A transfer within a session keeps its actual markets.
    pub(crate) fn coins(&self, cx: &App) -> Vec<(CoreId, String)> {
        self.panel
            .upgrade()
            .map(|p| p.read(cx).coins(cx))
            .unwrap_or_default()
    }

    /// Stop the former native scene while leaving its live stack with the original lender.
    pub(crate) fn suspend(&self, cx: &mut App) {
        if let Some(panel) = self.panel.upgrade() {
            panel.update(cx, |p, c| {
                p.set_scene_visible(false, c);
                p.set_orderbook_suspended(true, c);
            });
        }
    }
}

/// Short-lived bridge between two GPUI updates. A Custom tab instead rehydrates its own file.
pub(crate) struct Seed {
    pub num: u32,
    pub bucket: ChartBucket,
    pub coins: Vec<(CoreId, String)>,
}

/// Only the chart moved from this lender mirrors the set. Other tabs in the same
/// secondary dock remain independent, including Custom sets added after the move.
fn source<'a>(
    image: &'a WindowSession,
    item: &OpenWindow,
    host: &str,
    num: u32,
) -> Option<&'a ChartOrigin> {
    let address = image.origins.get(&item.window.id)?.chart.as_ref()?;
    (address.num == num
        && address.host != host
        && item
            .window
            .dock
            .panel_names()
            .iter()
            .any(|name| name == host))
    .then_some(address)
}

/// A parked copy already forwarded its membership to the original live set. Lending
/// this extra stack to Main would show the same set twice and block a later reopen.
pub(super) fn parked_copy(b: &Backend, group: &str, host: &str, num: u32) -> bool {
    [PresetMode::Manual, PresetMode::Auto]
        .into_iter()
        .filter_map(|mode| windows::session(&b.presets, group, mode))
        .any(|image| {
            image.remembered.values().flatten().any(|item| {
                source(image, item, host, num).is_some_and(|origin| {
                    b.chart_specs.iter().any(|s| {
                        s.matches(group, &origin.host, num, &origin.bucket)
                            && s.custom_coins.is_some()
                    })
                })
            })
        })
}

/// A managed Custom block paints a separate stack. Publish its edits to the exact
/// suspended lender before either a native close or a switch can discard the block.
pub(super) fn mirror_set(
    backend: &Entity<Backend>,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
    cx: &mut App,
) {
    let b = backend.read(cx);
    let Some(image) = windows::session(&b.presets, group, b.workspace_mode(group).into()) else {
        return;
    };
    let Some(origin) = image
        .open
        .iter()
        .find_map(|item| source(image, item, host, num))
        .cloned()
    else {
        return;
    };
    let Some(spec) = b
        .chart_specs
        .iter()
        .find(|s| s.matches(group, host, num, bucket))
    else {
        return;
    };
    let Some(coins) = spec.custom_coins.clone() else {
        return;
    };
    let label = spec.custom_label.clone();
    let anchor = spec.compare_anchor.clone();
    let broom = spec.compare_orderbook_only;
    let lender = b
        .preset_charts
        .get(group)
        .and_then(|h| h.tracked_set(&origin.host, num, &origin.bucket));
    backend.update(cx, |b, _| {
        crate::persistence::chart_persist::upsert(
            &mut b.chart_specs,
            group,
            &origin.host,
            num,
            &origin.bucket,
            |s| {
                s.custom_coins = Some(coins.clone());
                s.custom_label = label;
                s.compare_anchor.clone_from(&anchor);
                s.compare_orderbook_only = broom;
            },
        );
        b.chart_specs_dirty = true;
    });
    if let Some(lender) = lender
        && !lender.read(cx).symbolic
    {
        lender.update(cx, |s, c| {
            if s.coins(c) != coins {
                s.close_all_panes(c);
                for (id, coin) in coins {
                    s.add_coin(id, &coin, coin_search::MANUAL_COIN_TTL_MS, c);
                }
                s.pin_all(c);
            }
            s.restore_compare(anchor, broom, c);
        });
    }
}

/// Reopening a remembered window takes the exact live tab back from its strip.
/// The same number can be a loan from another host or another core's bucket.
pub(crate) fn borrow_again(
    backend: &Entity<Backend>,
    group: &str,
    origin: &ChartOrigin,
    cx: &mut App,
) -> Option<Detached> {
    let hosts = backend.read(cx).preset_charts.get(group)?;
    let views = hosts
        .order
        .iter()
        .filter_map(|name| hosts.named(name))
        .collect::<Vec<_>>();
    for view in views {
        let tabs = view.read(cx);
        if let Some(pos) = tabs.detached_slot(&origin.host, origin.num, &origin.bucket, cx) {
            return Some(Detached::new(
                origin.num,
                &origin.bucket,
                &tabs.detached[pos].2,
                cx,
            ));
        }
        let candidate = [(false, &tabs.add), (true, &tabs.custom)]
            .into_iter()
            .find_map(|(custom, stacks)| {
                let pos = stacks.iter().position(|(num, bucket, stack)| {
                    *num == origin.num
                        && *bucket == origin.bucket
                        && stack.read(cx).origin_host == origin.host
                })?;
                let detached = Detached::new(origin.num, &origin.bucket, &stacks[pos].2, cx);
                Some((custom, pos, detached))
            });
        if let Some((custom, pos, detached)) = candidate {
            view.update(cx, |tabs, c| {
                tabs.lend_stack(custom, pos, true, c);
                tabs.publish_host(true, c);
                c.notify();
            });
            return Some(detached);
        }
    }
    None
}

/// Reconcile lenders before asking any surviving strip to restore its native windows.
pub(crate) fn resume(backend: &Entity<Backend>, group: &str, cx: &mut App) {
    let b = backend.read(cx);
    if b.quitting || windows::claimed(b, group) || !b.group_windows.contains_key(group) {
        return;
    }
    if cx.has_active_drag() {
        let group = group.to_owned();
        if backend.update(cx, |b, _| {
            b.preset_windows.waiting_charts.insert(group.clone())
        }) {
            windows::after_drag(backend, cx, move |backend, app| {
                backend.update(app, |b, _| b.preset_windows.waiting_charts.remove(&group));
                resume(backend, &group, app);
            });
        }
        return;
    }
    super::handover::handover(backend, group, Vec::new(), cx);
    let Some(hosts) = backend.read(cx).preset_charts.get(group) else {
        return;
    };
    let views = hosts
        .order
        .iter()
        .filter_map(|name| hosts.named(name))
        .collect::<Vec<_>>();
    for view in views {
        view.update(cx, |tabs, c| tabs.restore_detached(None, c));
    }
}

impl ChartTabs {
    /// Only the registered physical host counts, even when two strips share a numbered tab.
    pub(super) fn has_native_chart(
        &self,
        owner: &str,
        num: u32,
        bucket: &ChartBucket,
        cx: &App,
    ) -> bool {
        let b = self.backend.read(cx);
        b.detached_chart_windows.iter().any(|(group, w)| {
            group == &self.group
                && b.preset_windows
                    .charts
                    .get(&w.window_id())
                    .is_some_and(|held| {
                        held.address.host == owner
                            && held.address.num == num
                            && &held.address.bucket == bucket
                    })
        })
    }

    /// Move only after the backend has accepted this address and its portable geometry.
    pub(super) fn move_into_preset(
        &self,
        num: u32,
        bucket: &ChartBucket,
        panel: &Entity<AddChartStack>,
        display: Option<DisplayId>,
        cx: &mut Context<Self>,
    ) -> bool {
        let detached = Detached::new(num, bucket, panel, cx);
        let rect = self.spec_geom(cx, num, bucket).unwrap_or_else(|| {
            let display_uuid = windowing::display_identity(display, cx);
            let mut r = FIRST_DETACH_GEOM;
            r.display_uuid = display_uuid;
            if let Some(screen) = cx.displays().iter().find(|d| Some(d.id()) == display) {
                let origin = screen.visible_bounds().origin;
                r.x = r.x.saturating_add(f32::from(origin.x).round() as i32);
                r.y = r.y.saturating_add(f32::from(origin.y).round() as i32);
            }
            r
        });
        self.backend.update(cx, |b, c| {
            windows::detach_chart(b, &self.group, detached, rect, c)
        })
    }

    /// Apply a transient Add only to its new block after its saved settings have been installed.
    pub(super) fn seed_moved_chart(&self, cx: &mut Context<Self>) {
        if self.preview || self.backend.read(cx).preset_windows.seeds.is_empty() {
            return;
        }
        let key = (self.group.clone(), self.host.clone());
        let Some(seed) = self
            .backend
            .update(cx, |b, _| b.preset_windows.seeds.remove(&key))
        else {
            return;
        };
        if let Some(stack) = self.add_stack(seed.num, &seed.bucket) {
            stack.update(cx, |p, c| {
                for (core, market) in seed.coins {
                    p.add_coin(core, &market, coin_search::MANUAL_COIN_TTL_MS, c);
                }
            });
            self.publish_host(true, cx);
        }
    }
}
