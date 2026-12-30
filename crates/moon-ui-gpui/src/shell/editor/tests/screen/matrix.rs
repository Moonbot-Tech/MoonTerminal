//! Measure the real scroll targets, including the last actions below a clipped form.

use super::*;
use crate::{design, shell::notices::Undo};
use gpui::{ScrollDelta, ScrollWheelEvent};
use moon_core::config::{
    WorkspaceMode, paths,
    presets::{edit::Refusal, user},
};
use rust_i18n::t;

/// Send platform pixels, including the wheel delta, through the zoom conversion.
pub(super) fn scroll(v: &mut VisualTestContext, at: Point<Pixels>, down: f32) {
    let zoom = v.update(|w, _| w.content_zoom());
    let position = at.map(|x| x * zoom);
    v.simulate_mouse_move(position, None, Modifiers::none());
    v.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-down * zoom))),
        ..Default::default()
    });
    v.simulate_frame();
}

/// Keep the wheel over the outer popup's gutter, outside the nested personal list.
fn catalogue(t: &mut Terminal, v: &mut VisualTestContext, window: Bounds<Pixels>) {
    let name = "W".repeat(64);
    let preset = user::snapshot(
        &name,
        PresetMode::Auto,
        Sections::from([("auto_dock".into(), json!(copies::row(&["Orders"])))]),
    )
    .unwrap();
    let id = t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), preset, &[], false)
            .unwrap()
    });
    t.act(|s, w, c| s.set_preset_picker_open(true, w, c));
    // The chosen row is revealed on open. Return through the gutter before sweeping from the top.
    let active = rect(v, "preset-edit");
    inside(window, active);
    let gutter = point(rect(v, "picker-title").left() + px(1.), active.center().y);
    scroll(v, gutter, -window.size.height.as_f32() * 5.);
    separate(v, window, &["picker-title", "header-preset-close"]);
    let heading = rect(v, "picker-title");
    let popup = rect(v, "preset-picker-body");
    inside(window, popup);
    let left = point(heading.left() + px(1.), heading.center().y);
    let actions = [
        "preset-edit",
        "preset-new",
        "preset-delete",
        "preset-save-as",
        "preset-import",
        "preset-export",
        "lite-tour",
    ];
    let mut reached = actions.map(|_| false);
    for _ in 0..10 {
        for (i, &id) in actions.iter().enumerate() {
            if let Some(b) = v.debug_bounds(id)
                && b.top() >= popup.top()
                && b.bottom() <= popup.bottom()
            {
                inside(popup, b);
                assert!(
                    b.size.height >= px(16.) && b.size.width >= px(16.),
                    "{id}: {b:?}"
                );
                reached[i] = true;
            }
        }
        if reached.iter().all(|&ok| ok) {
            break;
        }
        scroll(v, left, 80.);
    }
    for (action, reached) in actions.into_iter().zip(reached) {
        assert!(
            reached,
            "{action} cannot be reached in {} at {:?} inside {popup:?}",
            &*rust_i18n::locale(),
            v.debug_bounds(action)
        );
    }
    separate(
        v,
        popup,
        &[
            "preset-save-as",
            "preset-import",
            "preset-export",
            "lite-tour",
        ],
    );
    t.act(|s, w, c| s.set_preset_picker_open(false, w, c));
    let removed = t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .remove_user(&paths::user_presets_dir(), &id)
            .unwrap()
    });
    t.act(|s, _, c| {
        s.show_notice(
            t!("presets.deleted", name = &name).to_string(),
            Some(Undo::Delete(Box::new(removed), false)),
            c,
        );
        s.inform(
            t!("presets.added", name = &name, mode = "AUTO").to_string(),
            c,
        );
    });
    separate(v, window, &["preset-info", "preset-notice"]);
    let link = rect(v, "preset-undo");
    inside(rect(v, "preset-notice"), link);
    let need = v.update(|_, cx| design::ui_body_text_width(cx, &t!("presets.undo"), 700.));
    assert!(
        link.size.width.as_f32() + 1. >= need,
        "{link:?} needs {need}"
    );
}

