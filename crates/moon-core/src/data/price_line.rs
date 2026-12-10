//! GPU-side price-line point format for chart rendering.

pub use moon_market_record::ids::PRICE_LINE_GAP;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PriceLinePoint {
    pub time_rel_ms: f32,
    pub price: f32,
}

impl PriceLinePoint {
    /// Whether this point is a [`PRICE_LINE_GAP`] rather than a price.
    pub fn is_gap(&self) -> bool {
        self.price < 0.0
    }
}
