//! A sleeping foreground task services occasional native-window and log-tail requests.
#[cfg(any(windows, target_os = "macos"))]
use super::super::covers;
use super::super::{
    facts::{self, ChartAtPress, Visible},
    model::{NoPicture, Shot},
};
use crate::{Backend, shell::Shell, window::windowing};
use gpui::{AnyWindowHandle, App, Entity};
use moon_core::problem_report::input::{self, Screen, SystemFacts};
use moon_ui::Root;
use std::{
    future::poll_fn,
    sync::{Arc, Mutex, mpsc},
    task::{Poll, Waker},
};

/// All native guards remain on their owning thread.
pub(super) struct Local {
    pub backend: Entity<Backend>,
    #[cfg(any(windows, target_os = "macos"))]
    pub armed: Option<covers::Armed>,
}
type Request = Box<dyn FnOnce(&mut Local, &mut App) + Send>;

/// One producer per draft. Registering the waker and checking the queue are atomic.
pub(super) struct Ui {
    pub history: super::history::Reader,
    send: Option<mpsc::Sender<Request>>,
    wake: Arc<Mutex<Option<Waker>>>,
}

impl Ui {
    /// Wake only for an actual request, even when a draft stays open for hours.
    pub fn new(backend: Entity<Backend>, seed: super::history::Capture, cx: &mut App) -> Self {
        let (send, recv) = mpsc::channel::<Request>();
        let wake = Arc::new(Mutex::new(None));
        let shared = wake.clone();
        let history = super::history::attach(&backend, seed, cx);
        cx.spawn(async move |cx| {
            let mut local = Local {
                backend,
                #[cfg(any(windows, target_os = "macos"))]
                armed: None,
            };
            while let Some(request) = poll_fn(|task| {
                let Ok(mut slot) = shared.lock() else {
                    return Poll::Ready(None);
                };
                match recv.try_recv() {
                    Ok(request) => Poll::Ready(Some(request)),
                    Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
                    Err(mpsc::TryRecvError::Empty) => {
                        *slot = Some(task.waker().clone());
                        Poll::Pending
                    }
                }
            })
            .await
            {
                cx.update(|app| request(&mut local, app));
            }
        })
        .detach();
        Self {
            history,
            send: Some(send),
            wake,
        }
    }

    /// Take the waker before invoking it to permit immediate rescheduling.
    fn notify(&self) {
        let next = self.wake.lock().ok().and_then(|mut slot| slot.take());
        if let Some(waker) = next {
            waker.wake();
        }
    }

    /// A vanished client drops its reply channel, unblocking the worker.
    pub fn post(&self, request: impl FnOnce(&mut Local, &mut App) + Send + 'static) {
        if let Some(sender) = &self.send {
            let _ = sender.send(Box::new(request));
            self.notify();
        }
    }

    /// Wait on the worker only. Never hold the backend across this call.
    pub fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Local, &mut App) -> T + Send + 'static,
    ) -> Option<T> {
        let (send, recv) = mpsc::channel();
        self.post(move |local, cx| {
            let _ = send.send(f(local, cx));
        });
        recv.recv().ok()
    }
}

impl Drop for Ui {
    /// Close before waking so the foreground can release its last guard.
    fn drop(&mut self) {
        self.send.take();
        self.notify();
    }
}

/// Resolve the real shared backend after the initiating entity's lease has ended.
pub(super) fn host(cx: &App) -> Option<(Entity<Backend>, Option<u32>)> {
    cx.windows().into_iter().find_map(|h| {
        let root = h.downcast::<Root>()?.read(cx).ok()?;
        let shell = root.view().clone().downcast::<Shell>().ok()?;
        Some(shell.read(cx).report_host())
    })
}

/// Before a retake even the set of windows must be read afresh.
pub(super) struct Candidate {
    pub handle: AnyWindowHandle,
    #[cfg(any(windows, target_os = "macos", test))]
    pub identity: Identity,
    pub shot: Shot,
    pub title: String,
    /// Only the editor uses this name, never the strip or the report facts.
    pub group: Option<String>,
    pub strip: super::super::picture::Strip,
    pub chart: Option<ChartAtPress>,
    pub refusal: Option<NoPicture>,
}

