// Do not use `super::*`: the parent re-exports GPUI's `test` attribute macro through its imports,
// which would shadow the built-in `#[test]`.
use super::layout::us_letter;
use gpui::Keystroke;
use moon_core::config::HotkeysConfig;

/// Existing keys win regardless of case, modifier order or dispatch position.
#[test]
fn report_yields_to_an_older_binding_and_can_be_reassigned() {
    use super::{HotkeyAction as A, resolve_binding};
    let mut keys = HotkeysConfig::default();
    let stroke = Keystroke::parse("ctrl-shift-f9").unwrap();
    assert_eq!(resolve_binding(&stroke, &keys), Some(A::ReportProblem));
    keys.cancel_all_buys_all_cores = "shift-ctrl-f9".into();
    assert_eq!(
        resolve_binding(&stroke, &keys),
        Some(A::CancelAllBuysAllCores)
    );
    assert!(super::report_shortcut(&keys).is_none());
    keys.report_problem = "alt-f9".into();
    assert_eq!(
        super::report_shortcut(&keys),
        Keystroke::parse("alt-f9").ok()
    );
    assert_eq!(
        resolve_binding(&Keystroke::parse("alt-f9").unwrap(), &keys),
        Some(A::ReportProblem)
    );
}

/// A manually imported lone modifier cannot dispatch a report on a subset of window hosts.
#[test]
fn modifier_release_never_opens_a_report() {
    use gpui::{Capslock, Modifiers, ModifiersChangedEvent};
    let mut watch = moon_ui::MoonHotkeyModifierWatch::default();
    let keys = HotkeysConfig {
        report_problem: "capslock".into(),
        ..Default::default()
    };
    watch.prime(Modifiers::none(), Capslock { on: false });
    let event = ModifiersChangedEvent {
        modifiers: Modifiers::none(),
        capslock: Capslock { on: true },
    };
    assert_ne!(
        super::resolve_modifiers(&mut watch, &event, &keys, false),
        Some(super::HotkeyAction::ReportProblem)
    );
}

use super::{binding_id, market_entry_price, same_binding};

/// Step bindings coexist with the Main coin shortcut and the default Center chart key.
#[test]
fn chart_tab_keys_are_opt_in_and_each_press_steps_once() {
    use super::{HotkeyAction as A, resolve};
    use moon_core::config::KeySlot;
    let mut config = HotkeysConfig::default();
    let event = |key| gpui::KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    for (slot, key, forward) in [
        (KeySlot::PreviousChartTab, "alt-left", false),
        (KeySlot::NextChartTab, "alt-right", true),
    ] {
        assert!(config.key(slot).is_empty());
        assert_eq!(resolve(&event(key), &config, false), None);
        config.set_key(slot, key.into());
        let action = A::StepChartTab { forward };
        assert_eq!(resolve(&event(key), &config, false), Some(action));
        assert_eq!(resolve(&event(key), &config, true), Some(action));
        assert!(action.suppress_on_repeat());
    }
    assert_eq!(
        resolve(&event("alt-f"), &config, false),
        Some(A::SwitchCharts)
    );
    assert_eq!(
        resolve(&event("ctrl-right"), &config, false),
        Some(A::CenterChart)
    );
}

/// A held Escape closes one chart. Its repeats also follow the press that closed a coin list, and
/// would close the chart under it.
#[test]
fn a_held_escape_closes_one_thing() {
    assert!(super::HotkeyAction::CloseActiveChart.suppress_on_repeat());
}

/// Pins what the layout translation must NOT touch.
///
/// Plausible breakage: translating an ASCII name round-trips a letter through the active layout and
/// can return a DIFFERENT letter under a non-Latin one; translating a multi-character name would
/// take the first character of `f7` or `delete` and answer for it.
#[test]
fn only_single_non_ascii_key_names_are_translated() {
    for key in ["a", "z", "s", "f7", "delete", "escape", "up", "", "1"] {
        assert_eq!(us_letter(key), None, "{key:?} must be left alone");
    }
}

/// Pins the physical-key answer on Windows when the active layout IS Latin.
///
/// Plausible breakage: a translation that fires on ASCII would rewrite every letter hotkey on the
/// developer's own machine, which is exactly where it would go unnoticed.
#[test]
fn a_latin_layout_needs_no_translation() {
    // Whatever layout this machine runs, an ASCII name is already the physical key.
    assert_eq!(us_letter("q"), None);
    assert_eq!(us_letter("w"), None);
}

