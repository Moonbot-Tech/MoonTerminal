//! Compare two tool windows after masking. Each changed run needs its own removable plate.

use super::*;

/// A tool's own settings layer must invalidate a picture even when the underlying body is safe.
pub(super) fn reject_settings(
    build: impl FnOnce(gpui::Entity<crate::Backend>, &mut Window, &mut App) -> gpui::AnyView,
) {
    let (mut app, _) = recorder(1.);
    let handle = app
        .open_window(size(px(1200.), px(750.)), |window, cx| {
            let backend = super::super::tests::dock_backend(false, cx);
            let view = build(backend, window, cx);
            let host = cx.new(|_| Surface::Hosted(view));
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(host, window, cx).bordered(false))
            })
        })
        .unwrap();
    app.update_window(handle.into(), |_, window, cx| {
        let capture = arm(window, cx).unwrap();
        let _ = window.draw(cx);
        assert_eq!(
            capture.take_union(window, cx).unwrap_err(),
            Refusal::UnwrappedLayer
        );
        window.remove_window();
    })
    .unwrap();
}

/// Losing even one private cell must identify its text and physical location.
pub(super) fn check_pair(scene: &str, a: &Draw, b: &Draw, private: &[&str], public: &[&str]) {
    let visible = |frame: &Draw| {
        frame
            .glyphs
            .iter()
            .filter(|g| !frame.covers(g))
            .cloned()
            .collect::<HashSet<Glyph>>()
    };
    for (frame, other) in [(a, b), (b, a)] {
        let changed = frame.private_against(other);
        for glyph in &changed {
            assert!(frame.covers(glyph), "{scene}: exposed {glyph:?}");
        }
        let runs = || {
            frame
                .glyphs
                .iter()
                .map(|g| g.text.as_ref())
                .collect::<HashSet<_>>()
        };
        for token in private {
            let glyph = changed
                .iter()
                .find(|g| g.text.contains(*token))
                .unwrap_or_else(|| panic!("{scene}: missing private {token} in {:?}", runs()));
            let mut broken = Draw {
                glyphs: Vec::new(),
                plates: frame.plates.clone(),
            };
            assert!(
                frame.plates.iter().enumerate().any(|(i, plate)| {
                    broken.plates.remove(i);
                    let leaked = !broken.covers(glyph);
                    broken.plates.insert(i, *plate);
                    leaked
                }),
                "{scene}: removing one plate did not expose {glyph:?}"
            );
        }
        for token in public {
            assert!(
                frame
                    .glyphs
                    .iter()
                    .any(|g| g.text.contains(*token) && !frame.covers(g)),
                "{scene}: hidden or missing public {token} in {:?}",
                runs()
            );
        }
    }
    assert_eq!(
        visible(a),
        visible(b),
        "{scene}: different unmasked pictures"
    );
}
