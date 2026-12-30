//! A title revision is published for the whole desktop, never one frame at a time.

use super::{PresetMode, title, windows};
use crate::shell::presets::tests::windows::{run, save, secondary, separate};

/// One failed native allocation, before the toolkit starts building the root.
pub(crate) struct FailNextOpen;
impl gpui::Global for FailNextOpen {}

/// Fail the pre-installation capture even with a usable display.
pub(crate) struct FailCapture;
impl gpui::Global for FailCapture {}

/// Read the physical dock even when an older session still names the same panel.
pub(crate) fn area(
    handle: gpui::WindowHandle<moon_ui::Root>,
    cx: &gpui::App,
) -> gpui::Entity<moon_ui::DockArea> {
    let Ok(host) = handle
        .read(cx)
        .unwrap()
        .view()
        .clone()
        .downcast::<super::PresetHost>()
    else {
        panic!("preset host missing");
    };
    host.read(cx).dock.area.clone()
}

/// Read the installed dock independently of the session's last saved selection.
pub(crate) fn installed(
    handle: gpui::WindowHandle<moon_ui::Root>,
    cx: &gpui::App,
) -> moon_ui::DockAreaState {
    area(handle, cx).read(cx).dump(cx)
}

/// Check the actual command painted in a live child, before delivering pointer input.
pub(crate) fn active_button(
    handle: gpui::WindowHandle<moon_ui::Root>,
    name: &str,
    cx: &gpui::App,
) -> bool {
    use crate::panels::instance::{live, own::OwnPanel};
    let dock = area(handle, cx);
    let panel = live::active_view(dock.entity_id(), name, cx)
        .and_then(|view| view.downcast::<OwnPanel>().ok())
        .unwrap_or_else(|| {
            panic!(
                "no active button {name} in {:?}",
                dock.read(cx).topology_by_name(cx)
            )
        });
    panel.read(cx).painted_button().enabled()
}

/// Switching core in a narrow host must visibly replace its identity after a long caption.
#[test]
fn the_active_core_keeps_its_own_space_before_the_window_controls() {
    use gpui::{VisualTestContext, px, size};
    run(
        concat!(
            module_path!(),
            "::the_active_core_keeps_its_own_space_before_the_window_controls"
        ),
        |t| {
            let mut item = separate(5, &[]);
            item.name = Some("W".repeat(64));
            let p = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![item]),
            );
            t.choose(&p);
            let mut v = VisualTestContext::from_window(secondary(t)[0], &t.cx);
            v.simulate_resize(size(px(320.), px(240.)));
            for core in [1, 2] {
                t.backend.update(&mut t.cx, |b, c| {
                    b.set_active_trade_core("UNIT_01", core);
                    c.notify();
                });
                t.settle();
                let need = v.update(|w, c| {
                    w.refresh();
                    let b = t.backend.read(c);
                    assert_eq!(b.active_trade_core("UNIT_01"), Some(core));
                    let name = b
                        .group_cores("UNIT_01")
                        .into_iter()
                        .find(|(id, _)| *id == core)
                        .expect("active core in synthetic roster")
                        .1;
                    crate::design::mono_caption_text_width(c, &name, 400.)
                });
                v.simulate_frame();
                let owner = v
                    .debug_bounds("preset-window-owner")
                    .expect("visible owner");
                let title = v.debug_bounds("edit-title").unwrap();
                let caption = v.debug_bounds("preset-window-caption").unwrap();
                assert!(owner.size.width + px(1.) >= px(need));
                assert!(
                    owner.right() <= title.right() + px(1.)
                        && caption.right() <= owner.left() + px(1.)
                );
                if let Some(controls) = v.debug_bounds("window-controls") {
                    assert!(owner.right() < controls.left());
                }
            }
        },
    );
}

/// Disabled rows keep their automatic and private title reservations on the native desktop.
#[test]
fn disabled_rows_reserve_their_titles_on_the_native_desktop() {
    run(
        concat!(
            module_path!(),
            "::disabled_rows_reserve_their_titles_on_the_native_desktop"
        ),
        |t| {
            let mut first = separate(1, &[]);
            first.enabled = false;
            let mut second = separate(2, &[]);
            second.enabled = false;
            second.name = Some(format!("{} 2", windows::caption(&[])));
            let third = separate(3, &[]);
            let p = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![first, second, third]),
            );
            t.choose(&p);
            assert_eq!(secondary(t).len(), 1);
            t.backend.read_with(&t.cx, |b, _| {
                let item = &b.preset_windows.live.values().next().unwrap().item;
                assert_eq!(
                    title(b, "UNIT_01", item),
                    format!(
                        "{} 3 · {}",
                        windows::caption(&[]),
                        windows::owner_label(b, "UNIT_01")
                    )
                );
            });
        },
    );
}

/// Two siblings must resolve their reserved titles from one snapshot. A staged change
/// between requests is observable only after publication. A locale change also invalidates it.
#[test]
fn siblings_use_the_same_published_captions() {
    run(
        concat!(module_path!(), "::siblings_use_the_same_published_captions"),
        |t| {
            let p = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(1, &["Report"]), separate(2, &["News"])]),
            );
            t.choose(&p);
            assert_eq!(secondary(t).len(), 2);
            t.backend.update(&mut t.cx, |b, _| {
                let group = "UNIT_01";
                let image = windows::session(&b.presets, group, PresetMode::Manual).unwrap();
                let first = image.open[0].clone();
                let second = image.open[1].clone();
                let english = title(b, group, &first);
                let visible = windows::caption(&second.window.visible_kinds());
                let image = b
                    .presets
                    .group_mut(group)
                    .live_manual
                    .window_session
                    .as_mut()
                    .unwrap();
                image.open[1].window.name = Some("Desk".into());
                assert!(title(b, group, &second).starts_with(&visible));
                b.presets.invalidate_rows();
                assert!(title(b, group, &second).starts_with("Desk · "));
                rust_i18n::set_locale("ru");
                assert_ne!(title(b, group, &first), english);
            });
        },
    );
}