/// Pins that the two clicks of an armed Sells-to-zone draw ARE the two prices that go on the wire.
///
/// Plausible breakage: the Zone tool starts building its band from something other than its two
/// placed nodes — a snapped level, a single price plus a width — and the command silently addresses
/// a band the user did not draw, which nothing downstream can detect. Which TOOLS are bands is
/// pinned next to the tools themselves, in `moon_core::figures::tools`.
#[test]
fn the_zone_tool_sends_the_two_prices_that_were_clicked() {
    use moon_core::figures::{FigNode, FigureTool};

    let clicks = [FigNode::new(1_000.0, 42.5), FigNode::new(2_000.0, 41.0)];
    let def = FigureTool::Channel.def();
    assert_eq!(def.clicks, 2, "the mode is documented as a two-click draw");
    let kind = (def.make)(&clicks).expect("two nodes finish a Zone");
    assert_eq!(kind.price_band(), Some((42.5, 41.0)));
}

/// Pins that a binding on Caps Lock or on a lone modifier resolves at all.
///
/// Plausible breakage: `resolve_modifiers` reads the watch but resolves against something other
/// than the shared bindings — or the release path is dropped — and a shortcut the settings page
/// happily records simply never fires, with nothing on screen to say why.
#[test]
fn caps_lock_and_a_lone_modifier_resolve_to_their_bound_action() {
    use crate::hotkeys::{HotkeyAction, resolve_modifiers};
    use gpui::{Capslock, Modifiers, ModifiersChangedEvent};
    use moon_core::config::HotkeysConfig;
    use moon_ui::MoonHotkeyModifierWatch;

    let hk = HotkeysConfig {
        panic_sell: "capslock".to_string(),
        cancel_all_buys: "alt".to_string(),
        ..HotkeysConfig::default()
    };
    let event = |modifiers, on| ModifiersChangedEvent {
        modifiers,
        capslock: Capslock { on },
    };
    let mut watch = MoonHotkeyModifierWatch::default();
    watch.prime(Modifiers::none(), Capslock { on: false });

    assert_eq!(
        resolve_modifiers(&mut watch, &event(Modifiers::none(), true), &hk, false),
        Some(HotkeyAction::PanicSell),
        "flipping Caps Lock is its press"
    );
    assert_eq!(
        resolve_modifiers(&mut watch, &event(Modifiers::alt(), true), &hk, false),
        None,
        "a held modifier may still become a chord"
    );
    assert_eq!(
        resolve_modifiers(&mut watch, &event(Modifiers::none(), true), &hk, false),
        Some(HotkeyAction::CancelAllBuys),
        "releasing it with nothing pressed in between is the press"
    );
}

/// Pins that neither key fires while the focused element is taking typed text.
///
/// Plausible breakage: dropping the `typing` gate. Caps Lock is an ordinary key to press mid-word,
/// and with panic sell bound to it, shifting the case of a coin name would sell the position — the
/// one way this feature can cost money rather than a keystroke.
#[test]
fn typing_suppresses_a_modifier_binding_without_desynchronizing_it() {
    use crate::hotkeys::{HotkeyAction, resolve_modifiers};
    use gpui::{Capslock, Modifiers, ModifiersChangedEvent};
    use moon_core::config::HotkeysConfig;
    use moon_ui::MoonHotkeyModifierWatch;

    let hk = HotkeysConfig {
        panic_sell: "capslock".to_string(),
        ..HotkeysConfig::default()
    };
    let event = |on| ModifiersChangedEvent {
        modifiers: Modifiers::none(),
        capslock: Capslock { on },
    };
    let mut watch = MoonHotkeyModifierWatch::default();
    watch.prime(Modifiers::none(), Capslock { on: false });

    assert_eq!(
        resolve_modifiers(&mut watch, &event(true), &hk, true),
        None,
        "the field is taking text, so the key belongs to the field"
    );
    // The watch still followed that flip: the next press is read as a press, not as the first
    // observation of a state it missed.
    assert_eq!(
        resolve_modifiers(&mut watch, &event(false), &hk, false),
        Some(HotkeyAction::PanicSell)
    );
}

