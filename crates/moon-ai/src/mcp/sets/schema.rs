//! The tools' descriptions and arguments.

use moon_core::market::cut::{AROUND_MAX_MIN, WITHIN_MAX_S};
use serde_json::{Value, json};

use super::{CUT, DOWNLOAD, EDIT, IMPORT, LIST, MAX_ROWS};

/// Markets of one download, files of one import.
pub(super) const MAX_MARKETS: usize = 200;
const MAX_FILES: usize = 50;

/// The schema of a set's id.
pub(in crate::mcp) fn id_schema() -> Value {
    json!({"type":"integer","minimum":1,"maximum":9007199254740991_i64})
}

/// A tool: its name, description, arguments, those of them it needs, and whether it only reads.
type Told = (
    &'static str,
    &'static str,
    Value,
    &'static [&'static str],
    bool,
);

/// The tools' descriptions and argument schemas.
pub(in crate::mcp) fn schemas(core: &Value, offset: &Value) -> [Told; 5] {
    let ms = json!({"type":"integer","minimum":0,"maximum":9007199254740991_i64});
    let id = id_schema();
    let name = json!({"type":"string","minLength":1,"maxLength":120});
    let text = json!({"type":"string","minLength":1,"maxLength":128});
    let object = |properties: Value| json!({"type":"object","properties":properties,"additionalProperties":false});
    let bound = json!({"type":"number","exclusiveMinimum":0});
    let bounds = object(json!({"from":bound,"to":bound}));
    let minutes = json!({"type":"integer","minimum":0,"maximum":AROUND_MAX_MIN});
    let conditions = object(json!({
        "shot":object(json!({"down":bounds,"up":bounds,"within_s":{"type":"integer","minimum":1,"maximum":WITHIN_MAX_S}})),
        "range":object(json!({"moved":bounds,"over":{"enum":["Min1","Min5","Min15","Hour1"]}})),
        "turnover":object(json!({"traded":bounds,"over":{"enum":["Min1","Min5","Hour1","Day1"]}})),
        "burst":{"type":"number","exclusiveMinimum":0},
        "before_min":minutes,"after_min":minutes,"shortest_min":minutes}));
    let clock = json!({"type":"integer","minimum":-840,"maximum":840});
    let mut market = object(json!({"exchange":text,"market":text}));
    market["required"] = json!(["exchange", "market"]);
    let rule = object(json!({
        "exchanges":{"type":"array","maxItems":50,"items":text},
        "kinds":{"type":"array","maxItems":100,"items":{"type":"integer","minimum":0,"maximum":255}},
        "coin":{"type":"string","maxLength":64},"whole":{"type":"boolean"},
        "off":{"type":"array","maxItems":500,"items":market}}));
    let stretches = json!({"type":"array","minItems":1,"maxItems":500,"items":{"type":"object",
        "properties":{"exchange":text,"market":text,"from_ms":ms,"to_ms":ms},
        "required":["exchange","market","from_ms","to_ms"],"additionalProperties":false}});
    [
        (
            LIST,
            "MoonTerminal only: list the Backtest page's saved sets of tapes, the downloads into them, the size of the tape file and how the last cleaning went. With set, page through one collection's stretches, or read one rule whole. MoonStation has no sets.",
            json!({"set":id,"offset":offset,"limit":{"type":"integer","minimum":1,"maximum":MAX_ROWS}}),
            &[],
            true,
        ),
        (
            EDIT,
            "MoonTerminal only: change the saved sets of tapes. op=create makes a collection from stretches (exchange as backtest_sets spells it, native market, inclusive UTC bounds) or a rule, a condition over the recorded tapes (exchanges, kinds: ordinals of strategies that fired there, coin: a part of its name, whole: only with every candle a run looks back on, off: markets left out). A rule is written whole: what change_rule omits is empty after it. op=add puts stretches into a collection; change_rule, rename, delete and restore do what they say. Deleting a set deletes neither prints nor candles. Ask the user before deleting a set you did not make.",
            json!({"op":{"enum":["create","add","change_rule","rename","delete","restore"]},"set":id,"name":name,"stretches":stretches,"rule":rule}),
            &["op"],
            false,
        ),
        (
            CUT,
            "MoonTerminal only: find the parts of a collection worth keeping by conditions on price and volume, and with save_as save them as a new collection. Answers a handle: poll search_read. A moment is a trade where any movement asked for holds together with every volume condition: shot (per cent away from the highest price of the last within_s seconds, down, or the lowest, up), range (how far apart the prices of the window are, per cent), turnover (in the quote currency), burst (the last minute's turnover in average minutes of the hour before). before_min and after_min (default 10 and 30) are kept around it. Without save_as and drop_rest it only counts. drop_rest=true takes the rest out of the source collection itself and has MoonTerminal delete every print and candle that no collection and no trade needs, those of deleted sets among them: that cannot be undone, so tell the user what the count came to and ask first.",
            json!({"set":id,"conditions":conditions.clone(),"save_as":name,"drop_rest":{"type":"boolean"}}),
            &["set", "conditions"],
            false,
        ),
        (
            IMPORT,
            "MoonTerminal only: put tape files, a Moonbot .bin or .zip on this computer, into MoonTerminal's tape file and a collection. Answers a handle: poll search_read. First call with files alone: it looks inside, writes nothing, and tells each item's market, times, and the exchange and clock where the file says them. Then call again with set, or name for a new collection, and the answers for what the files do not say. Give whole paths; network shares are refused.",
            json!({"files":{"type":"array","minItems":1,"maxItems":MAX_FILES,"items":{"type":"string","minLength":1,"maxLength":1024}},
                "set":id,"name":name,"exchange":text,"clock_minutes":clock,
                "answers":{"type":"array","maxItems":1000,"items":{"type":"object","properties":{
                    "item":{"type":"integer","minimum":0,"maximum":1_000_000},"exchange":text,"clock_minutes":clock},
                    "required":["item"],"additionalProperties":false}}}),
            &["files"],
            false,
        ),
        (
            DOWNLOAD,
            "MoonTerminal only: download past trades of an exchange into a collection. op=estimate says how much it would take and whether it fits, by a handle read with search_read; do it first and tell the user. op=start begins the job, into set or a new collection called name; with conditions (as for backtest_set_cut) only the matching parts are kept. pause, resume and stop take job. The requests leave from this computer to the public archives and API of the core's exchange, and the prints are stored in MoonTerminal's tape file. Give native market names. Candles before the tapes are fetched too.",
            json!({"op":{"enum":["estimate","start","pause","resume","stop"]},"job":id,"core":core,
                "markets":{"type":"array","minItems":1,"maxItems":MAX_MARKETS,"uniqueItems":true,"items":text},
                "from_ms":ms,"to_ms":ms,"conditions":conditions,"set":id,"name":name}),
            &["op"],
            false,
        ),
    ]
}
