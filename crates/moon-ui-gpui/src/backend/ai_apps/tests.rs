//! What the list says of an application: never "connected" without proof of it.

use moon_ai::mcp::local::ClientSeen;
use moon_core::ai_clients::{AiApp, Error, Next, Registration};

use super::{Act, AiApps, AppRow, AppState, for_log, named};

/// A found application and what it has registered. `AiApp::Other` is the one client that can be
/// made without the application installed; which one it is does not matter to the state.
fn list(registration: Result<Registration, Error>) -> AiApps {
    let mut apps = AiApps::new(Err(Error::TimedOut));
    look(&mut apps, None, registration);
    apps
}

/// One finished job: the end of an action, if any, and what is registered after it.
fn look(
    apps: &mut AiApps,
    done: Option<Result<Next, Error>>,
    registration: Result<Registration, Error>,
) {
    let client = AiApp::Other.find().expect("always there");
    let done = done.map(|end| (AiApp::Other, Act::Connect, end));
    apps.take(done, vec![(client, registration)], 1_000);
}

fn row(apps: &AiApps) -> AppRow {
    apps.rows(&[]).remove(0)
}

/// An application's command may print the line of its configuration it stumbled on, and the log goes
/// to other people.
#[test]
fn what_an_application_printed_stays_out_of_the_log() {
    let refused = Error::Refused("invalid line 7: api_key = \"sk-secret\"".to_owned());
    assert!(!for_log(&refused).contains("sk-secret"));
    assert!(for_log(&Error::Local("read config.toml: denied".to_owned())).contains("denied"));
}

/// Regression target: "connected" shown after an application merely opened its confirmation, or a
/// request to confirm that stays once the user has agreed.
#[test]
fn a_confirmation_is_not_a_connection() {
    let mut apps = list(Ok(Registration::Absent));
    assert_eq!(row(&apps).state, AppState::Absent);
    look(&mut apps, Some(Ok(Next::Confirm)), Ok(Registration::Absent));
    assert_eq!(row(&apps).state, AppState::Confirm);
    // Looked again before the user decided.
    look(&mut apps, None, Ok(Registration::Absent));
    assert_eq!(row(&apps).state, AppState::Confirm);
    look(&mut apps, None, Ok(Registration::Current));
    assert_eq!(row(&apps).state, AppState::Connected);
    // Removed in the application itself later: nothing is owed any more.
    look(&mut apps, None, Ok(Registration::Absent));
    assert_eq!(row(&apps).state, AppState::Absent);
}

/// An application that cannot tell what it has installed is connected only once it calls, and a
/// call from before the user was sent to confirm proves nothing.
#[test]
fn only_a_call_proves_an_application_that_cannot_tell() {
    let mut apps = list(Ok(Registration::Unknown));
    assert_eq!(row(&apps).state, AppState::Unknown);
    assert!(!row(&apps).disconnect);
    look(
        &mut apps,
        Some(Ok(Next::Confirm)),
        Ok(Registration::Unknown),
    );
    let found = &apps.found.as_ref().unwrap()[0];
    assert_eq!(found.state(Some(&caller(1_000, None))), AppState::Confirm);
    assert_eq!(found.state(Some(&caller(1_001, None))), AppState::Connected);
    assert_eq!(
        found.state(Some(&caller(125_000, Some(125_000)))),
        AppState::Read(120)
    );
}

/// Registered is not yet working where the running application has to be restarted; taken out is
/// not yet out.
#[test]
fn a_restart_is_owed_both_ways() {
    let mut apps = list(Ok(Registration::Absent));
    look(
        &mut apps,
        Some(Ok(Next::Restart)),
        Ok(Registration::Current),
    );
    assert_eq!(row(&apps).state, AppState::Restart);
    let found = &apps.found.as_ref().unwrap()[0];
    assert_eq!(found.state(Some(&caller(1_001, None))), AppState::Connected);
    look(&mut apps, Some(Ok(Next::Restart)), Ok(Registration::Absent));
    assert_eq!(row(&apps).state, AppState::RestartToLeave);
}