#[test]
fn the_hotkey_channel_prefix_still_matches_this_module() {
    // Same guard as `panels::chart::trade::tests`, and for the same reason: moon-core names a
    // prefix rooted at the BINARY, which it cannot verify from its own side. Left unchecked, a
    // `[[bin]]` rename or a module move turns the switch inert while every gate stays green —
    // which is exactly what happened to `log.chart_input` and went unnoticed for its whole life.
    let prefix = moon_core::diagnostics::HOTKEYS_TARGET;
    assert!(
        module_path!().starts_with(prefix),
        "log.hotkeys matches {prefix:?}, but this module logs as {:?}",
        module_path!()
    );
}

/// Pins what counts as a bare letter or digit — the binding the row warns about.
///
/// Plausible breakage: Shift joins the modifier cut and `shift-a` starts warning, which the user
/// ruled out; or the key test becomes "no modifier at all" and the keypad `+` Moonbot itself ships
/// for Shift Buy Up reads as a bare key.
#[test]
fn a_bare_letter_or_digit_is_the_unmodified_single_alnum() {
    use super::is_bare_alnum;
    use gpui::Keystroke;

    for raw in ["g", "4", "z", "0"] {
        assert!(
            is_bare_alnum(&Keystroke::parse(raw).unwrap()),
            "{raw} fires on plain typing"
        );
    }
    for raw in [
        "shift-a", "ctrl-g", "alt-4", "cmd-k", "f5", "space", "+", "-", "escape", "tab",
        "capslock", "delete",
    ] {
        assert!(
            !is_bare_alnum(&Keystroke::parse(raw).unwrap()),
            "{raw} is not a bare letter or digit"
        );
    }
}

/// Pins the line between a press the focused field consumes and one that still reaches a binding.
///
/// Plausible breakage: the rule is rewritten as "anything without a modifier", which takes Escape
/// and the function keys — where the order-size and sell-preset defaults live — away from a user
/// whose caret sits in a search box; or the modifier cut goes, and an Option press on macOS, which
/// DOES carry a character, stops firing the `alt-` bindings that are most of the shipped keymap.
/// Both read as "the gate works" from the bug it was written for.
#[test]
fn only_the_presses_a_field_consumes_belong_to_it() {
    use super::belongs_to_the_field;
    use gpui::Keystroke;

    // `with_simulated_ime` fills `key_char` the way GPUI itself models a press, so these assert
    // against the runtime's own table rather than against hand-spelled fixtures.
    for raw in ["t", "1", "shift-a", "space", "tab"] {
        let key = Keystroke::parse(raw).unwrap().with_simulated_ime();
        assert!(
            belongs_to_the_field(&key),
            "{raw} is what the field is being typed into"
        );
    }
    // Windows reports no character for Tab, which is the whole reason the rule names the key as
    // well: read without the simulated fill, this is the press that platform delivers.
    assert!(
        belongs_to_the_field(&Keystroke::parse("tab").unwrap()),
        "tab belongs to the form even where the platform reports no character for it"
    );
    for raw in ["escape", "f1", "shift-f7", "delete"] {
        let key = Keystroke::parse(raw).unwrap().with_simulated_ime();
        assert!(
            !belongs_to_the_field(&key),
            "{raw} reports no character, so it stays bound"
        );
    }
    // The modifier cut, which only these can pin: a press that DOES carry a character and is a
    // binding anyway — Option on macOS, AltGr on Windows. `->` is GPUI's syntax for spelling out
    // what the platform reported, because `with_simulated_ime` deliberately fills none of these.
    for raw in ["alt-c->c", "ctrl-alt-e->e", "cmd-k->k"] {
        let key = Keystroke::parse(raw).unwrap();
        assert!(
            !belongs_to_the_field(&key),
            "{raw} is a binding, and the character is the one the user did not ask for"
        );
    }
}

