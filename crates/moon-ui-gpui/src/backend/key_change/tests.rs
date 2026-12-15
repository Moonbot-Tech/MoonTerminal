//! The change is replayed against a model of the core — one active key, up or down — through the
//! same decisions the backend takes, so each scenario ends where the user would find it.

use super::*;

/// Core 7's row with the confirmed `key`.
fn row(key: &str) -> ServerConfig {
    let mut row: ServerConfig =
        serde_json::from_value(serde_json::json!({"id": 7, "uid": 7})).unwrap();
    row.key = Secret::new(key);
    row
}

/// A terminal and the core it dials.
struct World {
    row: ServerConfig,
    /// The key the core takes now.
    active: String,
    /// Whether the core answers at all.
    up: bool,
    /// Whether the core is switched on in this terminal.
    on: bool,
    dialed: Which,
    phase: KeyPhase,
    now: Instant,
    /// How many times a key was given up on.
    swaps: u32,
}

impl World {
    /// A change of `old` to `new` whose request is on its way to a core that has `active`.
    fn sent(old: &str, new: &str, active: &str) -> Self {
        let mut row = row(old);
        row.replacement_key = Some(Secret::new(new));
        let now = Instant::now();
        Self {
            row,
            active: active.to_owned(),
            up: true,
            on: true,
            dialed: Which::Confirmed,
            phase: KeyPhase::Sent { since: now },
            now,
            swaps: 0,
        }
    }

    /// The terminal starts again on the same row: the session dials the replacement first.
    fn restarted(mut self) -> Self {
        self.dialed = Which::Replacement;
        self.phase = KeyPhase::Trying {
            key: Which::Replacement,
            since: self.now,
            turns: 0,
        };
        self
    }

    /// Whether the key dialed now is the one the core takes.
    fn ready(&self) -> bool {
        let dialed = match (self.dialed, &self.row.replacement_key) {
            (Which::Replacement, Some(key)) => key.expose(),
            _ => self.row.key.expose(),
        };
        self.up && dialed == self.active
    }

    /// Let `secs` pass, a tick a second, and return whether the change was settled.
    fn run(&mut self, secs: u64) -> bool {
        for _ in 0..secs {
            self.now += Duration::from_secs(1);
            let seen = self.on.then(|| Seen {
                ready: self.ready(),
                accepted: false,
            });
            match step(&self.phase, seen, self.now) {
                Some(Step::Dial(key)) => {
                    let turns = match self.phase {
                        KeyPhase::Trying { turns, .. } => turns + 1,
                        _ => 0,
                    };
                    self.swaps += u32::from(turns > 0);
                    self.dialed = key;
                    self.phase = KeyPhase::Trying {
                        key,
                        since: self.now,
                        turns,
                    };
                }
                Some(Step::Settle(key)) => {
                    settle_row(&mut self.row, key);
                    self.dialed = Which::Confirmed;
                    return true;
                }
                Some(Step::Stay) => self.phase.wait_again(self.now),
                None => {}
            }
        }
        false
    }
}

/// The core took the new key: it becomes the row's only one, without the old one being tried.
#[test]
fn an_accepted_key_replaces_the_old_one() {
    let mut world = World::sent("old", "new", "new");
    assert!(world.run(20));
    assert_eq!(world.row.key.expose(), "new");
    assert!(world.row.replacement_key.is_none());
    assert_eq!(world.swaps, 0);
}

/// The core ignored the request: the old key stays, and so does the connection it made. Dialing
/// the new key to find that out would take a trading core off the terminal for a minute.
#[test]
fn an_ignored_request_keeps_the_old_key_and_its_connection() {
    let mut world = World::sent("old", "new", "old");
    assert!(world.run(60));
    assert_eq!(world.row.key.expose(), "old");
    assert!(world.row.replacement_key.is_none());
    assert!(
        matches!(world.phase, KeyPhase::Sent { .. }),
        "never redialed"
    );
}

/// A connection that is up with the old key proves nothing while the change may still be on its way
/// to the core. Read as "the core keeps it", it would drop the only record of the new key a moment
/// before the core switches to it.
#[test]
fn an_early_connection_with_the_old_key_proves_nothing() {
    let since = Instant::now();
    let up = Seen {
        ready: true,
        accepted: true,
    };
    let sent = KeyPhase::Sent { since };
    let almost = since + SEND_WAIT - Duration::from_secs(1);
    assert_eq!(step(&sent, Some(up), almost), None);
    assert_eq!(
        step(&sent, Some(up), since + SEND_WAIT),
        Some(Step::Settle(Which::Confirmed))
    );
}

/// A core switched off for an hour in the middle of a change is dialed afresh when it is on again.
/// Were the hour counted against the key it starts with, the first look would cut that dial off.
#[test]
fn a_switched_off_core_gets_its_whole_wait_back() {
    let mut world = World::sent("old", "new", "new").restarted();
    world.up = false;
    world.on = false;
    assert!(!world.run(3600));
    assert_eq!(world.swaps, 0, "nothing is dialed while the core is off");
    world.on = true;
    assert!(!world.run(TRY_WAIT.as_secs() - 1));
    assert_eq!(world.swaps, 0, "the key has its whole wait");
    world.up = true;
    assert!(world.run(1));
    assert_eq!(world.row.key.expose(), "new");
}

