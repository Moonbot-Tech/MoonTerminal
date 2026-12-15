//! The change is replayed against a model of the core — one active key, up or down — through the
//! same decisions the backend takes, so each scenario ends where the user would find it.

use std::net::Ipv4Addr;

use moon_core::config::TransportVersion;
use moon_core::core_move::key_packet::ConnectionPacket;

use super::*;

const CORE_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);

/// A fresh key naming `ip`, as MoonBot exports it.
fn key(ip: Ipv4Addr) -> String {
    ConnectionPacket::generate(ip, 3000, TransportVersion::V0)
        .unwrap()
        .export()
        .unwrap()
}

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
        row.key_change = Some(KeyChange::Replacement(Secret::new(new)));
        let now = Instant::now();
        Self {
            row,
            active: active.to_owned(),
            up: true,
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
        let dialed = match (self.dialed, &self.row.key_change) {
            (Which::Replacement, Some(KeyChange::Replacement(key))) => key.expose(),
            _ => self.row.key.expose(),
        };
        self.up && dialed == self.active
    }

    /// Let `secs` pass, a tick a second, and return whether the change was settled.
    fn run(&mut self, secs: u64) -> bool {
        for _ in 0..secs {
            self.now += Duration::from_secs(1);
            let seen = Seen {
                ready: self.ready(),
                accepted: false,
            };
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
                Some(Step::Stay) | None => {}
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
    assert!(world.row.key_change.is_none());
    assert_eq!(world.swaps, 0);
}

/// The core ignored the request: the old key stays, and so does the connection it made. Dialing
/// the new key to find that out would take a trading core off the terminal for a minute.
#[test]
fn an_ignored_request_keeps_the_old_key_and_its_connection() {
    let mut world = World::sent("old", "new", "old");
    assert!(world.run(60));
    assert_eq!(world.row.key.expose(), "old");
    assert!(world.row.key_change.is_none());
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
    let second = Duration::from_secs(1);
    let confirmed = Some(Step::Settle(Which::Confirmed));
    for (phase, wait) in [
        (KeyPhase::Sent { since }, SEND_WAIT),
        (KeyPhase::Unread { since }, SERVER_WAIT),
    ] {
        assert_eq!(step(&phase, up, since + wait - second), None);
        assert_eq!(step(&phase, up, since + wait), confirmed);
    }
    for read_only in [true, false] {
        let asking = KeyPhase::Asking { read_only };
        assert_eq!(step(&asking, up, since + SERVER_WAIT * 2), None);
    }
}

/// The server naming the old key closes a change only when the command to replace it is over: one
/// whose connection broke, or whose window is gone, may still be running there.
#[test]
fn the_old_key_is_final_only_after_the_command_is_over() {
    let told = KeyPhase::Asking { read_only: false };
    let read = KeyPhase::Asking { read_only: true };
    let refused = CmdError::Refused("the core is a client".into());
    let broken = CmdError::Ssh("connection lost".into());
    let soon = Duration::from_secs(5);
    assert!(answer_is_final(&told, Some(&refused), soon));
    assert!(answer_is_final(&told, None, soon));
    // However long the change has waited in the queue, the command itself may have just begun.
    assert!(!answer_is_final(&told, Some(&broken), SERVER_WAIT * 2));
    assert!(!answer_is_final(&read, None, soon));
    assert!(answer_is_final(&read, None, SERVER_WAIT));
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
    assert_eq!(step(&phase, down, since), None);
    assert_eq!(
        step(&phase, down, since + TRY_WAIT),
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
            world
                .row
                .key_change
                .as_ref()
                .and_then(KeyChange::replacement)
                .map(Secret::expose),
            Some("new")
        );
        world.up = true;
        assert!(world.run(300));
        assert_eq!(world.row.key.expose(), left);
        assert!(world.row.key_change.is_none());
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
        assert!(world.row.key_change.is_none());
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
    assert_eq!(step(&phase, coming_up, late), Some(Step::Stay));
}

/// The server's answer was lost, or the terminal died before it: asked again, the core's own word
/// decides. The new key must not lead away from where this terminal reaches the core.
#[test]
fn the_active_key_settles_a_lost_answer() {
    let current = ConnectionPacket::generate(CORE_IP, 3000, TransportVersion::V0).unwrap();
    let row = row(&current.export().unwrap());
    assert!(matches!(answer(&row, None), Answer::Unread));
    // Exported again, the same key is another text.
    let again = current.export().unwrap();
    assert!(matches!(answer(&row, Some(&again)), Answer::Same));
    let new = key(CORE_IP);
    assert!(matches!(
        answer(&row, Some(&format!("{new}\n"))),
        Answer::New { key, address: None } if key.expose() == new
    ));
    let inside = key(Ipv4Addr::new(10, 0, 0, 5));
    assert!(matches!(
        answer(&row, Some(&inside)),
        Answer::New { address: Some(address), .. } if address == "198.51.100.7:3000"
    ));
}

/// Only a command known not to have reached the core may close a change as "nothing happened".
/// One whose worker vanished may have changed the key.
#[test]
fn a_vanished_command_is_not_taken_for_a_refusal() {
    let failed = CmdPhase::Failed(CmdError::Ssh("no route".into()));
    assert!(matches!(
        ended_unanswered(Some(&failed), false),
        Some((true, Some(_)))
    ));
    assert!(matches!(
        ended_unanswered(Some(&failed), true),
        Some((false, Some(_)))
    ));
    for gone in [Some(&CmdPhase::Idle), None] {
        assert!(matches!(ended_unanswered(gone, false), Some((false, None))));
    }
    let running = CmdPhase::Running {
        since: Instant::now(),
        seen: None,
    };
    assert!(ended_unanswered(Some(&running), false).is_none());
}

/// Saving a Settings draft opened before the change must not write the replacement away: it may be
/// the only key the core still takes. A key the user typed there is their decision, and ends it.
#[test]
fn saving_an_older_draft_keeps_the_open_change() {
    let mut saved = row("old");
    saved.key_change = Some(KeyChange::Replacement(Secret::new("new")));
    let mut draft = [row("old")];
    keep_open_changes(&mut draft, std::slice::from_ref(&saved));
    assert_eq!(
        draft[0]
            .key_change
            .as_ref()
            .and_then(KeyChange::replacement)
            .map(Secret::expose),
        Some("new")
    );
    let mut typed = saved.clone();
    typed.key = Secret::new("typed");
    let mut draft = [typed];
    keep_open_changes(&mut draft, &[saved]);
    assert!(draft[0].key_change.is_none());
}

/// No wording of any state may quote a key, and the station is offered only once it has lost the
/// core — and only where there is one.
#[test]
fn the_notice_offers_the_station_after_success_only() {
    let _locale = crate::test_locale::force("en");
    let job = |phase| KeyJob {
        phase,
        since: Instant::now(),
        on_server: true,
        reason: None,
        station: None,
        station_failed: false,
    };
    let offered = |phase, station| text::notice(&job(phase), station).to_station;
    assert!(offered(KeyPhase::Changed, true));
    assert!(!offered(KeyPhase::Changed, false));
    assert!(!offered(KeyPhase::Kept, true));
    let since = Instant::now();
    assert!(!offered(KeyPhase::Unread { since }, true));
    let mut sent = job(KeyPhase::Changed);
    sent.station = Some("The station took it.".into());
    let notice = text::notice(&sent, true);
    assert!(!notice.to_station, "one click sends it once");
    assert!(notice.why.contains("The station took it."));
    sent.station_failed = true;
    assert!(
        text::notice(&sent, true).to_station,
        "a refusal may be retried"
    );
}