/// One press, two spellings, and the tree really produces both: `Keystroke::unparse` writes a
/// recorded key as `ctrl-alt-win-shift-k` on Windows while `moonbot_import::shortcut` writes
/// `ctrl-alt-shift-cmd-k` for the same press. Every collision question in the app turns on these
/// being one binding.
///
/// Plausible breakage: comparing the strings again — in the clash captions, in the core pull, or in a
/// third place added later — which reads a taken key as free and double-binds the file.
#[test]
fn one_press_spelled_two_ways_is_one_binding() {
    // Modifier order.
    assert!(same_binding("shift-ctrl-z", "ctrl-shift-z"));
    // Case, in both the modifier and a named key.
    assert!(same_binding("Ctrl-F10", "ctrl-f10"));
    // `cmd`, `super` and `win` are one modifier to `Keystroke::parse`, and the two producers in this
    // tree disagree on which word they write.
    assert!(same_binding("ctrl-alt-win-shift-k", "ctrl-alt-shift-cmd-k"));
    assert!(same_binding("super-k", "cmd-k"));
    // An uppercase single character IS shift plus the lowercase one, by the parser's own rule.
    assert!(same_binding("ctrl-Z", "ctrl-shift-z"));
}

/// The other direction, or the comparison would report every row as colliding with every other.
#[test]
fn different_presses_and_unusable_strings_are_not_one_binding() {
    assert!(!same_binding("ctrl-z", "ctrl-shift-z"));
    assert!(!same_binding("alt-1", "alt-2"));
    // Two slots that can never fire do not collide with each other: an empty row must carry no
    // clash caption, and neither must a row holding something the parser rejects.
    assert!(!same_binding("", ""));
    assert!(!same_binding("   ", "ctrl-z"));
    assert!(binding_id("ctrl-a-b").is_none(), "the key must come last");
    assert!(binding_id("").is_none());
}

/// The built-ins resolve through the same exact-modifier match as every slot, so the list can
/// carry them as keystroke strings rather than as hand-written branches.
///
/// Plausible breakage: a built-in spelled so that a modified press satisfies it — Ctrl+Escape
/// closing the chart, or Shift+Tab cancelling an order — which the old `if` chain excluded by
/// testing the modifiers one by one.
#[test]
fn the_builtins_match_their_press_exactly() {
    use super::{HotkeyAction as A, resolve_binding};
    let hk = HotkeysConfig::default();
    let at = |raw: &str| resolve_binding(&Keystroke::parse(raw).unwrap(), &hk);
    assert_eq!(at("shift-escape"), Some(A::CloseAllCharts));
    assert_eq!(at("escape"), Some(A::CloseActiveChart));
    assert_eq!(at("ctrl-escape"), None, "a modified Escape is nobody's");
    assert_eq!(at("ctrl-shift-f10"), Some(A::ResetWindows));
    assert_eq!(at("tab"), Some(A::CancelHoveredOrder));
    assert_eq!(
        at("delete"),
        Some(A::FigDelete),
        "the figure slot ships on Delete, above the cancel"
    );
    assert_eq!(at("shift-tab"), None);
}

/// A slot's key and its action are one table: every slot in the dispatch order resolves, when its
/// own key is pressed, to `action_of` that slot — which is what lets a mouse gesture bound to the
/// slot execute the same action by the same name.
#[test]
fn every_slot_resolves_to_its_own_action() {
    use super::{action_of, resolve_binding, slots_in_dispatch_order};
    let mut hk = HotkeysConfig::default();
    // A distinct, otherwise-unbound key per slot, so the first match is the slot itself.
    for (n, slot) in slots_in_dispatch_order().enumerate() {
        hk.set_key(slot, format!("ctrl-alt-shift-f{}", n % 12 + 1));
    }
    // With twelve function keys and forty-eight slots the keys repeat; give each slot its own turn
    // by clearing the others first.
    for slot in slots_in_dispatch_order() {
        let mut one = hk.clone();
        for other in slots_in_dispatch_order() {
            if other != slot {
                one.set_key(other, String::new());
            }
        }
        let raw = one.key(slot).to_string();
        let got = resolve_binding(&Keystroke::parse(&raw).unwrap(), &one);
        assert_eq!(got, Some(action_of(slot, &one)), "{slot:?} on {raw}");
    }
}

