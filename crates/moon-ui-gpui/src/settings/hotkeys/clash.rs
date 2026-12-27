//! Who else answers this binding, which of them fires, and which therefore never does.
//!
//! The module reads two orders that live elsewhere, and it is worth saying why it reads them
//! rather than keeping a rule of its own. The first version guessed: it assumed the built-in keys
//! sat below every configurable slot. That is true of eight of them and false of the other thirty,
//! so the page told traders that Panic Sell on Escape would take Escape away, when Panic Sell on
//! Escape in fact never fires at all. A caption that is confidently backwards is worse than no
//! caption. The keyboard order is now the dispatcher's own list; the mouse order is still a
//! transcription, pinned by a test that reads the handlers' source.
//!
//! - **Keyboard.** `hotkeys::DISPATCH` is the list `resolve_binding` walks, built-ins included, and
//!   this module reads it directly — it used to be transcribed here and pinned by a test that read
//!   the dispatcher's source. The dispatcher returns on the first match, so the first holder of a
//!   keystroke fires and every later holder is dead — whatever either of them acts on. That is why
//!   the keyboard half needs no scope reasoning at all.
//! - **Mouse.** Each button's handler in `panels::chart::render_input` offers a press to its layers
//!   in a fixed order, and the order DIFFERS between buttons: the right button offers placement
//!   LAST, under both context menus, where the left and middle buttons offer it above the move
//!   layer. [`button_layers`] is that order, and it includes the layers this page has no row for —
//!   figure drawing, the figure menu, the order menu, the X-scale sync. This half was guessed too,
//!   and the guess said the right button placed nothing at all — a red "will not fire" on a gesture
//!   that opens a live position.
//! - **Within one layer** the order is a third thing again, and [`same_layer_rank`] is it: placement
//!   asks in `GestureSlot::OWN` order, the key halves in `GestureSlot::all` order, the move rows in
//!   `MoveKindSlot::DISPATCH` order — all read off the lists the dispatchers walk, not copied. The
//!   move layer alone does not stop at its first match: a claiming row keeps the press only when
//!   its leg holds an order, so two move rows on different orders pass the press between them
//!   ([`move_rows_take_turns`]) and neither is dead.
//!
//! - **Single and double.** A modifier click answers at any click count, so Ctrl+Left fires on the
//!   first press of a Ctrl double click AND on its second (`MouseGestureBinding::single_twin`). A
//!   double-click row and its single twin on another row are therefore two gestures that share
//!   presses: the double's first click always performs the single row, and its second goes to
//!   whichever of the two the layer order offers it to first — exactly as if both held one gesture.
//!   [`Clashes::mouse`] reads the twin's rows for that second press and names the first-click row
//!   outright, because a double click that also moves a take profit is not visible from either row.
//!
//! A layer that answers only in a mode or over an object — drawing while a tool is armed, a context
//! menu over its object — does not kill what sits below it: the press falls through everywhere the
//! condition does not hold. Those two coexist, and the caption says so rather than crying wolf.
//!
//! Nothing here forbids anything. Every clash is reported and every binding stays storable.

use std::collections::HashMap;

use moon_core::config::{
    GestureSlot, HotkeysConfig, KeySlot, MouseGestureBinding, MoveKindSlot, RulerDrag,
};
use rust_i18n::t;

use crate::hotkeys::{BindingId, Builtin, DISPATCH, HotkeyAction, Step, binding_id};

use super::pull_gestures::{GestureTarget, target_label};
use super::registry::{self, Row};

/// How badly the other holder gets in this row's way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Severity {
    /// This row still fires; something else answers the same binding beside or below it.
    Shares,
    /// This row never fires: something above it takes the press first.
    Shadowed,
    /// This row fires on plain typing: a bare letter or digit, which Moonbot refuses and this
    /// page allows with a warning. Not a rival at all — the danger is the user's own keyboard.
    Bare,
}

/// One row's caption.
#[derive(Clone, Debug)]
pub(super) struct Clash {
    pub severity: Severity,
    /// Already localized — the row only has to print it.
    pub text: String,
}

/// A layer of one mouse button's handler: a row of this page, or something the chart does that has
/// no row here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Layer {
    /// Arms and extends a figure — only while a drawing tool is selected.
    Draw,
    /// Deletes the figure under the pointer — only over a figure.
    FigDelete,
    /// The percent ruler — only on the chart plot, and only for its configured modifier.
    Ruler,
    /// Performs a keyboard slot's action from its click half. Offered right after the figure
    /// layer on every button, before placement: a bound action is the user's own choice, and the
    /// two collide on the page's captions rather than by one silently winning.
    Action,
    /// Places an order. Offered by every button, but LAST on the right, under both menus.
    Place,
    /// Moves a side's orders onto the clicked price.
    Move,
    /// The figure's context menu — only over a figure.
    FigMenu,
    /// The order's context menu — only over an order line.
    OrderMenu,
    /// Syncs the X scale across the window.
    XScale,
}

