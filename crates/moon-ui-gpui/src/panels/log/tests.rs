//! Regression tests for effective Log selection and incremental cursor behavior.

// Explicit imports on purpose: `use super::*` would pull in the parent's `gpui::*` re-export,
// whose `test` shadows the built-in attribute and makes `#[test]` expand recursively
// ("recursion limit reached").
use super::paging::{FilePage, NamedPage};
use super::{LogFile, LogPanel, LogSource, LogSourceItem, resolve_workspace_log_selection};

/// Keep each fixture isolated under concurrent tests.
struct NamedPageFixture(std::path::PathBuf);

impl NamedPageFixture {
    /// Creates a unique directory for a test's log files.
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("moon-named-log-{}-{seq}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for NamedPageFixture {
    /// Deletes only the files the fixture created, then removes its directory.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("2023-11-14_CORE_A.log"));
        let _ = std::fs::remove_file(self.0.join("2023-11-15_CORE_A.log"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Create independent small files for the completion and retention checks.
fn named_page_fixture() -> (NamedPageFixture, String, String) {
    let temp = NamedPageFixture::new();
    let a = temp.0.join("2023-11-14_CORE_A.log");
    let b = temp.0.join("2023-11-15_CORE_A.log");
    std::fs::write(&a, "12:00:00\tI\tCORE_A\tfirst\n").unwrap();
    std::fs::write(
        &b,
        "12:00:00\tI\tCORE_A\tsecond\n12:00:01\tW\tCORE_A\tthird\n",
    )
    .unwrap();
    (temp, a.to_str().unwrap().into(), b.to_str().unwrap().into())
}

/// A worker's index and tail must contain the same rows, in the same order, as direct opening.
#[gpui::test]
async fn background_named_page_matches_synchronous_open(cx: &mut gpui::TestAppContext) {
    let (_temp, _, name) = named_page_fixture();
    let mut selected = NamedPage::default();
    let (generation, opened) = selected.request(&name, None, &cx.executor()).unwrap();
    assert!(selected.publish(generation, opened.await));
    let mut expected = FilePage::default();
    expected.open(&name);
    assert_eq!(selected.page.total(), expected.total());
    assert_eq!(selected.page.lines().len(), expected.lines().len());
    for (actual, expected) in selected.page.lines().iter().zip(expected.lines()) {
        assert_eq!(actual.ts, expected.ts);
        assert_eq!(actual.level, expected.level);
        assert_eq!(actual.target, expected.target);
        assert_eq!(actual.msg, expected.msg);
    }
}

/// A later file pick wins and the prior page stays available until a new index is published.
#[gpui::test]
async fn named_page_rejects_out_of_order_completion(cx: &mut gpui::TestAppContext) {
    let (_temp, a, b) = named_page_fixture();
    let mut selected = NamedPage::default();
    let (first, opened) = selected.request(&a, None, &cx.executor()).unwrap();
    assert!(selected.publish(first, opened.await));
    selected.invalidate();
    let (older, a_opened) = selected.request(&a, None, &cx.executor()).unwrap();
    let (latest, b_opened) = selected.request(&b, None, &cx.executor()).unwrap();
    assert_eq!(selected.page.total(), 1);
    assert!(selected.publish(latest, b_opened.await));
    assert!(!selected.publish(older, a_opened.await));
    assert!(selected.shows(&b));
    assert_eq!(selected.page.total(), 2);
}

/// Indexing a different file must hide the previous file's rows and preserve the clipboard.
#[gpui::test]
async fn pending_named_file_clears_display_and_copy_rows(cx: &mut gpui::TestAppContext) {
    let (_temp, a, b) = named_page_fixture();
    let mut page = NamedPage::default();
    let mut buf = super::buffer::RowBuffer::new(&jiff::tz::TimeZone::UTC);
    let filters = super::buffer::Filters {
        errors_only: false,
        query: "",
        coin: None,
    };
    let executor = cx.executor();

    let (generation, opened) =
        LogPanel::request_named_page(&mut page, &mut buf, &a, None, &executor).unwrap();
    assert!(page.publish(generation, opened.await));
    buf.ingest(page.page.lines().to_vec(), super::VIEW_LIMIT, filters);
    assert_eq!(buf.visible(), 1);
    cx.update(|app| LogPanel::copy_view_rows(&buf, 0..1, app));
    let before = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(before.contains("first"));

    let (generation, opened) =
        LogPanel::request_named_page(&mut page, &mut buf, &b, None, &executor).unwrap();
    assert_eq!(buf.total(), 0);
    assert_eq!(buf.visible(), 0);
    cx.update(|app| LogPanel::copy_view_rows(&buf, 0..1, app));
    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), before);

    assert!(page.publish(generation, opened.await));
    buf.ingest(page.page.lines().to_vec(), super::VIEW_LIMIT, filters);
    assert_eq!(buf.visible(), 2);
    cx.update(|app| LogPanel::copy_view_rows(&buf, 0..2, app));
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("second") && copied.contains("third") && !copied.contains("first"));
}

/// Open an isolated 50 MB named file repeatedly, including indexing and parsing the tail.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_log_open_named() {
    use crate::test_support::bench;
    use std::io::Write;

