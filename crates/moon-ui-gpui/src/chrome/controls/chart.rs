//! A strip already owns its chart. Other rows borrow the group's selected tab.
//! Only a mounted face may acquire a popup or an input, so measuring a row stays side-effect free.

use gpui::{App, Entity, EntityId, IntoElement as _, ParentElement as _, Styled as _, div, px};
use moon_core::{
    config::{
        ChartBucket,
        presets::sections::bars::{BarId, controls},
    },
    session::CoreId,
};
use moon_ui::MoonPalette;

use super::{ControlHost, Drawn, PopupAnchor, RowControls};
use crate::{
    Backend,
    chart_tabs::active::Strip,
    chart_tabs::placed::{
        Face, FaceFacts, FigForm, Owner, Trigger, fig_tools_width, timeframes_width,
    },
    chrome::lite::LiteControl,
    design,
    shell::Shell,
};

/// A replacement controller or a different market invalidates cached callbacks even when the
/// two faces look identical. No target is itself a stable, disabled presentation.
#[derive(PartialEq)]
pub(crate) struct Facts {
    target: Option<Destination>,
    face: FaceFacts,
}

/// Preserve the owner and stack as well as an optional market identity for a pane action.
#[derive(PartialEq)]
struct Destination {
    owner: EntityId,
    tab: (u32, ChartBucket),
    pane: Option<(EntityId, (CoreId, String))>,
}

/// A visiting face may be painted during the shell's own render. Read only the independent
/// chart owner. The native strip renders uncached and can already hold that lease.
pub(super) fn facts(
    row: &RowControls,
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Facts> {
    if *host.row == BarId::Chart {
        return None;
    }
    let b = backend.read(cx);
    let Some(target) = row.target(host, b, cx) else {
        return Some(Facts {
            target: None,
            face: FaceFacts::read(control, None, b, cx)?,
        });
    };
    Some(Facts {
        target: Some(Destination {
            owner: target.strip.id(),
            tab: target.tab,
            pane: target.pane.map(|p| (p.pane.entity_id(), p.market)),
        }),
        face: FaceFacts::read(control, Some(&target.strip), b, cx)?,
    })
}

/// Keep an unaddressable control in its slot. A replacement with the same strip name cannot
/// inherit a pending menu selection because the trigger holds the original weak owner.
pub(super) fn draw(
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    _shell: Option<&Entity<Shell>>,
    palette: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    let owner = host
        .tab
        .as_ref()
        .map(|target| match &target.strip {
            Strip::Docked(view) => Owner::Docked(view.downgrade(), target.tab.clone()),
            Strip::Detached(view) => Owner::Detached(view.downgrade(), target.tab.clone()),
        })
        .unwrap_or_else(|| Owner::Unavailable(backend.downgrade()));
    host.chart_face(control, owner, None, palette, cx)
}

impl ControlHost<'_> {
    /// Share the same geometry, controls and callbacks with a native strip. The strip can supply
    /// itself directly even for an empty Main tab, a preview, or a detached single-stack window.
    pub(crate) fn chart_face(
        &self,
        control: &str,
        owner: Owner,
        native: Option<FigForm>,
        palette: MoonPalette,
        cx: &App,
    ) -> Option<Drawn> {
        let anchor = PopupAnchor::for_row(self.key(), native.is_some(), control);
        let build = |face| {
            Trigger {
                owner: owner.clone(),
                target_window: self.window,
                foreign: self.tab.as_ref().map(|target| target.host.clone()),
                anchor: anchor.clone(),
                primary_search: *self.row == BarId::Chart
                    && self.place == LiteControl::ChartCoinSearch.key(),
                face,
                palette,
            }
            .into_any_element()
        };
        let mut folded = Vec::new();
        let (width, face) = if control == controls::TIMEFRAMES {
            let width = native.map_or_else(|| timeframes_width(cx), |_| 0.);
            (width, Face::Timeframes)
        } else {
            let item = LiteControl::from_key(control)?;
            let width = match item {
                // The native strip has already budgeted these controls. It will
                // mount one intrinsic form and has no use for a second layout.
                _ if native.is_some() => 0.,
                LiteControl::ChartFigTools => {
                    let options = [FigForm::Picker, FigForm::Mark];
                    // The compact gear uses a text glyph. Its intrinsic advance need not
                    // fill the square allowed by the strip budget. Keep the allocated slot
                    // stable in all rows without changing the inherited strip's layout.
                    folded.extend(options.iter().map(|&form| {
                        let width = fig_tools_width(form, cx);
                        let child = div()
                            .flex_none()
                            .w(px(width))
                            .child(build(Face::Tools(form)))
                            .into_any_element();
                        (width, child)
                    }));
                    fig_tools_width(FigForm::Buttons, cx)
                }
                LiteControl::ChartCoinSearch => design::font_w(cx, 80.),
                LiteControl::ChartScale => {
                    58. * crate::controls::trigger_fit::design_scale(
                        cx,
                        moon_ui::MoonSize::Xs.into(),
                    )
                }
                LiteControl::ChartAllCores
                | LiteControl::ChartCandles
                | LiteControl::ChartGraphics
                | LiteControl::ChartHistory
                | LiteControl::ChartLabels
                | LiteControl::ChartAutoFigures
                | LiteControl::ChartVolumes
                | LiteControl::ChartLayout => design::micro_control_h_value(cx),
                _ => return None,
            };
            let face = if item == LiteControl::ChartFigTools {
                Face::Tools(native.unwrap_or(FigForm::Buttons))
            } else {
                Face::Control(item)
            };
            (width, face)
        };
        Some(Drawn {
            narrow_menu: None,
            width,
            body: build(face),
            folded,
            anchor,
        })
    }
}