impl Layer {
    /// Whether the layer answers every press it is offered, or only in a mode or over an object.
    ///
    /// A conditional layer does not kill what sits below it: the press falls through wherever its
    /// condition does not hold, so both live.
    ///
    /// The degenerate form of a question that wants a SET: "everywhere" and "somewhere" are the two
    /// ends of "on which surfaces", and a boolean cannot say that the somewhere of the layer above is
    /// the same somewhere as the row below — which is the one case a conditional layer does kill, and
    /// why [`dead_fig_delete_gesture`] exists as a list beside it. `meta::Scope` is the set.
    fn unconditional(self) -> bool {
        matches!(self, Self::Action | Self::Place | Self::Move | Self::XScale)
    }

    /// The locale key naming a layer that owns no row on this page, or `None` for one that does.
    fn layer_name(self) -> Option<&'static str> {
        Some(match self {
            Self::Draw => "hotkeys.clash.layer.draw",
            Self::FigMenu => "hotkeys.clash.layer.fig_menu",
            Self::OrderMenu => "hotkeys.clash.layer.order_menu",
            Self::XScale => "hotkeys.clash.layer.x_scale",
            Self::Ruler => "hotkeys.clash.layer.ruler",
            Self::FigDelete | Self::Action | Self::Place | Self::Move => return None,
        })
    }
}

/// The layers one button's handler offers a press to, in its order.
///
/// Transcribed from `panels::chart::render_input`, whose order is itself pinned by
/// `panels::chart::tests`. The right button is the one that surprises: placement sits LAST there,
/// under both context menus, so a right-button placement gesture works — but only where no menu
/// claims the press first. The earlier reading, that the right button places nothing at all, put a
/// red "will not fire" on a gesture that opens a live position: `mouse_down_right` really does
/// reach `try_place_order_click`.
fn button_layers(gesture: MouseGestureBinding) -> &'static [Layer] {
    use MouseGestureBinding as G;
    match gesture {
        G::None => &[],
        G::LeftDouble
        | G::LeftCtrl
        | G::LeftShift
        | G::LeftAlt
        | G::LeftCtrlDouble
        | G::LeftShiftDouble
        | G::LeftAltDouble => &[
            Layer::Draw,
            Layer::FigDelete,
            Layer::Action,
            Layer::Place,
            Layer::Move,
            Layer::Ruler,
        ],
        G::Middle | G::MiddleCtrl | G::MiddleShift | G::MiddleAlt => &[
            Layer::FigDelete,
            Layer::Action,
            Layer::Place,
            Layer::Move,
            Layer::XScale,
        ],
        G::RightDouble | G::RightCtrl | G::RightShift | G::RightAlt => &[
            Layer::FigDelete,
            Layer::Action,
            Layer::FigMenu,
            Layer::Move,
            Layer::OrderMenu,
            Layer::Place,
        ],
        // `mouse_down_side`: the middle button's layers without its X-scale sync.
        G::Mouse4 | G::Mouse5 => &[Layer::FigDelete, Layer::Action, Layer::Place, Layer::Move],
    }
}

/// Which layer a row belongs to.
fn slot_layer(slot: GestureSlot) -> Layer {
    match slot {
        GestureSlot::FigDelete => Layer::FigDelete,
        GestureSlot::ForKey(_) => Layer::Action,
        own if own.placement().is_some() => Layer::Place,
        _ => Layer::Move,
    }
}

/// Whether a rowless chart layer actually answers THIS gesture.
///
/// Drawing is claimed for both Ctrl-left gestures, and the DOUBLE one needs saying: a Ctrl double
/// click is two presses, and only the second carries `click_count == 2`. Press one reaches
/// `try_fig_click` like any single Ctrl press and grabs the figure under the pointer; press two
/// skips the drawing layer (`mouse_down_left` gates it on `e.click_count <= 1 || starting_band`) and
/// reaches the rows below. So a row bound to the double gesture SHARES the sequence with drawing
/// rather than losing it — which is what the caption says, and why this arm covers both.
///
/// The X-scale sync is Shift+Middle alone. Both context menus answer any press of their button over
/// their object. The ruler answers a left press of its configured modifier at any click count.
fn ownerless_layer(gesture: MouseGestureBinding, layer: Layer, ruler: RulerDrag) -> bool {
    use MouseGestureBinding as G;
    match layer {
        Layer::Draw => matches!(gesture, G::LeftCtrl | G::LeftCtrlDouble),
        Layer::XScale => gesture == G::MiddleShift,
        Layer::Ruler => match ruler {
            RulerDrag::None => false,
            RulerDrag::Shift => matches!(gesture, G::LeftShift | G::LeftShiftDouble),
            RulerDrag::Alt => matches!(gesture, G::LeftAlt | G::LeftAltDouble),
            RulerDrag::Ctrl => matches!(gesture, G::LeftCtrl | G::LeftCtrlDouble),
        },
        Layer::FigMenu | Layer::OrderMenu => true,
        Layer::FigDelete | Layer::Action | Layer::Place | Layer::Move => false,
    }
}