    let temp = NamedPageFixture::new();
    let path = temp.0.join("2023-11-14_CORE_A.log");
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    const ROWS: usize = 500_000;
    let line = format!("12:00:00\tI\tCORE_A\t{:0<81}\n", "UNIT_01 ");
    assert_eq!(line.len() * ROWS, 50_000_000);
    for _ in 0..ROWS {
        out.write_all(line.as_bytes()).unwrap();
    }
    out.flush().unwrap();
    drop(out);
    let name = path.to_str().unwrap();
    let cx = gpui::TestAppContext::single();
    let executor = cx.executor();
    bench::measure(
        "bench_s_log_open_named_ui_thread stimulus=queue_named_50mb_index",
        12,
        || NamedPage::default().request(name, None, &executor).unwrap(),
    );
    bench::measure(
        "bench_s_log_open_named stimulus=50mb_cold_index_warm_file_cache",
        12,
        || {
            let mut page = super::paging::FilePage::default();
            // An absolute path stays inside the fixture without changing the process-wide data root.
            page.open(name);
            assert_eq!(page.total(), ROWS);
            assert_eq!(page.lines().len(), super::VIEW_LIMIT);
            page
        },
    );
}

/// `mod.rs:resolve_workspace_log_selection` must overlay rather than assign retained selectors.
///
/// Mutation: return `retained_file` while `workspace_owned` is true, or replace either retained
/// value with the effective result. The named-file assertion then catches Auto reading history,
/// while the final Classic assertion catches loss of the exact source/file on restore.
#[test]
fn workspace_source_and_live_file_override_restore_retained_log_selection() {
    let retained_source = LogSource::Core(91);
    let retained_file = LogFile::Named("2026-08-08_core-91.log".to_string());

    let auto = resolve_workspace_log_selection(true, Some(7), &retained_source, &retained_file);
    assert_eq!(auto, (LogSource::Core(7), LogFile::Live, true));
    assert_eq!(retained_source, LogSource::Core(91));
    assert_eq!(
        retained_file,
        LogFile::Named("2026-08-08_core-91.log".to_string())
    );

    let overview = resolve_workspace_log_selection(true, None, &retained_source, &retained_file);
    assert_eq!(overview, (LogSource::Aggregate, LogFile::Live, true));

    let classic = resolve_workspace_log_selection(false, None, &retained_source, &retained_file);
    assert_eq!(classic, (retained_source, retained_file, false));
}

