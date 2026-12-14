//! `--fixture triggers`: the chart bench plus three synthetic cores whose strategies are wired
//! together by trigger keys, for the Strategies window's trigger map.
//!
//! The chart half is `chart-ace` unchanged — the same copy, the same shift, the same figures — so
//! the bench opens on a chart like the default one. What it adds is cores to look at: `BB1`,
//! `BinF1` and `Gate1`, each reporting its own strategy list and answering a field edit the way a
//! live core does (`feed::synth::strategy_core`).
//!
//! Why generated rather than recorded: a recorded list (`MOON_SYNTH_CORE_STATE`, `strategies.sqlite`)
//! carries neither the core's editor sections nor its defaults — the recorder never stores a
//! schema — and the trigger map is read off exactly those: which keys a strategy sets, which it
//! waits on, and which are absent because they equal the default. The data is small and has to say
//! precisely which key repeats where, which a committed binary database would hide from review.
//!
//! The schema mirrors a live core's, section titles and field order included: the trigger section
//! is titled `Triggers  Master / Slave` (a core sends the doubled space), `MoonShot` shows no
//! `TriggerKey`, `MoonHook` has no `Short`, and only `TriggerSeconds` (60) and `SignalType`
//! (`DropsDetection`) carry a default — every other field's absence means its zero. Each strategy
//! stores only what differs from those, as a core does.
//!
//! Names are invented; no strategy here belongs to anybody.

use moonproto::{FieldValue, StrategyFieldType};

use crate::feed::SchemaFieldUi;
use crate::feed::synth::strategy_core::{CoreField, CoreKind, CoreSection, StrategyCore};

/// Fixture name on the command line.
pub const NAME: &str = "triggers";

/// The committed set the chart half is copied from.
pub(super) const CHART_SOURCE: &str = "chart-ace";

/// The bench's cores as `uid:name`. Uid 1 is the one `chart-ace`'s trades belong to, so `BB1`
/// keeps the chart's trade markers and figures.
pub const CORES: [(u64, &str); 3] = [(1, "BB1"), (2, "BinF1"), (3, "Gate1")];

/// The core's title of the trigger section, doubled space included.
pub const TRIGGER_SECTION: &str = "Triggers  Master / Slave";

/// Kind ordinals the bench uses (moonproto `StrategyKind`).
const DROPS: u8 = 2;
const PUMP: u8 = 5;
const MOON_SHOT: u8 = 6;
const MANUAL: u8 = 12;
const SPREAD: u8 = 18;
const MOON_HOOK: u8 = 20;

/// `SignalType` values the bench core lists, in a core's own spelling and order.
///
/// Only the kinds its schema describes. A live core lists every kind because it describes every
/// kind; offered here, a kind with no editor would store the name and leave the strategy where it
/// was, where a live core moves it.
const SIGNAL_TYPES: [&str; 6] = [
    "MoonHook",
    "DropsDetection",
    "MoonShot",
    "PumpsDetection",
    "Manual",
    "Spread",
];