/// One holder of a keystroke: a row of this page, or a built-in that owns it.
#[derive(Clone, Copy)]
enum Holder {
    Slot(KeySlot),
    Builtin(Builtin),
}

impl Holder {
    fn label(self) -> String {
        match self {
            Self::Slot(slot) => registry::key_title(slot),
            Self::Builtin(builtin) => t!(builtin.name).to_string(),
        }
    }
}

/// Who holds what, built once per group render.
pub(super) struct Clashes {
    /// Keystroke -> its holders in `hotkeys::DISPATCH` order; the first of them is the one that
    /// fires.
    keys: HashMap<BindingId, Vec<Holder>>,
    /// Gesture -> the rows holding it. A move row whose kind is `None` is left out: the dispatcher
    /// steps past such a row rather than letting it silence the next one.
    gestures: HashMap<MouseGestureBinding, Vec<GestureSlot>>,
    /// Every gesture slot in dispatch order, built once: `same_layer_rank` reads positions off it
    /// for every rival of every row, and building the list per rival made one render of the page
    /// quadratic in its own length.
    order: Vec<GestureSlot>,
    /// The ruler's modifier, which decides whether its layer claims a left gesture at all.
    ruler: RulerDrag,
}

impl Clashes {
    pub(super) fn build(hotkeys: &HotkeysConfig) -> Self {
        let mut keys: HashMap<BindingId, Vec<Holder>> = HashMap::new();
        for step in DISPATCH {
            match step {
                Step::Slot(slot) => {
                    if let Some(id) = binding_id(hotkeys.key(*slot)) {
                        keys.entry(id).or_default().push(Holder::Slot(*slot));
                    }
                }
                Step::Builtin(builtin) => {
                    for raw in builtin.strokes {
                        if let Some(id) = binding_id(raw) {
                            keys.entry(id).or_default().push(Holder::Builtin(*builtin));
                        }
                    }
                }
            }
        }
        let mut gestures: HashMap<MouseGestureBinding, Vec<GestureSlot>> = HashMap::new();
        let order = GestureSlot::all();
        for slot in &order {
            if let Some(gesture) = hotkeys.firing_gesture(*slot) {
                gestures.entry(gesture).or_default().push(*slot);
            }
        }
        Self {
            keys,
            gestures,
            order,
            ruler: hotkeys.ruler_drag,
        }
    }

    /// The caption for one keyboard row.
    ///
    /// Direction is the whole point: the row that resolves FIRST is told what it is taking, and the
    /// rows below it are told they are dead. Handing both the same sentence — which is what the
    /// first version did — is how a working binding gets reported as broken.
    pub(super) fn key(&self, hotkeys: &HotkeysConfig, slot: KeySlot) -> Option<Clash> {
        let id = binding_id(hotkeys.key(slot))?;
        let holders = self.keys.get(&id)?;
        if holders.len() < 2 {
            return None;
        }
        let mine = holders.iter().position(|h| match h {
            Holder::Slot(other) => *other == slot,
            Holder::Builtin(_) => false,
        })?;
        if mine == 0 {
            let losers: Vec<String> = holders[1..]
                .iter()
                .filter(|other| !documented_fallback(slot, **other))
                .map(|h| h.label())
                .collect();
            if losers.is_empty() {
                return None;
            }
            return Some(Clash {
                severity: Severity::Shares,
                text: t!("hotkeys.clash.wins_key", rows = losers.join(", ")).to_string(),
            });
        }
        Some(Clash {
            severity: Severity::Shadowed,
            text: t!("hotkeys.clash.key", rows = holders[0].label()).to_string(),
        })
    }