type ChartTarget = ((u64, String), Option<usize>);

/// A menu identifies a second subject independently of the active chart in the same window.
#[derive(Clone, PartialEq, Eq)]
struct PressedPane {
    target: ChartTarget,
    pane: Option<gpui::EntityId>,
    venue: Option<moon_core::feed::ExchangeId>,
}

/// Keep the canonical market and venue discriminator even when their display names coincide.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Identity {
    chart: Option<ChartTarget>,
    pressed: Option<PressedPane>,
    trade: Option<(u64, i64)>,
    venue: Option<moon_core::feed::ExchangeId>,
}

impl Identity {
    /// Always read the active target independently. Resolve the menu's market against
    /// visible live panes, never by echoing the menu through report_target.
    fn read(b: &Backend, id: gpui::WindowId, pressed: Option<ChartTarget>, cx: &App) -> Self {
        let mut pane = None;
        let trade = b
            .trade_windows
            .iter()
            .find(|(_, w)| w.window_id() == id)
            .map(|(key, _)| *key);
        let chart =
            if let Some((group, _)) = b.group_windows.iter().find(|(_, w)| w.window_id() == id) {
                b.preset_charts
                    .get(group)
                    // Overview has no default core, but its displayed panes own order lines.
                    .filter(|_| pressed.is_some() || !b.is_auto_overview_scope(group))
                    .and_then(|hosts| {
                        if let Some((market, copy)) = &pressed {
                            pane = hosts.visible_panes().find_map(|p| {
                                let id = p.pane.entity_id();
                                (hosts.report_copy(id) == *copy
                                    && p.pane.upgrade()?.read(cx).active_target().as_ref()
                                        == Some(market))
                                .then_some(id)
                            });
                        }
                        hosts.report_target(b, id, cx)
                    })
            } else if let Some((group, w)) = b
                .detached_chart_windows
                .iter()
                .find(|(_, w)| w.window_id() == id)
                && (pressed.is_some() || !b.is_auto_overview_scope(group))
            {
                w.read(cx)
                    .ok()
                    .and_then(|root| {
                        let view = root
                            .view()
                            .clone()
                            .downcast::<crate::chart_tabs::DetachedChartHost>()
                            .ok()?;
                        let host = view.read(cx);
                        if let Some((market, _)) = &pressed {
                            pane = host.report_pane(market, cx);
                        }
                        host.report_market(cx)
                    })
                    .map(|market| (market, None))
            } else {
                None
            };
        let core = trade
            .map(|(uid, _)| uid)
            .or_else(|| chart.as_ref().map(|((uid, _), _)| *uid));
        let venue = core.and_then(|uid| b.session.core_venues().get(&uid).map(|v| v.id));
        let pressed = pressed.map(|target @ ((uid, _), _)| PressedPane {
            venue: b.session.core_venues().get(&uid).map(|v| v.id),
            target,
            pane,
        });
        Self {
            chart,
            pressed,
            trade,
            venue,
        }
    }

    /// The line's market supplies the file and strip, even when the active chart differs.
    fn subject(&self) -> Option<ChartTarget> {
        self.pressed
            .as_ref()
            .map(|p| &p.target)
            .or(self.chart.as_ref())
            .cloned()
    }

    /// The second read must match both the active chart and the pane that supplied the line.
    #[cfg(any(windows, target_os = "macos", test))]
    pub fn verify_live(&self, b: &Backend, id: gpui::WindowId, cx: &App) -> Result<(), NoPicture> {
        let target = self.pressed.as_ref().map(|p| p.target.clone());
        self.verify(&Self::read(b, id, target, cx))
    }

    /// A stamped frame is insufficient proof when its subject changed after inventory.
    #[cfg(any(windows, target_os = "macos", test))]
    fn verify(&self, live: &Self) -> Result<(), NoPicture> {
        if self == live && self.pressed.as_ref().is_none_or(|p| p.pane.is_some()) {
            Ok(())
        } else {
            Err(NoPicture::Stale)
        }
    }
}

