//! Layout coverage for the room the manual-strategy buttons measure beside the update button
//! (#1191) and the header's right-hand readouts.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px};
use moon_core::config::UiThemeMode;
use moon_core::update::ReleaseVersion;

use super::{cluster, update_button_label};
use crate::chrome::terminal_chrome::strat_room_row;
use crate::design;
use crate::update::UpdateState;

/// Compact buttons have no text fallback when an embedded icon is missing.
#[test]
fn compact_update_icons_are_bundled() {
    use gpui::AssetSource;
    let source = include_str!("../update_button.rs");
    let paths = source
        .split('"')
        .filter(|s| s.starts_with("icons/") && s.ends_with(".svg"))
        .collect::<Vec<_>>();
    assert!(!paths.is_empty());
    for path in paths {
        assert!(
            matches!(moon_ui::MoonAssets.load(path), Ok(Some(_))),
            "{path}"
        );
    }
}

/// Synthetic offered version; any stable triple works.
const VERSION: ReleaseVersion = ReleaseVersion {
    major: 0,
    minor: 99,
    patch: 12,
};

/// Rigid width standing left of the measured stretch (brand, mode, core, balance) in the probe.
const LEFT_REST_W: f32 = 260.0;
/// Rigid width standing right of the update cluster (ticker, quiet, clock, window controls).
const RIGHT_REST_W: f32 = 320.0;

/// Every face the button can show, one per distinct label.
fn states() -> [UpdateState; 4] {
    [
        UpdateState::Available(VERSION),
        UpdateState::Installing(VERSION),
        UpdateState::Failed {
            version: VERSION,
            message: "synthetic".into(),
        },
        UpdateState::Opened(VERSION),
    ]
}

/// Font deltas the terminal ships: the default and the presentation mapping's.
fn font_deltas() -> [f32; 2] {
    [
        0.0,
        crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0)
            .light
            .scale
            .font_delta,
    ]
}

/// What the probe's strategy row asks for inside the measured stretch.
#[derive(Clone, Copy)]
enum Names {
    /// Exactly what the fit ladder may spend: the measured room less the gap before the spacer.
    FillRoom,
    /// Far wider than any header, as a row that ignored the room would be.
    Overflow,
}

/// One header-shaped row: rigid sections left, the real measured stretch holding the strategy
/// names and the drag spacer, the real update cluster, and rigid readouts right.
struct HeaderProbe {
    state: UpdateState,
    width: f32,
    names: Names,
    /// The stretch's width from the previous frame, as `Shell` keeps it for the header.
    room: Rc<Cell<Option<f32>>>,
}

impl Render for HeaderProbe {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let p = moon_ui::MoonPalette::active(cx);
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let names_w = match self.names {
            Names::FillRoom => (self.room.get().unwrap_or(0.0) - gap).max(0.0),
            Names::Overflow => 5000.0,
        };
        let label = update_button_label(&self.state).expect("visible state has a label");
        let room = self.room.clone();
        moon_ui::h_flex()
            .w(px(self.width))
            .h(design::header_height_px(cx))
            .gap(design::ui_px(cx, design::CHROME_GAP))
            .child(div().flex_none().w(px(LEFT_REST_W)).h_full())
            .child(strat_room_row(
                Some(
                    div()
                        .debug_selector(|| "probe-names".into())
                        .flex_none()
                        .w(px(names_w))
                        .h_full()
                        .into_any_element(),
                ),
                div().flex_1().min_w_0().h_full(),
                move |width, _, _| room.set(Some(width)),
                cx,
            ))
            .child(cluster(
                label,
                &self.state,
                String::new(),
                p,
                cx,
                self.width,
                |_, _, _| {},
            ))
            .child(
                div()
                    .debug_selector(|| "probe-right".into())
                    .flex_none()
                    .w(px(RIGHT_REST_W))
                    .h_full(),
            )
    }
}

/// Lay a probe out until its measured room has settled and return the room with the bounds.
fn lay_out(
    cx: &mut gpui::TestAppContext,
    state: &UpdateState,
    width: f32,
    names: Names,
) -> (f32, gpui::VisualTestContext) {
    let room = Rc::new(Cell::new(None));
    let probe_room = room.clone();
    let probe_state = state.clone();
    let window = cx.open_window(gpui::size(px(width), px(200.0)), |_, _| HeaderProbe {
        state: probe_state,
        width,
        names,
        room: probe_room,
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    (room.get().expect("the stretch reports its room"), visual)
}

/// A strategy row that spends exactly the room `strat_room_row` measured must end before the
/// update button at every label, locale and shipped font delta, and the button must stay clear of
/// the readouts. The room comes from the layout rather than from an estimate of the button, so a
/// longer label (`Установка обновления...`) narrows it on its own.
#[gpui::test]
fn strategy_names_stop_at_the_update_button(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        )
    });
    for code in ["ru", "en"] {
        let _locale = crate::test_locale::force(code);
        for delta in font_deltas() {
            cx.update(|cx| moon_ui::MoonTheme::global_mut(cx).scale.font_delta = delta);
            for state in states() {
                for width in [1000.0_f32, 1100.0, 1200.0] {
                    let (_, mut visual) = lay_out(cx, &state, width, Names::FillRoom);
                    let button = visual.debug_bounds("terminal-update").unwrap();
                    let names = visual.debug_bounds("probe-names").unwrap();
                    let right = visual.debug_bounds("probe-right").unwrap();
                    let ctx = format!("{code} delta {delta} {state:?} at {width}px");
                    // Without this the row would pass by staying at its first-frame zero width.
                    assert!(
                        names.size.width > px(0.0),
                        "{ctx}: the row never took its room"
                    );
                    assert!(
                        names.right() <= button.left(),
                        "{ctx}: names end at {:?}, button starts at {:?}",
                        names.right(),
                        button.left()
                    );
                    assert!(
                        button.right() <= right.left(),
                        "{ctx}: button over the ticker"
                    );
                    assert!(
                        button.left() >= px(0.0) && button.right() <= px(width),
                        "{ctx}: button outside the header"
                    );
                }
            }
        }
    }
}

/// The measured room must not follow the row inside it. If an overflowing row widened the stretch,
/// the next frame would budget the buttons that overflow as room and never shed them; if a narrow
/// row shrank it, the buttons would ratchet down to none.
#[gpui::test]
fn measured_room_ignores_what_the_row_holds(cx: &mut gpui::TestAppContext) {
    // Held for the whole test, for two reasons. The update label is localized, so a test beside
    // this one switching the locale between the two layouts would change the button's width and
    // the room with it. And it warms the dictionary first: run alone (nextest), the label would
    // otherwise be the process's first `t!()`, built in one stack frame deep inside a render,
    // which overflows the test thread's stack.
    let _locale = crate::test_locale::force("en");
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        )
    });
    let state = UpdateState::Available(VERSION);
    let (fill, _) = lay_out(cx, &state, 1100.0, Names::FillRoom);
    let (overflow, _) = lay_out(cx, &state, 1100.0, Names::Overflow);
    assert!(fill > 0.0, "a 1100px probe leaves room for the stretch");
    assert!(
        (fill - overflow).abs() < 0.5,
        "room {fill} with a fitting row, {overflow} with an overflowing one"
    );
}