/// A change must not start under a move, which carries the present key to the new server, nor
/// beside an update, which takes the dropped link for its own. Both give the button back after.
#[test]
fn a_move_or_an_update_holds_the_key() {
    use moon_core::session::core_update::CoreUpdateOutcome;
    for phase in [MovePhase::Running, MovePhase::Refused, MovePhase::Waiting] {
        assert_eq!(engaged(Some(&phase), None), Some(KeyStart::Moving));
    }
    let queued = CoreUpdatePhase::Queued {
        lane: std::net::Ipv4Addr::LOCALHOST.into(),
        held: false,
        not_ready_since: None,
    };
    assert_eq!(engaged(None, Some(&queued)), Some(KeyStart::Updating));
    let moved = MovePhase::Done {
        address: "198.51.100.7:3000".into(),
    };
    let updated = CoreUpdatePhase::Done(CoreUpdateOutcome::Succeeded {
        from: Some(1),
        to: 2,
        to_suffix: None,
    });
    assert_eq!(engaged(Some(&moved), Some(&updated)), None);
}

/// An outcome that could not be saved is saved later, not left until the next start.
#[test]
fn an_unsaved_outcome_is_tried_again() {
    let since = Instant::now();
    let phase = KeyPhase::Unsaved {
        key: Which::Replacement,
        since,
        reason: "disk full".into(),
    };
    let down = Seen {
        ready: false,
        accepted: false,
    };
    assert!(phase.open());
    assert_eq!(step(&phase, Some(down), since), None);
    assert_eq!(
        step(&phase, Some(down), since + TRY_WAIT),
        Some(Step::Settle(Which::Replacement))
    );
    // Also while the core is switched off: the proof is there, and a save needs no connection.
    assert_eq!(
        step(&phase, None, since + TRY_WAIT),
        Some(Step::Settle(Which::Replacement))
    );
}

/// Neither key answers while the core is away. Both must outlast any wait, and the change settles
/// by itself whichever key the core comes back with.
#[test]
fn a_silent_core_keeps_both_keys_until_it_returns() {
    for (active, left) in [("new", "new"), ("old", "old")] {
        let mut world = World::sent("old", "new", active);
        world.up = false;
        assert!(!world.run(3600));
        assert!(world.swaps > 2, "the keys must take turns");
        assert_eq!(world.row.key.expose(), "old");
        assert_eq!(
            world.row.replacement_key.as_ref().map(Secret::expose),
            Some("new")
        );
        world.up = true;
        assert!(world.run(300));
        assert_eq!(world.row.key.expose(), left);
        assert!(world.row.replacement_key.is_none());
    }
}

/// The terminal was closed half-way: the stored pair alone must lead to the working key, whether
/// or not the core had made the switch.
#[test]
fn a_restart_in_the_middle_settles_from_the_stored_pair() {
    for active in ["new", "old"] {
        let mut world = World::sent("old", "new", active).restarted();
        assert!(world.run(120));
        assert_eq!(world.row.key.expose(), active);
        assert!(world.row.replacement_key.is_none());
    }
}

/// A core that authorised a key may take minutes to come up; cutting it off for the other key,
/// which it cannot take, would never end.
#[test]
fn a_core_still_coming_up_is_not_cut_off() {
    let since = Instant::now();
    let phase = KeyPhase::Trying {
        key: Which::Replacement,
        since,
        turns: 0,
    };
    let coming_up = Seen {
        ready: false,
        accepted: true,
    };
    let late = since + TRY_WAIT * 5;
    assert_eq!(step(&phase, Some(coming_up), late), Some(Step::Stay));
}

/// Saving a Settings draft opened before the change must not write the replacement away: it may be
/// the only key the core still takes. A key the user typed there is their decision, and ends it.
#[test]
fn saving_an_older_draft_keeps_the_open_change() {
    let mut saved = row("old");
    saved.replacement_key = Some(Secret::new("new"));
    let mut draft = [row("old")];
    keep_open_changes(&mut draft, std::slice::from_ref(&saved));
    assert_eq!(
        draft[0].replacement_key.as_ref().map(Secret::expose),
        Some("new")
    );
    let mut typed = saved.clone();
    typed.key = Secret::new("typed");
    let mut draft = [typed];
    keep_open_changes(&mut draft, &[saved]);
    assert!(draft[0].replacement_key.is_none());
}

/// The same draft must not bring the replaced key back once the change is settled: its row follows,
/// however it came to hold the old key, while a key the user typed there stays.
#[test]
fn an_open_draft_follows_the_settled_key() {
    let mut typed = row("typed");
    typed.uid = 8;
    let mut draft = [row("old"), typed];
    let (old, new) = (Secret::new("old"), Secret::new("new"));
    follow_key(&mut draft, 7, &old, &new);
    follow_key(&mut draft, 8, &old, &new);
    assert_eq!(draft[0].key.expose(), "new");
    assert_eq!(draft[1].key.expose(), "typed");
}

/// No wording of any state may quote a key, and the station is offered only once it has lost the
/// core — and only where there is one.
#[test]
fn the_notice_offers_the_station_after_success_only() {
    let _locale = crate::test_locale::force("en");
    let job = |phase| KeyJob {
        phase,
        station: None,
        station_failed: false,
    };
    let offered = |phase, station| text::notice(&job(phase), false, station).to_station;
    assert!(offered(KeyPhase::Changed, true));
    assert!(!offered(KeyPhase::Changed, false));
    assert!(!offered(KeyPhase::Kept, true));
    let mut sent = job(KeyPhase::Changed);
    sent.station = Some("The station took it.".into());
    let notice = text::notice(&sent, false, true);
    assert!(!notice.to_station, "one click sends it once");
    assert!(notice.why.contains("The station took it."));
    sent.station_failed = true;
    assert!(
        text::notice(&sent, false, true).to_station,
        "a refusal may be retried"
    );
}
