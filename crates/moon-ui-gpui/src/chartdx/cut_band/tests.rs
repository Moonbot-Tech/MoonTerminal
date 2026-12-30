use super::*;

impl ChartEngine {
    /// The band as the chart has it now.
    pub(crate) fn cut_band(&self) -> Option<CutBand> {
        self.state.borrow().cut_band.clone()
    }
}

/// A tenth of a pixel a millisecond, over the plot 100..500 by 50..250.
fn view() -> ChartViewGpu {
    ChartViewGpu {
        bounds: [100.0, 50.0, 400.0, 200.0],
        time_to_px: 0.1,
        view_time0: 0.0,
        price_to_px: 2.0,
        view_price0: 100.0,
        ..ChartViewGpu::default()
    }
}

fn band(from_ms: f64, to_ms: f64) -> CutBand {
    CutBand {
        core: 1,
        market: "SYNUSDT".into(),
        from_ms,
        to_ms,
    }
}

/// The whole height of the plot whatever the price is, cut to what the chart looks at. A band kept
/// at the prices the pointer passed would leave out the trades above and below it.
#[test]
fn the_band_is_a_stretch_of_time() {
    let rect = |from, to| {
        band(from, to)
            .rect(&view(), 0.0, [1.0; 4], 2.0)
            .map(|rect| rect.dst)
    };
    assert_eq!(rect(1_000.0, 2_000.0), Some([200.0, 50.0, 100.0, 200.0]));
    assert_eq!(rect(3_000.0, 9_000.0), Some([400.0, 50.0, 100.0, 200.0]));
    assert_eq!(rect(-9_000.0, -1_000.0), None);
}