/// The chart's action layer reaches a window's routing through the view `moon_ui::Root` wraps,
/// and both window constructors do wrap theirs — pinned by reading the sources, because nothing
/// else says so: a root that is not `Root`, or a `Root` around a third view type, makes every
/// bound click consume the press and route nothing, with only a warning to show for it.
///
/// Plausible breakage: a window opened with the `Shell` as its root directly, or
/// `dispatch_from_chart` going back to `window.root::<Shell>()`, which a `Root`-wrapped window
/// never satisfies (that is how the first version shipped dead).
#[test]
fn the_chart_routes_its_clicks_through_the_view_inside_root() {
    let hotkeys = include_str!("../hotkeys.rs");
    let body = hotkeys
        .split("pub fn dispatch_from_chart(")
        .nth(1)
        .expect("dispatch_from_chart")
        .split("\npub fn ")
        .next()
        .expect("its body");
    assert!(body.contains("root::<moon_ui::Root>()"), "{body}");
    assert!(body.contains("downcast::<crate::shell::Shell>()"));
    assert!(body.contains("downcast::<crate::chart_tabs::DetachedChartHost>()"));
    assert!(
        !body.contains("root::<crate::shell::Shell>()"),
        "the Shell is never the window root itself"
    );

    for (path, source, view) in [
        (
            "window/group_window.rs",
            include_str!("../window/group_window.rs"),
            "Shell::new(",
        ),
        (
            "chart_tabs/windows.rs",
            include_str!("../chart_tabs/windows.rs"),
            "DetachedChartHost::new(",
        ),
    ] {
        let open = source
            .split(view)
            .nth(1)
            .unwrap_or_else(|| panic!("{path} no longer builds {view}"));
        let wrapped = open.split("\n    }").next().unwrap_or(open);
        assert!(
            wrapped.contains("Root::new("),
            "{path}: the window root must be moon_ui::Root around the view"
        );
    }
}

/// The optional key must resolve to the dedicated tool, and clearing it must disarm that binding.
#[test]
fn horizontal_ray_shortcut_resolves_only_when_configured() {
    use crate::hotkeys::{HotkeyAction, resolve_binding};
    use gpui::Keystroke;
    use moon_core::config::HotkeysConfig;
    use moon_core::figures::FigureTool;

    let mut config = HotkeysConfig::default();
    let event = Keystroke::parse("ctrl-alt-r").unwrap();
    assert!(!matches!(
        resolve_binding(&event, &config),
        Some(HotkeyAction::FigTool(_))
    ));
    config.draw_horizontal_ray = "ctrl-alt-r".into();
    assert!(matches!(
        resolve_binding(&event, &config),
        Some(HotkeyAction::FigTool(FigureTool::HorizontalRay))
    ));
    config.draw_horizontal_ray.clear();
    assert!(!matches!(
        resolve_binding(&event, &config),
        Some(HotkeyAction::FigTool(_))
    ));
}

/// Omitting either dispatch slot makes a saved super-zoom binding editable but inert.
#[test]
fn super_zoom_bindings_resolve_to_their_time_actions() {
    use super::{HotkeyAction, resolve_binding};
    let mut config = moon_core::config::HotkeysConfig::default();
    for (slot, binding, action) in [
        (
            moon_core::config::KeySlot::SuperZoomIn,
            "ctrl-alt-i",
            HotkeyAction::SuperZoomIn,
        ),
        (
            moon_core::config::KeySlot::SuperZoomOut,
            "ctrl-alt-o",
            HotkeyAction::SuperZoomOut,
        ),
    ] {
        assert!(config.set_key(slot, binding.to_string()));
        assert_eq!(
            resolve_binding(&Keystroke::parse(binding).unwrap(), &config),
            Some(action)
        );
    }
}

/// The shipped Ctrl+Right must reach `CenterChart` out of the box, and a modified arrow must not
/// be read as the focused field's own press — that is the trade `belongs_to_the_field` makes for
/// every Ctrl binding, and the one a text field's word jump loses to.
#[test]
fn the_default_center_chart_binding_resolves_even_while_typing() {
    use super::{HotkeyAction, resolve};
    let config = HotkeysConfig::default();
    let event = gpui::KeyDownEvent {
        keystroke: Keystroke::parse("ctrl-right").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        resolve(&event, &config, true),
        Some(HotkeyAction::CenterChart)
    );
}

