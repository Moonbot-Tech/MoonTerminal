use super::render::bounds_scissor;
use super::*;

fn crosses(side: u32, from_ms: f32, n: usize) -> Vec<ChartCross> {
    (0..n)
        .map(|i| ChartCross {
            time_rel: from_ms + i as f32,
            price: 1.0,
            side,
            qty: 1.0,
        })
        .collect()
}

/// A layer whose cross buffer already exists and holds everything it was handed: the state of
/// any frame after the first one.
fn uploaded_layers(capacity: usize) -> WgpuLayers {
    let mut layers = WgpuLayers::new();
    layers.set_combo_capacity(capacity, capacity);
    layers.reset_combo(crosses(0, 0.0, 4));
    layers.combo_buffers_dirty = false;
    layers.combo_upload_whole = false;
    layers
}

/// A pane at or past the target's edge — a window dragged larger on X11 while MoonUI still
/// draws into the old, smaller surface — must give a one-pixel scissor inside the target
/// instead of panicking in `f32::clamp` or reaching past the target, which wgpu rejects.
#[test]
fn scissor_for_a_pane_past_the_target_edge_stays_inside_it() {
    let (l, t, w, h) = bounds_scissor([1700.0, 950.0, 300.0, 200.0], 1680, 945);
    assert_eq!((l, t, w, h), (1679, 944, 1, 1));
    let (l, t, w, h) = bounds_scissor([1680.0, 0.0, 0.0, 945.0], 1680, 945);
    assert_eq!((l, w), (1679, 1));
    assert_eq!((t, h), (0, 945));
}

/// A pane inside the target keeps its own rect, with the far edge cut at the target's.
#[test]
fn scissor_inside_the_target_keeps_the_pane_and_cuts_at_the_edge() {
    assert_eq!(
        bounds_scissor([10.4, 20.6, 100.2, 50.0], 1680, 945),
        (10, 20, 101, 51)
    );
    assert_eq!(
        bounds_scissor([1600.0, 900.0, 300.0, 200.0], 1680, 945),
        (1600, 900, 80, 45)
    );
}

/// A full reload writes the trades and then appends the liquidations without evicting
/// (#1343). The liquidation append pushes its own slots as dirty ranges; the upload must still
/// copy the whole ring, or the reloaded trades never reach the GPU buffer while the
/// liquidations do.
#[test]
fn reload_then_liquidation_append_still_uploads_whole_ring() {
    let mut layers = uploaded_layers(100);
    layers.reset_combo(crosses(0, 0.0, 50));
    layers.append_combo(&crosses(2, 10.0, 3));
    assert!(!layers.combo_dirty_ranges.is_empty());
    assert!(!layers.cross_upload_is_partial());
}

/// A live append after an upload stays an incremental copy of the appended slots.
#[test]
fn live_append_after_upload_stays_partial() {
    let mut layers = uploaded_layers(100);
    layers.append_combo(&crosses(0, 10.0, 3));
    assert_eq!(layers.combo_dirty_ranges, vec![(4, 3)]);
    assert!(layers.cross_upload_is_partial());
}