    /// The captions for one gesture row, in the order they should be printed.
    ///
    /// A list rather than one line: a row can both TAKE its binding from a row below it and SHARE
    /// it with a layer that only answers over an object, and those are two different sentences
    /// about two different rivals. `table_row` prints one line per entry.
    ///
    /// The single/double twin (see the module header) adds its own sentences. A DOUBLE row whose
    /// second click the twin takes too never fires; one that keeps its second click is told which
    /// row its first click also performs. A SINGLE row is told where the second click of a double
    /// goes, or that it takes that click from the double row.
    pub(super) fn mouse(&self, hotkeys: &HotkeysConfig, slot: GestureSlot) -> Vec<Clash> {
        // Nothing this row dispatches, nothing to caption. The index above uses the same reading, so
        // the two cannot disagree about which rows are even in the running — and they used to: a
        // caption was once handed to a row whose Move kind is `None`, telling it that it was taking
        // the binding from the row that is in fact the only one firing.
        let Some(gesture) = hotkeys.firing_gesture(slot) else {
            return Vec::new();
        };
        let label = |other: GestureSlot| target_label(GestureTarget::Gesture(other));
        // Two values of the figure-delete dropdown never fire and no layer ORDER says so, so the
        // walk below cannot find them; seeded here and emitted by the same tail as every other kill.
        let mut kills = dead_fig_delete_kills(slot, gesture);
        let exact = self.contest(hotkeys, slot, gesture, self.rows(gesture), true);
        kills.extend(exact.kills);
        let wins = exact.wins;
        let mut turns = exact.turns;
        let beside = exact.beside;
        // The twin's rows, contested for the second press of a double click.
        let mut double_kills: Vec<String> = Vec::new();
        let mut double_wins: Vec<String> = Vec::new();
        let mut double_after: Vec<String> = Vec::new();
        let mut first_click: Vec<String> = Vec::new();
        if let Some(single) = gesture.single_twin() {
            // This row is the double. Its second press is contested by the single rows; its first
            // press goes to them alone, and that is the sentence neither row says on its own.
            let rivals = self.rows(single);
            let second = self.contest(hotkeys, slot, gesture, rivals, false);
            double_kills = second.kills;
            let rank = same_layer_rank(&self.order, slot);
            for other in rivals.iter().copied().filter(|other| *other != slot) {
                // A rival dead on its own gesture performs nothing on the first press either; the
                // row that kills it is on that gesture too and is named in its place.
                if self.dead_on(hotkeys, other, single) {
                    continue;
                }
                // Two move rows on different orders take turns (#1370). A rival the move layer asks
                // FIRST answers the first press exactly as it would answer the second, so the double
                // reads as the one-gesture chain. A rival asked LATER moves its own orders on the
                // first press even where this row's orders were the target: that is a side effect.
                if move_rows_take_turns(hotkeys, slot, other) {
                    if same_layer_rank(&self.order, other) < rank {
                        turns.push(label(other));
                    } else {
                        first_click.push(label(other));
                    }
                    continue;
                }
                first_click.push(label(other));
            }
        } else if let Some(double) = gesture.double_twin() {
            // This row is the single. Every press of the double answers it too, so its first press
            // is never in question; only the second is.
            let second = self.contest(hotkeys, slot, gesture, self.rows(double), false);
            double_wins = second.wins;
            double_after = second.kills;
            double_after.extend(second.beside);
            turns.extend(second.turns);
        }
        // A row that never answers has nothing else worth saying: the other captions describe where
        // it still works, and it does not.
        if !kills.is_empty() {
            return vec![Clash {
                severity: Severity::Shadowed,
                text: t!("hotkeys.clash.gesture", rows = kills.join(", ")).to_string(),
            }];
        }
        if !double_kills.is_empty() {
            return vec![Clash {
                severity: Severity::Shadowed,
                text: t!("hotkeys.clash.double_taken", rows = double_kills.join(", ")).to_string(),
            }];
        }
        let mut notes = Vec::new();
        let mut note = |rows: &[String], key: &str| {
            if !rows.is_empty() {
                notes.push(Clash {
                    severity: Severity::Shares,
                    text: t!(key, rows = rows.join(", ")).to_string(),
                });
            }
        };
        note(&wins, "hotkeys.clash.wins_gesture");
        note(&double_wins, "hotkeys.clash.double_wins");
        note(&first_click, "hotkeys.clash.first_click");
        note(&double_after, "hotkeys.clash.double_after");
        note(&turns, "hotkeys.clash.move_chain");
        note(&beside, "hotkeys.clash.shares_gesture");
        notes
    }