/// Space is the shipped Live/Pause key, and a focused text field must still type a space.
///
/// Plausible breakage: `belongs_to_the_field` stops treating an unmodified Space as field input,
/// so a caret in coin search inserts nothing and the chart behind it flips Live; or the default
/// binding is lost and the settings row ships empty.
#[test]
fn the_default_toggle_live_binding_is_space_and_types_inside_a_field() {
    use super::{HotkeyAction, resolve};
    use moon_core::config::KeySlot;
    let config = HotkeysConfig::default();
    assert_eq!(config.key(KeySlot::ToggleLive), "space");
    let event = gpui::KeyDownEvent {
        keystroke: Keystroke::parse("space").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        resolve(&event, &config, false),
        Some(HotkeyAction::ToggleLive)
    );
    let typing = gpui::KeyDownEvent {
        keystroke: Keystroke::parse("space").unwrap().with_simulated_ime(),
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(resolve(&typing, &config, true), None);
}

/// Pins Moonbot's New Long pricing (#1398): the worse side for the trader of the touch and the last
/// trade, moved through the book by 0.3% on futures and 2% on spot.
///
/// Plausible breakage: taking `min` for a long (or `max` for a short) prices the order on the near
/// side of a moving market, and multiplying a short's price instead of dividing it puts the limit
/// ABOVE the bid — both leave a resting order where the trader asked for a fill.
#[test]
fn market_entry_crosses_the_worse_of_touch_and_last() {
    let close = |got: Option<f64>, want: f64| {
        let got = got.expect("a price");
        assert!((got - want).abs() < 1e-9, "{got} != {want}");
    };
    // Long, futures: max(100, 101) * 1.003.
    close(
        market_entry_price(false, true, Some(100.0), Some(101.0)),
        101.303,
    );
    // Long, spot: max(102, 101) * 1.02.
    close(
        market_entry_price(false, false, Some(102.0), Some(101.0)),
        104.04,
    );
    // Short, futures: min(99, 98) / 1.003.
    close(
        market_entry_price(true, true, Some(99.0), Some(98.0)),
        98.0 / 1.003,
    );
    // Short, spot: min(97, 98) / 1.02.
    close(
        market_entry_price(true, false, Some(97.0), Some(98.0)),
        97.0 / 1.02,
    );
}

/// The touch is required and the last trade optional: an unusable last is left out, an unusable
/// touch refuses the press.
///
/// Plausible breakage: pricing off the last trade alone, which can leave a long resting below the
/// ask and measures its stop from that invented price — on spot a 1% stop then sits above the
/// market and fires at once; treating a missing bid as `0.0` gives a short an order at price zero.
#[test]
fn market_entry_needs_the_touch_and_tolerates_a_missing_last() {
    assert_eq!(
        market_entry_price(false, true, Some(200.0), None),
        Some(200.0 * 1.003)
    );
    assert_eq!(
        market_entry_price(true, false, Some(50.0), Some(f64::NAN)),
        Some(50.0 / 1.02)
    );
    assert_eq!(market_entry_price(false, true, None, Some(200.0)), None);
    assert_eq!(market_entry_price(true, true, Some(0.0), Some(50.0)), None);
    assert_eq!(
        market_entry_price(false, false, Some(f64::NAN), Some(10.0)),
        None
    );
}

#[test]
fn manual_strategy_hotkey_wakes_the_toolbar_only_for_a_resolved_slot() {
    use crate::test_support::fixtures;
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::manual_strategy_hotkey_wakes_the_toolbar_only_for_a_resolved_slot"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, bcx| {
                let group = b.config.servers[0].group.clone();
                let mut row = fixtures::strategy_row(0);
                row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                b.set_strat_slot_strategy(1, 0, row.name.clone());
                b.session.store_mut().ensure(1);
                b.session.store_mut().core_mut(1).unwrap().strategies = vec![row];
                let before = b.order_size_rev;
                assert!(super::apply(
                    super::HotkeyAction::ManualStrategy(0),
                    b,
                    bcx,
                    &group,
                    super::Origin::Key(super::KeyAim {
                        target: None,
                        active_core: Some(1)
                    })
                ));
                assert_eq!(b.manual().manual_strat_active(1), Some(1));
                assert_ne!(b.order_size_rev, before);
                let current = b.order_size_rev;
                assert!(!super::apply(
                    super::HotkeyAction::ManualStrategy(1),
                    b,
                    bcx,
                    &group,
                    super::Origin::Key(super::KeyAim {
                        target: None,
                        active_core: Some(1)
                    })
                ));
                assert_eq!(b.order_size_rev, current);
            })
        },
    );
}
