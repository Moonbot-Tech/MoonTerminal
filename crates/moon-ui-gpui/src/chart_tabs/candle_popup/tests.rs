//! What opening a coin on a timeframe does to the candles of the chart it opens on.

use moon_core::config::auto_figures::TfId;
use moon_core::market::candles::{
    CANDLE_MODE_FILLED, CANDLE_MODE_OFF, CANDLE_MODE_OUTLINE, CandleViewCfg,
};

use super::{TFS, candles_of};

/// Every timeframe a mini chart may stand on is one the chart draws and its popup lights: the chart
/// takes a length it does not know for five minutes, so a coin clicked on a 15m chart would open on
/// 5m with no button lit.
#[test]
fn a_coin_opens_on_the_timeframe_of_the_chart_clicked() {
    for tf in TfId::ALL {
        let from = CandleViewCfg {
            tf_min: if tf == TfId::M1 { 5 } else { 1 },
            mode: CANDLE_MODE_OUTLINE,
            ..CandleViewCfg::default()
        };
        let cfg = candles_of(from, tf).expect("another timeframe");
        assert_eq!(cfg.tf_ms(), tf.ms(), "{tf:?}");
        assert_eq!(cfg.mode, CANDLE_MODE_OUTLINE, "{tf:?}: the look is his own");
        assert!(TFS.iter().any(|(min, _)| *min == cfg.tf_min), "{tf:?}");
        assert!(candles_of(cfg, tf).is_none(), "{tf:?}: nothing to write");
    }
}

/// A chart of trades alone gets its candles back, on its own timeframe too.
#[test]
fn a_timeframe_brings_switched_off_candles_back() {
    let off = CandleViewCfg {
        tf_min: 60,
        mode: CANDLE_MODE_OFF,
        ..CandleViewCfg::default()
    };
    let cfg = candles_of(off, TfId::H1).expect("the candles were off");
    assert_eq!((cfg.tf_min, cfg.mode), (60, CANDLE_MODE_FILLED));
}