    /// The rows holding one gesture, in dispatch order.
    fn rows(&self, gesture: MouseGestureBinding) -> &[GestureSlot] {
        self.gestures
            .get(&gesture)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Whether a row never fires on `gesture` because something takes every press of it first.
    ///
    /// The twin reading needs it for the rival rows: a row dead on its own gesture performs nothing
    /// on the first press of a double either.
    fn dead_on(
        &self,
        hotkeys: &HotkeysConfig,
        slot: GestureSlot,
        gesture: MouseGestureBinding,
    ) -> bool {
        !dead_fig_delete_kills(slot, gesture).is_empty()
            || !self
                .contest(hotkeys, slot, gesture, self.rows(gesture), true)
                .kills
                .is_empty()
    }

    /// Walk one button's layers for a press `slot` answers on `gesture`, against `rows`.
    ///
    /// `rows` are the rows that answer the SAME press: the rows on this very gesture, or, for the
    /// second press of a double click, the rows on its single twin. `with_chart_layers` adds the
    /// layers with no row of their own — drawing, the menus, the ruler, the X-scale sync — which
    /// [`ownerless_layer`] already answers for both twins at once, so the twin pass leaves them out
    /// rather than naming them twice.
    fn contest(
        &self,
        hotkeys: &HotkeysConfig,
        slot: GestureSlot,
        gesture: MouseGestureBinding,
        rows: &[GestureSlot],
        with_chart_layers: bool,
    ) -> Contest {
        let layers = button_layers(gesture);
        let mine = slot_layer(slot);
        let mut out = Contest::default();
        for layer in layers {
            if !with_chart_layers && layer.layer_name().is_some() {
                continue;
            }
            // The ruler and the trading layers never meet: it starts on the plot only, and placement
            // and moves act in the order book only. Captioning Move Open "shares Shift with the
            // ruler" on every default install would describe a collision that cannot happen.
            if *layer == Layer::Ruler && matches!(mine, Layer::Place | Layer::Move) {
                continue;
            }
            let position = layer_position(layers, *layer, mine);
            if position == Position::Same {
                // The same layer, asked once: whichever row its own dispatcher reaches first
                // answers, and the others never do. Direction is the whole point here, exactly as
                // `Self::key` states beside it — handing both rows "will not fire" reports the one
                // that DOES fire as broken.
                //
                // Two move rows on different orders are the exception: the press goes to whichever
                // of them has something to move, so neither takes it from the other.
                let rank = same_layer_rank(&self.order, slot);
                for other in layer_rows(*layer, rows, slot) {
                    let label = target_label(GestureTarget::Gesture(other));
                    if move_rows_take_turns(hotkeys, slot, other) {
                        out.turns.push(label);
                    } else if same_layer_rank(&self.order, other) < rank {
                        out.kills.push(label);
                    } else {
                        out.wins.push(label);
                    }
                }
                continue;
            }
            let holders = layer_holders(*layer, rows, slot, gesture, self.ruler);
            match position {
                // Above and unconditional: it takes every press and this row is dead.
                Position::Above if layer.unconditional() => out.kills.extend(holders),
                // BELOW, and this row takes every press that layer would have seen. Two ways to
                // do that, and the second is easy to miss: my layer answers unconditionally, OR we
                // both need the same object and I am asked first — over that object the press never
                // reaches them, and away from it neither of us answers.
                //
                // The first case has to be told from this side too: `buy_set_click` on Shift+Left
                // sits above the move layer, which holds the same gesture by default — the move row
                // read "will not fire" while this one read "both work", so one collision described
                // itself two contradictory ways.
                Position::Below
                    if mine.unconditional()
                        || (layer_object(mine).is_some()
                            && layer_object(mine) == layer_object(*layer)) =>
                {
                    out.wins.extend(holders)
                }
                // Above but conditional, or below a row that is itself conditional: both live.
                _ => out.beside.extend(holders),
            }
        }
        out
    }
}

/// What one press does to a row, sorted by rival: the walk [`Clashes::contest`] makes.
#[derive(Default)]
struct Contest {
    /// Rivals that take every such press from the row: it never fires on it.
    kills: Vec<String>,
    /// Rivals the row takes every such press from.
    wins: Vec<String>,
    /// Move rows that take turns with this one, by which leg holds an order.
    turns: Vec<String>,
    /// Rivals that answer elsewhere — over an object, in a mode — so both still fire.
    beside: Vec<String>,
}

/// The layer named in the caption of a figure-delete row on a gesture it can never fire on, or
/// nothing — see [`dead_fig_delete_gesture`].
fn dead_fig_delete_kills(slot: GestureSlot, gesture: MouseGestureBinding) -> Vec<String> {
    match slot_layer(slot) {
        Layer::FigDelete => dead_fig_delete_gesture(gesture)
            .and_then(Layer::layer_name)
            .map(|name| vec![t!(name).to_string()])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

impl Clashes {
    /// The captions for the ruler's own row: what answers its press before it does.
    ///
    /// The ruler is the LAST layer of the left button, so it never takes a press from a row — it
    /// only loses them. A key half on its single press is offered the press first everywhere on the
    /// plot, so the ruler never starts there; the figure layers and a key half on the DOUBLE press
    /// take it only over a figure or on the second press, so both live.
    pub(super) fn ruler(&self, hotkeys: &HotkeysConfig) -> Vec<Clash> {
        use MouseGestureBinding as G;
        let (single, double) = match hotkeys.ruler_drag {
            RulerDrag::None => return Vec::new(),
            RulerDrag::Shift => (G::LeftShift, G::LeftShiftDouble),
            RulerDrag::Alt => (G::LeftAlt, G::LeftAltDouble),
            RulerDrag::Ctrl => (G::LeftCtrl, G::LeftCtrlDouble),
        };
        let rows = |gesture| {
            self.gestures
                .get(&gesture)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        };
        let label = |slot: &GestureSlot| target_label(GestureTarget::Gesture(*slot));
        let mut kills: Vec<String> = Vec::new();
        let mut beside: Vec<String> = Vec::new();
        for slot in rows(single) {
            match slot_layer(*slot) {
                Layer::Action => kills.push(label(slot)),
                Layer::FigDelete => beside.push(label(slot)),
                // Placement and moves act in the order book only; the ruler never starts there.
                _ => {}
            }
        }
        for slot in rows(double) {
            if matches!(slot_layer(*slot), Layer::Action | Layer::FigDelete) {
                beside.push(label(slot));
            }
        }
        if ownerless_layer(single, Layer::Draw, hotkeys.ruler_drag) {
            beside.push(t!("hotkeys.clash.layer.draw").to_string());
        }
        if !kills.is_empty() {
            return vec![Clash {
                severity: Severity::Shadowed,
                text: t!("hotkeys.clash.gesture", rows = kills.join(", ")).to_string(),
            }];
        }
        if beside.is_empty() {
            return Vec::new();
        }
        vec![Clash {
            severity: Severity::Shares,
            text: t!("hotkeys.clash.shares_gesture", rows = beside.join(", ")).to_string(),
        }]
    }
}

/// What has to be under the pointer for a layer to answer at all.
///
/// The missing half of [`Layer::unconditional`]: that one asks whether a layer answers EVERY press,
/// which is enough to know when an upper layer kills a lower one, and not enough for the reverse.
/// Two conditional layers that need the SAME object do not coexist — whichever is offered the press
/// first takes every press the other would ever have seen. A figure-delete gesture on the right
/// button reads exactly that way: the delete layer is offered the press before the figure menu, and
/// over a figure it consumes it, so "both work" was false for the one gesture the row is bound to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Object {
    /// A drawn figure within the hit threshold.
    Figure,
    /// An order line under the pointer.
    OrderLine,
}

/// The object a layer needs, or `None` for one that answers wherever it is offered the press.
///
/// `Draw`'s entry is the NARROW half of its condition and is why this is not the whole story:
/// `try_fig_click` also answers on empty plot while a tool is armed, because that is where a new
/// figure starts. It costs nothing today — no settings row belongs to the drawing layer, so this is
/// never asked about `Draw` as the ROW's own layer, only as a rival above one — but a row that ever
/// does will need the armed-tool mode here as well, which is the `Scope` model the plan carries.
fn layer_object(layer: Layer) -> Option<Object> {
    match layer {
        Layer::Draw | Layer::FigDelete | Layer::FigMenu => Some(Object::Figure),
        Layer::OrderMenu => Some(Object::OrderLine),
        Layer::Action | Layer::Place | Layer::Move | Layer::XScale | Layer::Ruler => None,
    }
}

/// Where one layer sits relative to the row's own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Above,
    Same,
    Below,
}

fn layer_position(layers: &[Layer], layer: Layer, mine: Layer) -> Position {
    let ix = |l: Layer| layers.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    match ix(layer).cmp(&ix(mine)) {
        std::cmp::Ordering::Less => Position::Above,
        std::cmp::Ordering::Equal => Position::Same,
        std::cmp::Ordering::Greater => Position::Below,
    }
}

/// A gesture the figure-delete row can hold and never fire on, and the layer that takes it.
///
/// Neither is a matter of layer ORDER — the figure-delete layer even sits ABOVE the menu on the right
/// button — so [`button_layers`] cannot express them and the caption used to read "both work" about a
/// gesture that is simply dead. Both are already written down in
/// `panels::chart::figures::erase`'s own module header:
///
/// - `Ctrl+Left` is taken by the drawing layer, which grabs an existing figure with the SAME hit
///   predicate and threshold this row would delete by. Sharing the object is what makes it a kill
///   rather than a coexistence: there is nowhere left for the press to fall through to. The DOUBLE
///   variant is NOT dead and must not be listed here — `mouse_down_left` gates the figure layer on
///   `e.click_count <= 1 || starting_band`, so press two of a Ctrl double click arrives at this row
///   (press one still goes to drawing, which is a shared sequence, not a kill).
/// - a right DOUBLE click never arrives — press one opens the figure menu and its overlay eats press
///   two — even though the figure-delete layer sits ABOVE the menu on that button.
///
/// Windows and Linux. On macOS the secondary modifier is Command, so `Ctrl+Left` does arrive there;
/// that is the same platform simplification [`ownerless_layer`] already makes for the drawing layer,
/// and the row it mislabels is one, on one platform, against a caption that is backwards on every.
///
/// A LIST, where the general rule is a set relation: both arms are "the layer above shares this
/// row's own object", which is what `meta::Scope`'s documented containment — `FIGURE` as a narrower
/// form of `CURSOR` — exists to express and has no caller yet. Two hand-written arms are the right
/// size for fixing one live wrong caption; a third belongs in that model instead. The plan carries it.
fn dead_fig_delete_gesture(gesture: MouseGestureBinding) -> Option<Layer> {
    use MouseGestureBinding as G;
    match gesture {
        G::LeftCtrl => Some(Layer::Draw),
        G::RightDouble => Some(Layer::FigMenu),
        _ => None,
    }
}

/// Where a row stands in its OWN layer's dispatch order, lowest answering first.
///
/// Neither layer is asked in this page's list order, and that is why this exists:
/// - placement — `panels::chart::trade::placement_intent` tries the placement rows in
///   `GestureSlot::OWN` order and returns the FIRST match;
/// - action — the chart's action layer tries the key halves in `GestureSlot::all` order, which
///   is `KeySlot::all` order, and the first match fires;
/// - move — `HotkeysConfig::resolve_move_gesture` walks `MoveKindSlot::DISPATCH`, testing each
///   row's long and short halves together, so `ShortBuyMove` answers before `BuyMove2` although
///   this page lists it several rows later. The rank only decides between rows on the SAME
///   orders; rows on different orders take turns and are never ranked
///   ([`move_rows_take_turns`]).
///
/// All are read off the lists those dispatchers walk rather than transcribed, so this cannot
/// drift from them. Ranks are only ever compared within one layer, so the families may reuse
/// the same numbers. The halves of one move row share a rank and are never compared:
/// `same_move_row` exempts them. `FigDelete` is alone on its layer, so its number is never compared
/// with anything.
fn same_layer_rank(order: &[GestureSlot], slot: GestureSlot) -> usize {
    let position = match slot.move_half() {
        Some(half) => MoveKindSlot::DISPATCH
            .iter()
            .position(|row| *row == half.row),
        None => order.iter().position(|other| *other == slot),
    };
    position.unwrap_or(0)
}

/// Whether two move rows on one gesture pass the press between them rather than one silencing the
/// other.
///
/// The move layer does not answer on its first match: `feed::trade::move_orders_to_price` gives
/// the press to the first claiming row whose leg HOLDS an order to move, as Moonbot does. Two rows
/// that address different orders therefore both work — Move TP while a take profit stands, Move
/// Open while none does — which is Moonbot's own "additional commands" set-up, both rows on the
/// middle button. Different orders means a different leg (entry against exit), or the same leg on
/// different position sides while the mirror is off.
///
/// Two rows on the SAME orders stay a real shadow: when the first has nothing to move, neither
/// has the second. That holds for a row sending "both sides" as well — the feed narrows it to
/// whichever side holds its leg, so it passes the press on only when neither side does.
fn move_rows_take_turns(hotkeys: &HotkeysConfig, a: GestureSlot, b: GestureSlot) -> bool {
    let (Some(x), Some(y)) = (a.move_half(), b.move_half()) else {
        return false;
    };
    x.row.entry() != y.row.entry() || (!hotkeys.same_hotkeys_for_move && x.short != y.short)
}

/// The ROWS that answer this gesture at one layer, other than the row asking.
///
/// The two halves of ONE move row are not counted against each other:
/// `HotkeysConfig::resolve_move_gesture` tests each side separately and answers `MoveSide::Both`
/// when the press hits both, rather than picking a winner. The shipped defaults arrive there
/// without the mirror switch even being on, which is how this exemption was found.
///
/// Rows rather than labels because one caller ranks them and the other only names them, and the
/// exemption above must hold for both — it used to be written out twice.
fn layer_rows<'a>(
    layer: Layer,
    rows: &'a [GestureSlot],
    asking: GestureSlot,
) -> impl Iterator<Item = GestureSlot> + 'a {
    rows.iter()
        .copied()
        .filter(move |other| *other != asking && slot_layer(*other) == layer)
        .filter(move |other| !same_move_row(asking, *other))
}