/// Match the entire text against the painted width, including the padding beside Retry.
fn reasons(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    ed: &Entity<Editor>,
    window: Bounds<Pixels>,
) {
    let fit = Refusal::NoRoom {
        need: [1280., 1024.],
        have: [220., 100.],
    };
    for (why, text) in [
        (
            Issue::Write,
            format!("{} · {}", t!("presets.write_error"), t!("presets.retry")),
        ),
        (
            Issue::Blocked(t!("presets.finish_edit").to_string().into()),
            format!(
                "{} · {}",
                t!("editor.not_applied"),
                t!("presets.finish_edit")
            ),
        ),
        (
            Issue::Refused(fit),
            crate::shell::editor::strip::refusal(fit),
        ),
    ] {
        ed.update(&mut t.cx, |e, cx| {
            e.issue = Some(why);
            cx.notify();
        });
        t.settle();
        separate(
            v,
            window,
            &["editor-strip", "editor-pane", "editor-rail", "editor-scene"],
        );
        let bar = rect(v, "editor-strip");
        let mut ids = vec![
            "editor-name",
            "editor-chip",
            "editor-undo",
            "editor-redo",
            "editor-reset",
            "editor-save-as",
            "editor-cancel",
            "editor-done",
            "editor-trouble",
        ];
        if v.debug_bounds("editor-retry").is_some() {
            ids.push("editor-retry");
        }
        separate(v, bar, &ids);
        let b = rect(v, "editor-trouble");
        let icon = rect(v, "editor-trouble-icon");
        let message = rect(v, "editor-trouble-text");
        inside(b, icon);
        inside(b, message);
        assert!(icon.right() <= message.left());
        let lines = v.update(|_, cx| {
            design::wrap_text(&text, message.size.width.as_f32() + 1., 3, |label| {
                design::ui_caption_text_width(cx, label, 500.)
            })
        });
        assert!(
            (1..=2).contains(&lines.len())
                && b.size.height >= px(lines.len() as f32 * 15.)
                && b.size.height <= px(36.),
            "{text} needs {lines:?} in {b:?}"
        );
    }
}

/// Verify that the entire control can be brought into view using a real wheel event.
pub(super) fn reach(v: &mut VisualTestContext, page: Bounds<Pixels>, id: &'static str) {
    let b = rect(v, id);
    if b.top() < page.top() || b.bottom() > page.bottom() {
        scroll(v, page.center(), (b.center().y - page.center().y).as_f32());
    }
    inside(page, rect(v, id));
}

/// A field may be below the scroll viewport, but never outside its horizontal bounds.
fn fields(v: &mut VisualTestContext, expected: &str, list: bool) {
    let page = rect(v, "editor-page");
    inside(page, rect(v, "editor-back"));
    let mut rows = Vec::new();
    for (caption, control) in [
        ("editor-label-tab-kind", "editor-field-tab-kind"),
        ("editor-label-core", "editor-field-core"),
        ("editor-label-tf", "editor-field-tf"),
        ("editor-label-marks", "editor-field-marks"),
        ("editor-label-book", "editor-field-book"),
        ("editor-label-book-kind", "editor-field-book-kind"),
        ("editor-label-main-detects", "editor-field-main-detects"),
        ("editor-label-strip", "editor-field-strip"),
        ("editor-label-coin", "editor-field-coin"),
        ("editor-label-header", "editor-field-header"),
        ("editor-label-cores", "editor-field-cores"),
        ("editor-label-real", "editor-field-real"),
        ("editor-label-filters", "editor-field-filters"),
        ("editor-label-period", "editor-field-period"),
        ("editor-label-open", "editor-field-open"),
        ("editor-label-comment", "editor-field-comment"),
        ("editor-label-size", "editor-field-size"),
        ("editor-label-detect-chart", "editor-field-detect-chart"),
        ("editor-label-decimals", "editor-field-decimals"),
        ("editor-label-detect-add", "editor-field-detect-add"),
        ("editor-label-panel-name", "editor-field-panel-name"),
    ] {
        let Some(b) = v.debug_bounds(control) else {
            continue;
        };
        let a = rect(v, caption);
        assert!(
            a.size.height <= px(32.)
                && a.left() >= page.left()
                && b.right() <= page.right()
                && a.right() + px(9.) <= b.left()
                && b.size.width >= px(128.)
                && b.size.height >= px(26.),
            "{caption}: {a:?}, {control}: {b:?} in {page:?}"
        );
        rows.push((b, control));
    }
    rows.sort_by(|(a, _), (b, _)| a.top().as_f32().total_cmp(&b.top().as_f32()));
    let visible = rows
        .iter()
        .map(|(_, id)| id.trim_start_matches("editor-field-"))
        .collect::<Vec<_>>();
    assert_eq!(visible, expected.split_whitespace().collect::<Vec<_>>());
    assert!(
        rows.windows(2)
            .all(|pair| pair[1].0.top() - pair[0].0.top() >= px(35.)),
        "{rows:?}"
    );
    for (_, id) in rows {
        reach(v, page, id);
    }
    assert_eq!(v.debug_bounds("editor-row-0").is_some(), list);
    if list {
        reach(v, page, "editor-row-0");
    }
    let target = rect(v, "editor-remove");
    if target.bottom() > page.bottom() {
        scroll(
            v,
            page.center(),
            (target.bottom() - page.bottom()).as_f32() + 24.,
        );
    }
    separate(v, page, &["editor-duplicate", "editor-remove"]);
}