/// `sources_sig` must move for every change that leaves buffered rows mislabelled.
///
/// Rows carry a core's display name, copied when they were pulled, and appending cannot relabel
/// rows it is not touching — so this signature is the only thing that forces the full reload which
/// does. A signature blind to renames leaves rows under a name that selects nothing, and
/// `select_source_by_name` then resolves them to no core at all.
#[test]
fn sources_sig_moves_for_add_remove_and_rename() {
    let entry = |id: u64, display: &str| LogSourceItem {
        source: LogSource::Core(id),
        display: display.to_string(),
        file_label: display.to_string(),
    };
    let base = [entry(1, "alpha"), entry(2, "beta")];
    let sig = LogPanel::sources_sig(&base);

    assert_eq!(
        sig,
        LogPanel::sources_sig(&base),
        "an unchanged list must not reload, or every revision would rebuild the buffer"
    );
    assert_ne!(
        sig,
        LogPanel::sources_sig(&[entry(1, "alpha")]),
        "a removed core must force a reload"
    );
    assert_ne!(
        sig,
        LogPanel::sources_sig(&[entry(1, "alpha"), entry(2, "beta"), entry(3, "gamma")]),
        "an added core must force a reload"
    );
    assert_ne!(
        sig,
        LogPanel::sources_sig(&[entry(1, "alpha"), entry(2, "renamed")]),
        "a renamed core must force a reload — its buffered rows carry the old name"
    );
    assert_ne!(
        sig,
        LogPanel::sources_sig(&[entry(2, "beta"), entry(1, "alpha")]),
        "reordering changes which rows sit under which label"
    );
}

/// Log source shortcuts must not select Auto cores, while token navigation remains group-scoped.
///
/// Mutation: restore `select_auto_workspace_core` in `set_source` or call `open_on_main` directly.
/// A retained row or source dropdown could then bypass a later rail selection.
#[test]
fn log_shortcuts_keep_the_shell_rail_as_auto_authority() {
    let source = include_str!("mod.rs");
    let compact: String = source.chars().filter(|ch| !ch.is_whitespace()).collect();

    assert!(!source.contains("select_auto_workspace_core"));
    assert!(compact.contains("b.open_on_main_if_authorized(workspace_group.as_deref()"));
    assert!(compact.contains("(!self.group.is_empty()).then(||self.group.clone())"));
}

/// A non-tabular feed cannot export arbitrary keys masquerading as columns.
#[test]
fn a_feed_has_no_exportable_column_names() {
    use moon_core::config::presets::SectionCodec;
    use moon_core::config::presets::sections::blocks::BLOCKS;
    let mut value = serde_json::json!({"entries":{"Log~ab12":{"settings":{
        "kind":"table","cores":"all","columns":{"visible":["private"],"order":["private"]}
    }}}});
    BLOCKS.sanitize(&mut value);
    assert!(!value.to_string().contains("private"));
}

/// A caption must not pin the file selector. Equal revisions on two cores still need new rows.
#[test]
fn tablefix_retained_source_tracks_selection() {
    use crate::panels::common::tests::with_panel;
    use gpui::AppContext as _;
    with_panel(
        concat!(
            module_path!(),
            "::tablefix_retained_source_tracks_selection"
        ),
        |t| {
            t.publish("Log", serde_json::json!({"label":"Local"}));
            let panel =
                t.step(|b, w, cx| cx.new(|cx| LogPanel::new(b.clone(), "UNIT_01".into(), w, cx)));
            panel.update(&mut t.app, |p, cx| {
                p.source = LogSource::Local;
                p.file = LogFile::Named("unit.log".into());
                assert_eq!(
                    p.effective_selection(p.backend.read(cx)),
                    (LogSource::Local, p.file.clone(), false)
                );
                p.file = LogFile::Live;
                p.set_refresh_active(true, cx);
            });
            for id in [1, 2] {
                t.publish(
                    "Log",
                    serde_json::json!({"settings":{"kind":"table","cores":{"uids":[id]}}}),
                );
                panel.read_with(&t.app, |p, _| {
                    assert_eq!(
                        p.loaded_selection,
                        Some((LogSource::Core(id), LogFile::Live))
                    )
                });
            }
        },
    );
}

/// A preset Log is live-only even if a stale menu dispatches a named-file pick.
#[test]
fn table_copy_log_rejects_file() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_copy_log_rejects_file"),
        |t| {
            t.publish(
                "Log",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            let panel =
                t.step(|b, w, cx| cx.new(|cx| LogPanel::new(b.clone(), "UNIT_01".into(), w, cx)));
            panel.update(&mut t.app, |p, cx| {
                p.set_file(LogFile::Named("unit.log".into()), cx);
                assert_eq!(p.file, LogFile::Live);
            });
        },
    );
}