/// Everything that answers this gesture at one layer, named for a caption.
///
/// A layer with no row of its own — drawing, either context menu, the X-scale sync — is named by
/// the layer itself, and only when it really claims this gesture.
fn layer_holders(
    layer: Layer,
    rows: &[GestureSlot],
    asking: GestureSlot,
    gesture: MouseGestureBinding,
    ruler: RulerDrag,
) -> Vec<String> {
    if let Some(name) = layer.layer_name() {
        return if ownerless_layer(gesture, layer, ruler) {
            vec![t!(name).to_string()]
        } else {
            Vec::new()
        };
    }
    layer_rows(layer, rows, asking)
        .map(|other| target_label(GestureTarget::Gesture(other)))
        .collect()
}

/// The caption for a key row bound to a bare letter or digit, or `None` for any other binding.
///
/// Alongside [`Clashes::key`] rather than inside it: that one answers "who else holds this key",
/// and a bare `g` with no rival is exactly the row this has to mark. Read from the configured
/// string through the same parser the dispatcher uses, so a spelling the dispatcher would not
/// fire on is not warned about either.
pub(super) fn bare_key(hotkeys: &HotkeysConfig, slot: KeySlot) -> Option<Clash> {
    let key = crate::hotkeys::parse_binding(hotkeys.key(slot))?;
    crate::hotkeys::is_bare_alnum(&key).then(|| Clash {
        severity: Severity::Bare,
        text: t!("hotkeys.clash.bare_key").to_string(),
    })
}