/// What the user made under our name is never offered for overwriting, and another copy of the
/// terminal can be replaced or removed.
#[test]
fn each_registration_offers_only_what_can_be_done() {
    let offers = |registration| {
        let row = row(&list(Ok(registration)));
        (row.connect, row.disconnect)
    };
    assert_eq!(offers(Registration::Absent), (true, false));
    assert_eq!(offers(Registration::Current), (false, true));
    assert_eq!(offers(Registration::Elsewhere("x".into())), (true, true));
    assert_eq!(offers(Registration::Foreign), (false, false));
    assert_eq!(offers(Registration::Unknown), (true, false));
}

/// Connected by hand where this terminal does not read: the row says "not connected", so the call
/// that proves otherwise has to be listed beside it, and only then.
#[test]
fn a_call_is_never_denied_by_a_row() {
    let speaks = |apps: &AiApps| apps.found.as_ref().unwrap()[0].speaks_for_callers();
    let mut apps = list(Ok(Registration::Absent));
    assert!(!speaks(&apps));
    look(&mut apps, Some(Ok(Next::Restart)), Ok(Registration::Absent));
    assert!(
        speaks(&apps),
        "still running from before it was disconnected"
    );
    // Disconnected with nothing left to do: its call from before is no news either.
    look(&mut apps, Some(Ok(Next::Nothing)), Ok(Registration::Absent));
    assert!(speaks(&apps));
    assert_eq!(row(&apps).state, AppState::Absent);
    assert!(speaks(&list(Ok(Registration::Current))));
    assert!(speaks(&list(Ok(Registration::Unknown))));
}

/// A call is drawn by the minute: otherwise every call of a busy client repaints the page.
#[test]
fn calls_within_one_minute_draw_the_same() {
    let apps = list(Ok(Registration::Absent));
    let calls = |ms| {
        let seen = [ClientSeen {
            name: "some-agent".into(),
            seen_ms: ms,
            read_ms: Some(ms),
        }];
        apps.others(&seen)
    };
    assert_eq!(calls(60_000)[0].read, Some(60));
    assert!(calls(60_000)[0].connected);
    assert_eq!(calls(60_000), calls(119_999));
    assert_ne!(calls(60_000), calls(120_000));
}

/// The names read in the applications themselves, where one holds another's word.
#[test]
fn applications_are_told_by_the_names_they_call_themselves() {
    for (name, app) in [
        ("claude-code", AiApp::ClaudeCode),
        ("claude-ai", AiApp::ClaudeDesktop),
        ("codex-mcp-client", AiApp::ChatGpt),
        ("cursor-vscode", AiApp::Cursor),
        ("Visual Studio Code", AiApp::VsCode),
        ("antigravity-client", AiApp::Antigravity),
    ] {
        assert_eq!(named(name), Some(app), "{name}");
    }
    assert_eq!(named("some-agent"), None);
}

/// A client that last called at `seen_ms` and read the cores at `read_ms`.
fn caller(seen_ms: i64, read_ms: Option<i64>) -> ClientSeen {
    ClientSeen {
        name: "any".into(),
        seen_ms,
        read_ms,
    }
}

/// Regression target: a file path and the system's own words shown to the user in place of what
/// failed and what to do about it.
#[test]
fn a_failure_is_told_without_its_raw_text() {
    let raw = || Error::Local(r"read C:\Users\x\config.toml: os error 5".into());
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let mut apps = list(Ok(Registration::Absent));
        look(&mut apps, Some(Err(raw())), Ok(Registration::Absent));
        let acted = row(&apps).state;
        let read = row(&list(Err(raw()))).state;
        assert_ne!(acted, read, "{language:?}: what failed is not told apart");
        for state in [acted, read] {
            let AppState::Failed(text) = state else {
                panic!("{language:?}: {state:?}");
            };
            assert!(text.contains(AiApp::Other.name()), "{language:?}: {text}");
            assert!(!text.contains("os error"), "{language:?}: {text}");
        }
    }
}