/// First source pick in the second Log survives switching away and reopening the journal.
#[test]
fn table_copy_log_source_round_trip() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_copy_log_source_round_trip"),
        |t| {
            let open = |t: &mut crate::panels::common::tests::PanelTest| {
                t.step(|b, w, cx| {
                    cx.new(|cx| {
                        let mut p = LogPanel::new(b.clone(), "UNIT_01".into(), w, cx);
                        p.set_block(instance("Log~ab12"), cx);
                        p
                    })
                })
            };
            let panel = open(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_refresh_active(true, cx);
                p.set_source(LogSource::Core(2), cx);
            });
            let saved = t.backend.read_with(&t.app, |b, _| {
                assert!(b.block("UNIT_01", "Log").is_none());
                serde_json::to_vec(&b.presets).expect("journal")
            });
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
            );
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(1), LogFile::Live))
                )
            });
            t.backend.update(&mut t.app, |b, cx| {
                b.presets = serde_json::from_slice(&saved).expect("restored journal");
                cx.notify();
            });
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                )
            });
            drop(panel);
            open(t).read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                )
            });
        },
    );
}

/// A kept dock tab must clear the live buffer as soon as its file label returns.
#[test]
fn table_copy_log_kept_dock_returns_to_file() {
    use gpui::AppContext as _;
    use moon_ui::{DockArea, DockItem};
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_copy_log_kept_dock_returns_to_file"),
        |t| {
            let (_temp, _, name) = named_page_fixture();
            let (panel, dock) = t.step(|b, w, cx| {
                b.update(cx, |b, _| {
                    let store = b.session.store_mut();
                    store.ensure(2);
                    let core = store.core_mut(2).expect("second core");
                    core.log.push_back(moon_core::applog::LogLine {
                        ts: "12:00:00".into(),
                        level: log::Level::Warn,
                        target: String::new(),
                        msg: "live only".into(),
                    });
                    core.log_seq += 1;
                });
                let panel = cx.new(|cx| LogPanel::new(b.clone(), "UNIT_01".into(), w, cx));
                let dock = cx.new(|cx| DockArea::new("log-dock", None, w, cx));
                let tabs = DockItem::tabs(
                    vec![std::rc::Rc::new(panel.clone())],
                    &dock.downgrade(),
                    w,
                    cx,
                );
                dock.update(cx, |area, cx| area.set_center(tabs, w, cx));
                panel.update(cx, |p, cx| {
                    p.set_source(LogSource::Local, cx);
                    p.set_file(LogFile::Named(name.clone()), cx);
                });
                (panel, dock)
            });
            t.mount(dock);
            t.app.run_until_parked();
            panel.read_with(&t.app, |p, _| {
                assert!(p.refresh.is_active());
                assert_eq!(p.buf.total(), 2);
            });
            t.publish(
                "Log",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            panel.read_with(&t.app, |p, _| assert_eq!(p.buf.rows()[0].flat, "live only"));
            t.publish("Log", serde_json::json!({}));
            t.app.run_until_parked();
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Local, LogFile::Named(name)))
                );
                assert_eq!(p.buf.total(), 2);
                assert_eq!(p.buf.rows()[1].flat, "third");
            });
        },
    );
}

/// A second Log with the same production binding as a restored dock tab.
fn second_log(t: &mut crate::panels::common::tests::PanelTest) -> gpui::Entity<LogPanel> {
    use gpui::AppContext as _;
    t.step(|b, w, cx| {
        cx.new(|cx| {
            let mut panel = LogPanel::new(b.clone(), "UNIT_01".into(), w, cx);
            panel.set_block(crate::panels::common::tests::instance("Log~ab12"), cx);
            panel
        })
    })
}

/// Returning from history through the file selector must restore the core in the journal.
#[test]
fn table_follow_log_live_restart() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_follow_log_live_restart"),
        |t| {
            let (_dir, _, name) = named_page_fixture();
            let panel = second_log(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_source(LogSource::Core(2), cx);
                p.set_file(LogFile::Named(name.clone()), cx);
            });
            t.app.run_until_parked();
            panel.update(&mut t.app, |p, cx| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Named(name)))
                );
                p.set_file(LogFile::Live, cx);
            });
            drop(panel);
            t.backend.update(&mut t.app, |b, _| {
                let saved = serde_json::to_vec(&b.presets).expect("journal");
                b.presets = serde_json::from_slice(&saved).expect("restart");
            });
            second_log(t).read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                );
            });
        },
    );
}