/// `MOON_CONFIG_PLAINTEXT_CORES` for the bench, e.g. `1:BB1,2:BinF1,3:Gate1`.
pub fn plaintext_cores() -> String {
    CORES
        .iter()
        .map(|(uid, name)| format!("{uid}:{name}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// The strategies one bench core reports, or `None` for a uid that is not one of [`CORES`].
pub(crate) fn core(uid: u64) -> Option<StrategyCore> {
    let at = CORES.iter().position(|(core, _)| *core == uid)?;
    let mut core = StrategyCore::new(kinds());
    let mut next_id = uid * 1_000;
    for spec in strategies(at) {
        next_id += 1;
        let mut values: Vec<(&str, &str)> = vec![
            ("StrategyName", spec.name),
            ("SignalType", signal_type(spec.kind)),
        ];
        if spec.short {
            values.push(("Short", "YES"));
        }
        values.extend_from_slice(&spec.values);
        core.add(next_id, spec.kind, spec.folder, spec.checked, &values);
    }
    Some(core)
}

/// The core's `SignalType` spelling of a kind.
fn signal_type(kind: u8) -> &'static str {
    match kind {
        DROPS => "DropsDetection",
        PUMP => "PumpsDetection",
        MOON_SHOT => "MoonShot",
        MANUAL => "Manual",
        SPREAD => "Spread",
        _ => "MoonHook",
    }
}

/// The schema every bench core sends: the kinds its strategies use.
fn kinds() -> Vec<CoreKind> {
    [
        (DROPS, "DropsDetection"),
        (PUMP, "PumpsDetection"),
        (MOON_SHOT, "MoonShot"),
        (MANUAL, "Manual"),
        (SPREAD, "Spread"),
        (MOON_HOOK, "MoonHook"),
    ]
    .into_iter()
    .map(|(ordinal, name)| CoreKind {
        ordinal,
        name,
        sections: sections(ordinal),
    })
    .collect()
}

/// One kind's editor: `Main`, the trigger section, and `Buy conditions` where the kind has `Short`.
fn sections(ordinal: u8) -> Vec<CoreSection> {
    let main = CoreSection {
        title: "Main",
        fields: vec![
            text("StrategyName"),
            text("Comment"),
            CoreField {
                name: "SignalType",
                ty: StrategyFieldType::String,
                ui: SchemaFieldUi::Combo,
                picklist: &SIGNAL_TYPES,
                default: Some(FieldValue::String("DropsDetection".to_string())),
            },
        ],
    };
    let mut triggers = Vec::new();
    // A MoonShot keys only its buy: a core's MoonShot editor has no TriggerKey at all.
    if ordinal != MOON_SHOT {
        triggers.push(int("TriggerKey"));
    }
    triggers.extend([
        int("TriggerKeyBuy"),
        int("TriggerKeyProfit"),
        int("TriggerKeyLoss"),
        flag("ActiveTrigger"),
        flag("ClearTriggersBelow"),
        flag("ClearTriggersAbove"),
        text("ClearTriggerKeys"),
        flag("TriggerAllMarkets"),
        text("TriggerByKey"),
        flag("TriggerByAllKeys"),
        CoreField {
            default: Some(FieldValue::Int32(60)),
            ..int("TriggerSeconds")
        },
        text("TriggerKeysBL"),
        int("TriggerSecondsBL"),
        text("SellByTriggerBL"),
        flag("CancelByTriggerBL"),
    ]);
    let mut sections = vec![
        main,
        CoreSection {
            title: TRIGGER_SECTION,
            fields: triggers,
        },
    ];
    if ordinal != MOON_HOOK {
        sections.push(CoreSection {
            title: "Buy conditions",
            fields: vec![flag("Short")],
        });
    }
    sections
}

/// A text field with no default.
fn text(name: &'static str) -> CoreField {
    plain(name, StrategyFieldType::String, SchemaFieldUi::Edit)
}

/// An `Int32` field with no default.
fn int(name: &'static str) -> CoreField {
    plain(name, StrategyFieldType::Int32, SchemaFieldUi::Edit)
}

/// A checkbox with no default.
fn flag(name: &'static str) -> CoreField {
    plain(name, StrategyFieldType::Bool, SchemaFieldUi::Checkbox)
}

fn plain(name: &'static str, ty: StrategyFieldType, ui: SchemaFieldUi) -> CoreField {
    CoreField {
        name,
        ty,
        ui,
        picklist: &[],
        default: None,
    }
}

/// One bench strategy before it is stored.
struct Spec {
    name: &'static str,
    kind: u8,
    short: bool,
    folder: &'static str,
    checked: bool,
    values: Vec<(&'static str, &'static str)>,
}

/// Folder names of the bundles.
const CASCADE: &str = "Связка 1 · каскад";
const PROFIT_LOSS: &str = "Связка 2 · профит / убыток";
const CONVEYOR: &str = "Связка 5 · конвейер";

/// The strategies of the core at `at` in [`CORES`].
///
/// `BB1` holds every bundle with `Stop-Crane` unchecked; `BinF1` bundles 1 and 2 with `Chaser`
/// unchecked; `Gate1` bundles 1 and 5 with three mistakes a trigger map has to show: a
/// `Fast-Scalper` that waits on key 10 but sets no key of its own, a `Hedge` whose sell-blacklist
/// names a key no strategy sets (74), and a `Reinvest` whose sell list carries a seconds suffix, which MoonDoc
/// allows only in a key list.
fn strategies(at: usize) -> Vec<Spec> {
    let bb1 = at == 0;
    let binf1 = at == 1;
    let gate1 = at == 2;
    let mut out = Vec::new();

    // Bundle 1: a cascade, each stage arming the next and clearing the keys below it.
    out.push(spec(
        "Cascade-Master",
        PUMP,
        CASCADE,
        &[("TriggerKey", "10"), ("ClearTriggersBelow", "YES")],
    ));
    let mut scalper = spec(
        "Fast-Scalper",
        MOON_HOOK,
        CASCADE,
        &[
            ("TriggerByKey", "10=30"),
            ("TriggerKey", "20"),
            ("ClearTriggersBelow", "YES"),
            ("ActiveTrigger", "YES"),
        ],
    );
    if gate1 {
        scalper.values.retain(|(name, _)| *name != "TriggerKey");
    }
    out.push(scalper);
    let mut chaser = spec("Chaser", DROPS, CASCADE, &[("TriggerByKey", "20=120")]);
    chaser.checked = !binf1;
    out.push(chaser);

    // Bundle 2: one master closing on profit or loss, two followers each blacklisting the other.
    if bb1 || binf1 {
        out.push(spec(
            "Close-Master",
            MANUAL,
            PROFIT_LOSS,
            &[
                ("TriggerKeyProfit", "30"),
                ("TriggerKeyLoss", "31"),
                ("TriggerAllMarkets", "YES"),
            ],
        ));
        out.push(spec(
            "Boost-Profit",
            MOON_HOOK,
            PROFIT_LOSS,
            &[
                ("TriggerByKey", "30=180"),
                ("TriggerKeysBL", "31"),
                ("TriggerSecondsBL", "600"),
                ("SellByTriggerBL", "31"),
                ("CancelByTriggerBL", "YES"),
            ],
        ));
        let mut pullback = spec(
            "Pullback-Loss",
            DROPS,
            PROFIT_LOSS,
            &[
                ("TriggerByKey", "31=60"),
                ("TriggerKeysBL", "30"),
                ("TriggerSecondsBL", "300"),
                ("SellByTriggerBL", "30"),
                ("CancelByTriggerBL", "YES"),
            ],
        );
        pullback.short = true;
        out.push(pullback);
    }

    // Bundle 5: a conveyor — scan, buy, then reinvest or hedge, with an emergency stop over all.
    if bb1 || gate1 {
        out.push(spec("Scanner", PUMP, CONVEYOR, &[("TriggerKey", "70")]));
        out.push(spec(
            "Buyer",
            MOON_HOOK,
            CONVEYOR,
            &[
                ("TriggerByKey", "70"),
                ("TriggerSeconds", "45"),
                ("TriggerKeyProfit", "71"),
                ("TriggerKeyLoss", "72"),
                ("ActiveTrigger", "YES"),
            ],
        ));
        out.push(spec(
            "Reinvest",
            MOON_HOOK,
            CONVEYOR,
            &[
                ("TriggerByKey", "71=240"),
                ("TriggerKeysBL", "72"),
                ("TriggerSecondsBL", "600"),
                ("SellByTriggerBL", if gate1 { "72=60" } else { "72" }),
            ],
        ));
        let mut hedge = spec(
            "Hedge",
            DROPS,
            CONVEYOR,
            &[
                ("TriggerByKey", "72=120"),
                ("TriggerKeysBL", "71"),
                ("TriggerSecondsBL", "600"),
                ("SellByTriggerBL", if gate1 { "71 74" } else { "71" }),
            ],
        );
        hedge.short = true;
        out.push(hedge);
        let mut crane = spec(
            "Stop-Crane",
            PUMP,
            CONVEYOR,
            &[
                ("TriggerKey", "73"),
                ("TriggerAllMarkets", "YES"),
                ("ClearTriggersBelow", "YES"),
                ("ClearTriggersAbove", "YES"),
            ],
        );
        crane.checked = !bb1;
        out.push(crane);
        out.push(spec(
            "Liquidate",
            MANUAL,
            CONVEYOR,
            &[
                ("TriggerByKey", "73=10"),
                ("TriggerKeysBL", "70 71 72 73=60"),
                ("SellByTriggerBL", "70 71 72 73"),
            ],
        ));
    }

    if bb1 {
        out.push(spec(
            "Hook-Drop_S_Vol",
            MOON_HOOK,
            "Hook-Drop",
            &[
                ("TriggerKey", "101"),
                ("TriggerKeysBL", "101"),
                ("TriggerSecondsBL", "300"),
            ],
        ));
        out.push(spec(
            "Hook-Drop_S_Rb",
            MOON_HOOK,
            "Hook-Drop",
            &[("TriggerKeysBL", "101"), ("TriggerSecondsBL", "300")],
        ));
        out.push(spec(
            "Shot-CUTOFF-L",
            MOON_SHOT,
            "Shot",
            &[("TriggerKeyBuy", "11"), ("TriggerByKey", "100")],
        ));
        let mut short_shot = spec(
            "Shot-CUTOFF-S",
            MOON_SHOT,
            "Shot",
            &[("TriggerKeyBuy", "12"), ("TriggerByKey", "100")],
        );
        short_shot.short = true;
        out.push(short_shot);
        out.push(spec(
            "News-Rider",
            PUMP,
            "News",
            &[("TriggerByKey", "201=300")],
        ));
    }

    // Strategies no trigger touches, at the root of the tree.
    out.push(spec("Spread-Plain", SPREAD, "", &[]));
    out.push(spec("Pump-Plain", PUMP, "", &[]));
    out
}

/// A checked long strategy.
fn spec(
    name: &'static str,
    kind: u8,
    folder: &'static str,
    values: &[(&'static str, &'static str)],
) -> Spec {
    Spec {
        name,
        kind,
        short: false,
        folder,
        checked: true,
        values: values.to_vec(),
    }
}

#[cfg(test)]
mod tests;