/// One set of actual minimum dimensions drives the popup, notices, draft and all inspectors.
#[test]
fn minimum_window_in_every_language() {
    run(
        concat!(module_path!(), "::minimum_window_in_every_language"),
        |t| {
            let mut v = view(t);
            t.backend.update(&mut t.cx, |b, cx| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx);
                b.persist_allowed = true;
                b.layout.editor_pane_width = Some(260.);
            });
            t.settle();
            v.simulate_resize(size(px(1094.), px(606.)));
            v.update(|w, app| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    app,
                );
                w.set_content_zoom(2., app);
            });
            t.settle();
            let window = v.update(|w, _| Bounds::new(Point::default(), w.viewport_size()));
            assert_eq!(window.size, size(px(547.), px(303.)));
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                catalogue(t, &mut v, window);
            }
            let ed = attach(t, PresetMode::Auto, copies::row(&[]));
            ed.update(&mut t.cx, |e, cx| {
                e.apply(EditOp::RailWidth(560.), cx).unwrap();
            });
            let cases = [
                (
                    "ChartTabs",
                    "editor-block-ChartTabs",
                    "editor-preview-ChartTabs",
                    "tab-kind coin core tf marks book book-kind main-detects strip",
                    false,
                ),
                (
                    "ExchangeBooks",
                    "editor-block-ExchangeBooks",
                    "editor-preview-ExchangeBooks",
                    "coin book-kind header",
                    true,
                ),
                (
                    "BtcMini",
                    "editor-block-BtcMini",
                    "editor-preview-BtcMini",
                    "coin header",
                    false,
                ),
                (
                    "Orders",
                    "editor-block-Orders",
                    "editor-preview-Orders",
                    "cores real filters header",
                    true,
                ),
                (
                    "Assets",
                    "editor-block-Assets",
                    "editor-preview-Assets",
                    "cores filters header",
                    true,
                ),
                (
                    "Alerts",
                    "editor-block-Alerts",
                    "editor-preview-Alerts",
                    "cores filters header",
                    true,
                ),
                (
                    "Report",
                    "editor-block-Report",
                    "editor-preview-Report",
                    "cores real period open comment filters header",
                    true,
                ),
                (
                    "CoreStatus",
                    "editor-block-CoreStatus",
                    "editor-preview-CoreStatus",
                    "cores filters header",
                    true,
                ),
                (
                    "Log",
                    "editor-block-Log",
                    "editor-preview-Log",
                    "cores filters header",
                    false,
                ),
                (
                    "Coins",
                    "editor-block-Coins",
                    "editor-preview-Coins",
                    "cores filters header",
                    true,
                ),
                (
                    "Detects",
                    "editor-block-Detects",
                    "editor-preview-Detects",
                    "size detect-chart decimals detect-add header",
                    false,
                ),
                (
                    "DetectsStrip",
                    "editor-block-DetectsStrip",
                    "editor-preview-DetectsStrip",
                    "size detect-chart decimals detect-add",
                    false,
                ),
                (
                    "Buttons",
                    "editor-block-Buttons",
                    "editor-preview-Buttons",
                    "panel-name",
                    false,
                ),
                (
                    "News",
                    "editor-block-News",
                    "editor-preview-News",
                    "cores filters header",
                    false,
                ),
            ];
            assert_eq!(cases.len(), BlockKind::ALL.len());
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                ed.update(&mut t.cx, |e, cx| {
                    e.select(None, cx);
                    if e.record.draft.block_state("News").is_some() {
                        e.apply(EditOp::Remove("News".into()), cx).unwrap();
                    }
                });
                reasons(t, &mut v, &ed, window);
                let scene = rect(&mut v, "editor-scene");
                inside(scene, rect(&mut v, "editor-empty-label"));
                ed.update(&mut t.cx, |e, cx| {
                    e.issue = None;
                    cx.notify();
                });
                t.settle();
                let page = rect(&mut v, "editor-page");
                let search = rect(&mut v, "editor-search");
                inside(page, search);
                let cards = ["editor-card-ExchangeBooks", "editor-card-BtcMini"];
                let top = rect(&mut v, cards[0]).top();
                assert!(top > search.bottom());
                let offset = (top - page.top()).as_f32();
                scroll(&mut v, page.center(), offset);
                separate(&mut v, page, &cards);
                scroll(&mut v, page.center(), -offset);
                inside(page, rect(&mut v, "editor-search"));
                for (name, block, preview, expected, list) in cases {
                    ed.update(&mut t.cx, |e, cx| {
                        let dock = PresetTopology {
                            rail_width: Some(560.),
                            ..copies::row(&[name])
                        };
                        e.apply(
                            EditOp::Replace(Sections::from([("auto_dock".into(), json!(dock))])),
                            cx,
                        )
                        .unwrap();
                        e.select(Some(name.into()), cx);
                    });
                    t.settle();
                    let outer = rect(&mut v, "editor-scene");
                    assert!(
                        outer.size.width <= px(227.) && outer.size.width >= px(219.),
                        "{outer:?}"
                    );
                    let leaf = rect(&mut v, block);
                    inside(outer, leaf);
                    inside(leaf, rect(&mut v, preview));
                    if name == "Buttons" {
                        assert!(v.debug_bounds("editor-quick").is_none());
                    } else {
                        inside(leaf, rect(&mut v, "editor-quick"));
                    }
                    fields(&mut v, expected, list);
                }
            }
        },
    );
}