/// AUTO borrows the selector, but a different MANUAL definition supersedes a temporary pick.
#[test]
fn table_follow_log_read_only_modes() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_follow_log_read_only_modes"),
        |t| {
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
            );
            let panel = second_log(t);
            t.backend
                .update(&mut t.app, |b, _| b.presets_writable = false);
            panel.update(&mut t.app, |p, cx| p.set_source(LogSource::Core(2), cx));
            t.rail(3);
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(3), LogFile::Live))
                );
            });
            t.backend.update(&mut t.app, |b, cx| {
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_01".into(), moon_core::config::WorkspaceMode::Classic);
                cx.notify();
            });
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                );
            });
            t.backend
                .update(&mut t.app, |b, _| b.presets_writable = true);
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[3]}}}),
            );
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(3), LogFile::Live))
                );
            });
        },
    );
}

/// The first preset Log still offers live cores when the journal cannot accept edits.
#[test]
fn table_follow_log_first_read_only() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_follow_log_first_read_only"),
        |t| {
            t.publish(
                "Log",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
            );
            let panel =
                t.step(|b, w, cx| cx.new(|cx| LogPanel::new(b.clone(), "UNIT_01".into(), w, cx)));
            t.backend
                .update(&mut t.app, |b, _| b.presets_writable = false);
            panel.update(&mut t.app, |p, cx| {
                let before = p.backend.read(cx).block("UNIT_01", "Log").cloned();
                p.set_source(LogSource::Core(2), cx);
                assert_eq!(
                    p.effective_selection(p.backend.read(cx)).0,
                    LogSource::Core(2)
                );
                p.set_source(LogSource::Aggregate, cx);
                assert_eq!(
                    p.effective_selection(p.backend.read(cx)).0,
                    LogSource::Aggregate
                );
                assert_eq!(p.backend.read(cx).block("UNIT_01", "Log"), before.as_ref());
            });
        },
    );
}

/// A stopped source may lose its live membership, but a paused reader keeps the old rows.
#[test]
fn table_follow_log_paused_stop() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_follow_log_paused_stop"),
        |t| {
            t.backend.update(&mut t.app, |b, _| {
                let store = b.session.store_mut();
                store.ensure(2);
                let core = store.core_mut(2).expect("second core");
                core.log.push_back(moon_core::applog::LogLine {
                    ts: "12:00:00".into(),
                    level: log::Level::Error,
                    target: String::new(),
                    msg: "paused".into(),
                });
                core.log_seq += 1;
            });
            let panel = second_log(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_source(LogSource::Core(2), cx);
                assert_eq!(p.buf.total(), 1);
                p.live = false;
            });
            t.backend.update(&mut t.app, |b, _| {
                b.config.servers[1].active = false;
                b.session.store_mut().remove(2);
            });
            panel.update(&mut t.app, |p, cx| {
                let backend = p.backend.clone();
                p.pull_rows(backend.read(cx), cx);
                assert_eq!(p.buf.total(), 1);
                assert_eq!(p.buf.rows()[0].flat, "paused");
                p.resume_live();
                p.pull_rows(backend.read(cx), cx);
                assert_eq!(p.buf.total(), 0);
            });
        },
    );
}

/// A core pick must not remove Local from the menu or leave its buffer pinned to the core.
#[test]
fn table_regression_log_sources() {
    use gpui::IntoElement as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_log_sources"),
        |t| {
            t.publish("Log~ab12", serde_json::json!({"label":"Archive"}));
            let panel = second_log(t);
            panel.update(&mut t.app, |p, cx| p.set_source(LogSource::Core(2), cx));
            let trigger = panel.clone();
            t.choose(
                move |app| {
                    trigger.update(app, |p, cx| {
                        let sources = p.sources(p.backend.read(cx));
                        p.source_combo(&sources, cx).into_any_element()
                    })
                },
                "log-source:menu:item:1",
            );
            panel.update(&mut t.app, |p, cx| {
                assert_eq!(p.loaded_selection, Some((LogSource::Local, LogFile::Live)));
                let entry = p
                    .backend
                    .read(cx)
                    .block("UNIT_01", "Log~ab12")
                    .expect("label retained");
                assert_eq!(entry.label.as_deref(), Some("Archive"));
                assert!(entry.settings.is_none());
                p.set_source(LogSource::Core(2), cx);
                let exchange = LogSource::Exchange(super::ExchangeId::new(4));
                p.set_source(exchange.clone(), cx);
                assert_eq!(p.loaded_selection, Some((exchange, LogFile::Live)));
                assert!(!p.block.owns_display());
                p.set_source(LogSource::Aggregate, cx);
                assert_eq!(
                    p.block.table(p.backend.read(cx)).expect("group").cores,
                    moon_core::config::presets::sections::blocks::TableCores::All
                );
            });
        },
    );
}