/// Retakes use the selection visible now, independent of the original menu.
pub(super) fn inventory(
    backend: &Entity<Backend>,
    front: Option<AnyWindowHandle>,
    cx: &mut App,
) -> (Vec<Candidate>, Visible) {
    inventory_at(backend, front, None, cx)
}

/// Windows may supply no native title. Only the owning registry can name a client reliably.
fn offer_title(kind: &input::Window, native: String) -> Option<String> {
    use input::Window::*;
    use rust_i18n::t;
    let label = match kind {
        Main { .. } => t!("problem_report.main_window"),
        Analytics => t!("toolbar.analytics"),
        Strategies => t!("toolbar.strategies"),
        Report => t!("dock.tab.report"),
        Assets => t!("dock.tab.assets"),
        ProfitMonitor => t!("toolbar.profit_monitor"),
        Screener => t!("toolbar.screener"),
        Chart | Deal { .. } | Trade if !matches!(native.trim(), "" | "-" | "–" | "—") => {
            return Some(native);
        }
        Chart => t!("detects.cfg.chart"),
        Deal { .. } | Trade => t!("chart_labels.group.trade"),
        Orders { .. } => t!("dock.tab.orders"),
        Panel => t!("dock.tab.generic"),
        Other => return None,
    };
    Some(label.to_string())
}

/// Inspect only registered surfaces, without activating them or borrowing another window's press.
pub(super) fn inventory_at(
    backend: &Entity<Backend>,
    front: Option<AnyWindowHandle>,
    origin: Option<&input::Origin>,
    cx: &mut App,
) -> (Vec<Candidate>, Visible) {
    inventory_with(backend, front, origin, cx, windowing::minimized_state)
}