/// The one pairing that is not a shadow although the order says it is.
///
/// `fig_delete` ships on Delete, above the built-in cancel — and `hotkeys::fig_delete_or_cancel`
/// hands the press on to that cancel whenever no figure is under the pointer (a selected figure is
/// deleted only when the cancel found no order), which is exactly why it may hold the key. The
/// exemption is for THAT pair only: the same slot on Escape or Ctrl+Shift+F10 has no such
/// fall-through and really does end them.
fn documented_fallback(slot: KeySlot, other: Holder) -> bool {
    // Matched on the ACTION, not on the built-in's locale key: the key is a label, and renaming it
    // must not turn the one documented fall-through into a reported shadow.
    matches!(
        (slot, other),
        (
            KeySlot::FigDelete,
            Holder::Builtin(Builtin {
                action: HotkeyAction::CancelHoveredOrder,
                ..
            })
        )
    )
}

/// The two halves of one move row.
fn same_move_row(a: GestureSlot, b: GestureSlot) -> bool {
    match (a.move_half(), b.move_half()) {
        (Some(x), Some(y)) => x.row == y.row,
        _ => false,
    }
}

#[cfg(test)]
mod tests;

/// Keyboard rows a layout change leaves dead that were not dead before it, as
/// `(row title, caption)` — a row that was unbound before and is written straight onto a taken key
/// counts too, because the import is what kills it.
///
/// The Moonbot import preview's warning, read off the same index this page captions by, so the two
/// cannot disagree: the import writes keys with no clash check, and a key it brings can take
/// another row's binding — Moonbot's Cancel Buy on the key this layout gave «Новый Long» — which
/// otherwise only this page would say, after the import was already applied. Only NEW shadows are
/// listed: a row that was dead before the import is not news the import has to explain.
///
/// Args:
///     before: The hotkeys as they are now.
///     after: The same hotkeys with the import's selected keys written in.
///
/// Returns:
///     One entry per keyboard row that is not dead under `before` and never fires under `after`.
pub(in crate::settings) fn newly_shadowed_keys(
    before: &HotkeysConfig,
    after: &HotkeysConfig,
) -> Vec<(String, String)> {
    let (was, now) = (Clashes::build(before), Clashes::build(after));
    KeySlot::all()
        .into_iter()
        .filter_map(|slot| {
            let dead = now
                .key(after, slot)
                .filter(|c| c.severity == Severity::Shadowed)?;
            let dead_before = was
                .key(before, slot)
                .is_some_and(|c| c.severity == Severity::Shadowed);
            (!dead_before).then(|| (registry::key_title(slot), dead.text))
        })
        .collect()
}

