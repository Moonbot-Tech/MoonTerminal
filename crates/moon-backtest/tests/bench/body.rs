//! Reading a request body back into the crate's types: the encoder's independent other half.

use moon_backtest::request::{
    DelayUs, Delays, Market, Period, Role, Setup, Source, Tape, UnixUs, Variant, encode_batch,
    encode_history, encode_one,
};
use moon_market_record::candles::ChartCandle;
use moon_tape_model::tape::{Side, Tick};

/// A body taken apart.
pub struct Body {
    pub sources: Vec<Source>,
    /// The prints of each source of prints, in their order.
    pub prints: Vec<Vec<Tick>>,
    pub setup: Setup,
    pub variants: Vec<Variant>,
    /// Whether the variants came as a batch.
    pub batch: bool,
}

/// What is left to read.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (taken, rest) = self.0.split_at(n);
        self.0 = rest;
        taken
    }
    fn array<const N: usize>(&mut self) -> [u8; N] {
        self.take(N).try_into().unwrap()
    }
    fn u8(&mut self) -> u8 {
        self.array::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.array())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.array())
    }
    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.array())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.array())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.array())
    }
    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.array())
    }
    fn f64(&mut self) -> f64 {
        f64::from_le_bytes(self.array())
    }
    fn blob(&mut self) -> &'a [u8] {
        let n = self.u32();
        self.take(n as usize)
    }
    fn string(&mut self) -> String {
        let n = self.u16();
        String::from_utf8(self.take(n.into()).to_vec()).unwrap()
    }
    fn period(&mut self) -> Period {
        Period {
            from: UnixUs::from_us(self.i64()),
            to: UnixUs::from_us(self.i64()),
        }
    }
    fn delay(&mut self) -> DelayUs {
        DelayUs {
            min: self.u32(),
            max: self.u32(),
        }
    }
}

/// Rows of prints, as the terminal holds them: the side apart from the quantity.
fn ticks(bytes: &[u8]) -> Vec<Tick> {
    bytes
        .chunks_exact(16)
        .map(|row| {
            let mut row = Cursor(row);
            let (time_ms, price, qty) = (row.f64(), row.f32(), row.f32());
            Tick {
                time_ms,
                price,
                qty: qty.abs(),
                side: if qty < 0.0 { Side::Sell } else { Side::Buy },
            }
        })
        .collect()
}

/// Rows of values.
fn values(bytes: &[u8]) -> Vec<(f64, f32)> {
    bytes
        .chunks_exact(12)
        .map(|row| {
            let mut row = Cursor(row);
            (row.f64(), row.f32())
        })
        .collect()
}

impl Body {
    /// Take a body apart by the protocol's description.
    pub fn decode(bytes: &[u8]) -> Self {
        let mut b = Cursor(bytes);
        assert_eq!(b.u8(), 0, "the bench gives its sources");
        let mut prints = Vec::new();
        let sources = (0..b.u16())
            .map(|_| match (b.u8(), b.blob()) {
                (1, bytes) => Source::bin(bytes.to_vec()),
                (2, bytes) => {
                    prints.push(ticks(bytes));
                    Source::prints(&prints[prints.len() - 1])
                }
                (3, bytes) => Source::values(values(bytes)),
                (kind, _) => panic!("source kind {kind}"),
            })
            .collect();
        let (seed, warmup, trade) = (b.u64(), UnixUs::from_us(b.i64()), b.period());
        let (flags, timezone_minutes) = (b.u32(), b.i32());
        let (balance, maker_fee, taker_fee) = (b.f64(), b.f64(), b.f64());
        let delays = Delays {
            market: b.delay(),
            command: b.delay(),
            reply: b.delay(),
            private: b.delay(),
        };
        let (text, batch) = (flags & 8 != 0, flags & 16 != 0);
        let schema = (!text).then(|| b.blob().into());
        let count = if batch { b.u16() } else { 1 };
        let variants = (0..count)
            .map(|_| {
                let strategies = b.blob().to_vec();
                let active = (0..b.u16()).map(|_| b.u64()).collect();
                match &schema {
                    Some(schema) => {
                        Variant::binary(std::sync::Arc::clone(schema), strategies, active)
                    }
                    None => Variant::text(String::from_utf8(strategies).unwrap(), active),
                }
            })
            .collect();
        let mut markets: Vec<Market> = (0..b.u16())
            .map(|_| {
                let (symbol, venue, bits) = (b.string(), b.string(), b.u8());
                let bit = |at: u8| bits >> at & 1 == 1;
                Market {
                    symbol,
                    venue,
                    background: bit(0),
                    futures: bit(1),
                    inverse: bit(2),
                    amends_in_place: bit(3),
                    btc: bit(4),
                    isolated: bit(5),
                    price_step: b.f64(),
                    qty_step: b.f64(),
                    min_qty: b.f64(),
                    min_notional: b.f64(),
                    contract_size: b.f64(),
                    leverage: b.f64(),
                    candles: Vec::new(),
                }
            })
            .collect();
        let tapes = (0..b.u16())
            .map(|_| Tape {
                id: b.u64(),
                market: b.u16().into(),
                source: b.u16().into(),
                role: role(b.u8()),
                bin_zone_minutes: b.i32(),
                period: b.period(),
            })
            .collect();
        let options = (0..b.u16()).map(|_| (b.string(), b.string())).collect();
        if flags & 32 != 0 {
            for market in &mut markets {
                market.candles = (0..b.u16())
                    .map(|_| ChartCandle {
                        t_open_ms: b.i64() as f64,
                        open: b.f32(),
                        high: b.f32(),
                        low: b.f32(),
                        close: b.f32(),
                        volume: 0.0,
                        quote_volume: b.f32(),
                    })
                    .collect();
            }
        }
        assert!(b.0.is_empty(), "the bench has no outside events");
        Self {
            sources,
            prints,
            setup: Setup {
                seed,
                warmup,
                trade,
                events: flags & 1 == 0,
                delay_prints: flags & 2 != 0,
                exit_reasons: flags & 128 != 0,
                entry_snapshots: flags & 64 != 0,
                fixed_phase: flags & 4 != 0,
                timezone_minutes,
                balance,
                maker_fee,
                taker_fee,
                delays,
                markets,
                tapes,
                options,
            },
            variants,
            batch,
        }
    }

    /// Put it together again with the crate's encoder.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        encode_history(&mut out, &self.sources).expect("the history");
        out.extend(
            if self.batch {
                encode_batch(&self.setup, &self.variants.iter().collect::<Vec<_>>())
            } else {
                encode_one(&self.setup, &self.variants[0])
            }
            .expect("the conditions"),
        );
        out
    }
}

/// The role of a number.
fn role(code: u8) -> Role {
    [
        Role::Trades,
        Role::Bid,
        Role::Ask,
        Role::Mark,
        Role::Ticker,
        Role::Funding,
        Role::OpenInterest,
        Role::Liquidations,
        Role::MarketMakers,
        Role::ExchangeDelta1h,
        Role::ExchangeDelta24h,
    ][usize::from(code)]
}

/// Every body of the bench, taken apart and written again, is the same bytes.
#[test]
#[ignore = "needs MOON_BACKTEST_BENCH"]
fn encodes_the_bench_byte_for_byte() {
    let requests = crate::requests(".bin");
    let mut differ = Vec::new();
    for (name, bytes) in &requests {
        if Body::decode(bytes).encode() != *bytes {
            differ.push(name);
        }
    }
    println!("{} bodies, {} differ", requests.len(), differ.len());
    assert!(differ.is_empty(), "{differ:?}");
}