/// A restored pick may differ from the dormant source when a named file takes over.
#[test]
fn table_regression_log_file() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_log_file"),
        |t| {
            let (_dir, _, name) = named_page_fixture();
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            let panel = second_log(t);
            panel.update(&mut t.app, |p, cx| {
                p.set_file(LogFile::Named(name.clone()), cx);
                assert!(!p.block.owns_display());
            });
            t.app.run_until_parked();
            panel.update(&mut t.app, |p, cx| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Named(name)))
                );
                assert_eq!(p.buf.total(), 2);
                p.set_source(LogSource::Core(2), cx);
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                );
                assert!(p.block.owns_display());
            });
        },
    );
}

/// An inactive configured core still owns its label and files, never the group or app logs.
#[test]
fn table_regression_log_stopped() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_log_stopped"),
        |t| {
            t.backend
                .update(&mut t.app, |b, _| b.config.servers[1].active = false);
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            let panel = second_log(t);
            panel.read_with(&t.app, |p, _| {
                assert_eq!(
                    p.loaded_selection,
                    Some((LogSource::Core(2), LogFile::Live))
                );
                assert_eq!(p.available_files_label.as_deref(), Some("CORE_B"));
            });
            let mut visual = t.draw_panel(panel);
            assert!(visual.debug_bounds("log-missing-source").is_some());
        },
    );
}

/// Read-only persistence must not swallow a source pick with or without a preexisting entry.
#[test]
fn table_regression_log_read_only() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_log_read_only"),
        |t| {
            let panel = second_log(t);
            for configured in [false, true] {
                if configured {
                    t.backend
                        .update(&mut t.app, |b, _| b.presets_writable = true);
                    t.publish(
                        "Log~ab12",
                        serde_json::json!({"settings":{"kind":"table","cores":{"uids":[1]}}}),
                    );
                }
                t.backend
                    .update(&mut t.app, |b, _| b.presets_writable = false);
                panel.update(&mut t.app, |p, cx| {
                    let before = p.backend.read(cx).block("UNIT_01", "Log~ab12").cloned();
                    p.set_source(LogSource::Core(2), cx);
                    assert_eq!(
                        p.loaded_selection,
                        Some((LogSource::Core(2), LogFile::Live))
                    );
                    assert_eq!(
                        p.backend.read(cx).block("UNIT_01", "Log~ab12"),
                        before.as_ref()
                    );
                });
            }
        },
    );
}

/// A dormant AUTO selection cannot hide a stopped Classic source or change its missing-data reason.
#[test]
fn table_regression_log_dormant_rail() {
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_log_dormant_rail"),
        |t| {
            t.backend.update(&mut t.app, |b, _| {
                b.config.servers[1].active = false;
                b.layout
                    .auto_workspace_core_by_group
                    .insert("UNIT_01".into(), 1);
            });
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            let panel = second_log(t);
            panel.read_with(&t.app, |p, cx| {
                let b = p.backend.read(cx);
                assert_eq!(b.valid_auto_workspace_core("UNIT_01"), Some(1));
                assert_eq!(
                    p.effective_selection(b),
                    (LogSource::Core(2), LogFile::Live, false)
                );
                let scope = p.block.scope(b, super::RetainedCoreScope::All);
                let reason = p.block.missing(b, &scope).expect("stopped core");
                assert_eq!(
                    reason,
                    format!("— {}", rust_i18n::t!("telegram.mini_core_disconnected"))
                );
            });
        },
    );
}