/// The problems a row shows: the key's clashes and bare-key warning, the gesture's clashes (not
/// for a short row the mirror switch owns), or the ruler's.
pub(super) fn row_problems(
    row: Row,
    hotkeys: &HotkeysConfig,
    clashes: &Clashes,
    show_bare: bool,
) -> Vec<Clash> {
    match row {
        Row::Slot(spec) => {
            let disabled = spec.follows_mirror() && hotkeys.same_hotkeys_for_move;
            let mut notes = Vec::new();
            if let Some(key) = spec.key() {
                notes.extend(clashes.key(hotkeys, key));
                if show_bare {
                    notes.extend(bare_key(hotkeys, key));
                }
            }
            if let Some(mouse) = spec.mouse()
                && !disabled
            {
                notes.extend(clashes.mouse(hotkeys, mouse));
            }
            notes
        }
        Row::RulerDrag => clashes.ruler(hotkeys),
        Row::LabelScroll | Row::SameForMove => Vec::new(),
    }
}

/// The navigation counts shadowed rows, without building row text or bare-key hints.
pub(in crate::settings) fn conflict_count(hotkeys: &HotkeysConfig) -> u32 {
    let clashes = Clashes::build(hotkeys);
    let count = registry::rows()
        .iter()
        .filter(|&&row| {
            row_problems(row, hotkeys, &clashes, false)
                .iter()
                .any(|c| c.severity == Severity::Shadowed)
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}