/// The test platform has no native minimization handle. Keep the registry and eligibility
/// decisions on the same path for both real windows and the headless inventory.
pub(super) fn inventory_with(
    backend: &Entity<Backend>,
    front: Option<AnyWindowHandle>,
    origin: Option<&input::Origin>,
    cx: &mut App,
    minimized: impl Fn(&gpui::Window) -> Option<bool>,
) -> (Vec<Candidate>, Visible) {
    let mut system = SystemFacts::default();
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    let mut visible = Vec::new();
    let mut windows = cx.windows();
    windows.sort_by_key(|w| Some(*w) != front);
    let mut scales = std::collections::HashMap::new();
    let mut main = None;
    let mut picked = None;
    let mut target = None;
    let mut chart_copy = None;
    for handle in windows {
        let Some(eligible) = super::adapter::eligibility(backend.read(cx), handle) else {
            continue;
        };
        let (native, geometry) = handle
            .update(cx, |_, window, cx| {
                let readable = minimized(window) != Some(true)
                    && windowing::most_covered_display_id(window.bounds(), cx).is_some();
                let geometry = readable.then(|| {
                    (
                        window.display(cx).map(|d| d.id()),
                        native_scale(window.scale_factor(), window.content_zoom()),
                    )
                });
                (window.window_title(), geometry)
            })
            .unwrap_or_default();
        let b = backend.read(cx);
        let id = handle.window_id();
        let kind = facts::window_source(b, id);
        let Some(mut title) = offer_title(&kind, native) else {
            continue;
        };
        let group = if let Some(((group, name), _)) = b
            .detached_panel_windows
            .iter()
            .find(|(_, w)| w.window_id() == id)
        {
            title = crate::persistence::panel_meta::panel_title(name).to_string();
            Some(group.clone())
        } else {
            b.group_windows
                .iter()
                .find(|(_, w)| w.window_id() == id)
                .map(|(group, _)| group.clone())
                .or_else(|| {
                    b.detached_chart_windows
                        .iter()
                        .find(|(_, w)| w.window_id() == id)
                        .map(|(group, _)| group.clone())
                })
        };
        let theme = b.preview.as_ref().unwrap_or(&b.config).ui_theme_mode;
        let labels = super::super::picture::Labels::new(&rust_i18n::locale());
        // List a named refusal without attributing a chart, a core or a monitor to its pixels.
        let Some((display, scale)) = geometry else {
            candidates.push(Candidate {
                handle,
                #[cfg(any(windows, target_os = "macos", test))]
                identity: Identity::default(),
                shot: Shot(id.as_u64()),
                title,
                group,
                strip: super::super::picture::Strip {
                    core: None,
                    exchange: None,
                    theme,
                    labels,
                    taken_ms: 0,
                },
                chart: None,
                refusal: Some(NoPicture::NotReadable),
            });
            continue;
        };
        visible.push(handle.window_id());
        if let (Some(id), Some(scale)) = (display, scale) {
            scales.insert(id, scale);
        }
        let pressed = match origin {
            Some(input::Origin::OrderRow { order, .. }) if Some(handle) == front => {
                order.chart_market.as_ref().map(|market| {
                    let copy = match order.copy {
                        Some(input::PanelCopy::Chart(n)) => Some(n),
                        _ => None,
                    };
                    ((order.uid, market.clone()), copy)
                })
            }
            _ => None,
        };
        let identity = Identity::read(b, id, pressed, cx);
        let own = identity.trade.map(|(uid, _)| uid);
        let chart = identity
            .subject()
            .and_then(|(market, copy)| facts::chart(b, market, copy));
        let public =
            if let Some((group, _)) = b.group_windows.iter().find(|(_, w)| w.window_id() == id) {
                if main.is_none() {
                    main = display;
                }
                if Some(handle) == front {
                    picked = b.scoped_trade_core(group);
                }
                kind
            } else if let Some((group, _)) = b
                .detached_chart_windows
                .iter()
                .find(|(_, w)| w.window_id() == id)
            {
                if !b.is_auto_overview_scope(group) && Some(handle) == front {
                    picked = b.scoped_trade_core(group);
                }
                kind
            } else if let Some((_, w)) = b.trade_windows.iter().find(|(_, w)| w.window_id() == id) {
                w.read(cx)
                    .ok()
                    .and_then(|root| {
                        root.view()
                            .clone()
                            .downcast::<crate::trade_window::TradeWindowView>()
                            .ok()
                    })
                    .map_or(kind, |view| input::Window::Deal {
                        coin: view.read(cx).report_coin(),
                    })
            } else {
                kind
            };
        system.windows.push(public);
        let shown = picture_core(own, chart.as_ref());
        if Some(handle) == front {
            target = chart.as_ref().map(|c| c.core);
            chart_copy = chart.as_ref().and_then(|c| c.copy);
        }
        seen.extend(shown);
        let refusal = eligible.err();
        candidates.push(Candidate {
            handle,
            #[cfg(any(windows, target_os = "macos", test))]
            identity,
            title,
            group,
            strip: super::super::picture::Strip {
                core: shown,
                exchange: shown.and_then(|id| facts::exchange(b, id)),
                theme,
                labels,
                taken_ms: 0,
            },
            shot: Shot(id.as_u64()),
            chart,
            refusal,
        });
    }
    if facts::several_groups(backend.read(cx), &visible) {
        for candidate in &mut candidates {
            if let Some(chart) = &mut candidate.chart {
                chart.in_press_window = Some(Some(candidate.handle) == front);
            }
        }
    }
    for display in cx.displays() {
        let scale = scales.get(&display.id()).copied();
        let pixels = scale.map(|scale| {
            let size = display.bounds().size.to_device_pixels(scale);
            (size.width.0 as u32, size.height.0 as u32)
        });
        system.screens.push(Screen {
            pixels,
            scale,
            main: main.map(|id| id == display.id()),
        });
    }
    (
        candidates,
        Visible {
            windows: visible,
            seen,
            picked,
            front: target,
            chart_copy,
            system,
        },
    )
}

/// Only evidence inside this window may identify its caption, including on retake.
pub(super) fn picture_core(own: Option<u64>, chart: Option<&ChartAtPress>) -> Option<u64> {
    own.or_else(|| chart.map(|c| c.core))
}

/// A content zoom changes glyph size, never the monitor's backing scale.
pub(super) fn native_scale(combined: f32, zoom: f32) -> Option<f32> {
    let scale = combined / zoom;
    (scale.is_finite() && scale > 0.).then_some(scale)
}

#[cfg(test)]
mod tests;
