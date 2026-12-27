use super::*;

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

#[test]
fn a_plot_beyond_the_gutter_and_its_visible_volume_strip_have_separate_clips() {
    let mut view = ChartViewGpu {
        bounds: [820.0, 10.0, 300.0, 200.0],
        ..Default::default()
    };
    let book = ChartViewGpu::default();
    assert_eq!(scissor_rect(&view, &book, 800, 500), (799, 10, 1, 200));
    let zone = [740.0, 10.0, 30.0, 200.0];
    assert_eq!(
        blit_scissor(&view, &book, zone, 800, 500),
        (740, 10, 60, 200)
    );
    view.bounds[0] = -310.0;
    assert_eq!(scissor_rect(&view, &book, 800, 500), (0, 10, 1, 200));
}
