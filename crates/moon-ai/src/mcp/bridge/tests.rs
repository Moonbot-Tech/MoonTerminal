//! What the owner-side tools put into an answer, without a live core.

use super::*;

/// Explicit report ids stay exact and subject to the subsequent access check.
#[test]
fn filter_cores_keep_large_ids_exact() {
    let cfg = AppConfig::headless(Vec::new());
    let named = json!(["18446744073709551615", "3"]);
    assert_eq!(
        readable(&cfg, |_| false, &named).unwrap(),
        vec![u64::MAX, 3]
    );
    assert!(readable(&cfg, |_| true, &json!([3])).is_err());
    assert!(readable(&cfg, |_| true, &json!([])).unwrap().is_empty());
}

#[test]
fn observed_start_state_preserves_unknown_and_independent_agreement() {
    let unknown = trading_observation(true, 1, None, Some(true));
    assert_eq!(unknown["runtime_started"], true);
    assert!(unknown["requested_state_observed"].is_null());
    let observed = trading_observation(true, 1, Some(true), Some(true));
    assert_eq!(observed["requested_state_observed"], true);
    assert!(observed["causal_confirmation"].is_null());
    assert_eq!(
        trading_observation(true, 2, Some(false), None)["requested_state_observed"],
        false
    );
}

/// Accepts every check and records nothing: the deadline test needs an operation, not a caller.
struct NoAudit;

impl ActionAccess for NoAudit {
    /// A fixed MCP grant; no identity check depends on it here.
    fn identity(&self) -> ActionIdentity {
        ActionIdentity::Mcp("fixture".into())
    }

    /// Every scope is allowed.
    fn check(&self, _scope: Scope, _core: u64) -> Result<()> {
        Ok(())
    }

    /// Admission is not under test.
    fn audit(&self, _entry: AuditEntry) -> Result<()> {
        Ok(())
    }

    /// Outcomes are not under test.
    fn audit_outcome(&self, _operation: &str, _outcome: &str) -> Result<()> {
        Ok(())
    }
}

/// A Start/Stop the core never answered ends submitted and unconfirmed at its deadline, and
/// its confirmation is taken from the feed until then; any other pending wait is left alone.
#[test]
fn unanswered_start_stop_stays_unconfirmed_at_its_deadline() {
    let now = Instant::now();
    let (send, receipt) = mpsc::sync_channel(2);
    let mut operation = Operation {
        who: Arc::new(NoAudit),
        core: 79,
        epoch: 5,
        incarnation: 11,
        origin: None,
        action: Action::OrderCancel { uid: 234 },
        expected: json!({}),
        expires: now + Duration::from_secs(30),
        retain_until: now + Duration::from_secs(60),
        submitted: true,
        receipt: Some(receipt),
        admission: None,
        result: json!({"status":"queued_in_station"}),
        sent: Vec::new(),
        outcomes: BTreeMap::new(),
        trace: None,
    };
    send.send(Ok(Receipt::from(
        json!({"status":"submitted","pending":true,"execution_confirmed":false}),
    )))
    .unwrap();
    operation.result = operation.take_receipt().unwrap();
    assert!(
        operation.receipt.is_some(),
        "a pending answer keeps the channel"
    );

    // An order cancel never waits for a Start/Stop receipt.
    assert!(
        operation
            .start_stop_unanswered(now + Duration::from_secs(60))
            .is_none()
    );

    operation.action = Action::Trading { running: true };
    assert!(operation.start_stop_unanswered(now).is_none());
    let late = operation
        .start_stop_unanswered(now + Duration::from_secs(30))
        .unwrap();
    assert_eq!(late["status"], "submitted");
    assert_eq!(late["execution_confirmed"], false);
    assert!(operation.receipt.is_none());
    assert!(!operation.awaiting_evidence());

    // The feed's confirmation before the deadline is read instead.
    let (send, receipt) = mpsc::sync_channel(2);
    operation.receipt = Some(receipt);
    operation.result = json!({"status":"submitted","pending":true,"execution_confirmed":false});
    send.send(Ok(Receipt::from(
        json!({"status":"confirmed","execution_confirmed":true}),
    )))
    .unwrap();
    let confirmed = operation.take_receipt().unwrap();
    assert_eq!(confirmed["execution_confirmed"], true);
    assert!(operation.receipt.is_none());
    assert!(
        operation
            .start_stop_unanswered(now + Duration::from_secs(60))
            .is_none()
    );
}

/// Regression target: the overview repeating every core's full status, 9.5 KB for 28 cores read
/// first in every conversation.
#[test]
fn an_overview_row_carries_only_departures_from_normal() {
    let healthy = json!({"core":"1","connection":"Ready","stale":false,"connection_epoch":3,"version":"7.73","trading":true,
        "runtime_started":true,"autodetect":false,"cpu_percent":4.0,"memory_mb":300,"transport_round_trip_ms":40,
        "exchange_order_latency_ms":90,"strategy_count":12,"report_sync":null,"problems":0});
    assert_eq!(
        brief(&healthy),
        json!({"core":"1","connection":"Ready","trading":true,"problems":0})
    );
    let mut troubled = healthy.clone();
    troubled["stale"] = json!(true);
    troubled["runtime_started"] = json!(false);
    troubled["report_sync"] = json!("ReportSyncProgress { rows: 5 }");
    let row = brief(&troubled);
    assert_eq!(row["stale"], true);
    assert_eq!(row["runtime_started"], false);
    assert_eq!(row["report_catch_up"], true);
    // A core Station has no state for keeps its unknowns as null rather than dropping out.
    let unavailable = brief(&json!({"core":"2","connection":"unavailable","stale":true}));
    assert_eq!(unavailable["connection"], "unavailable");
    assert!(unavailable["trading"].is_null());
    assert!(
        unavailable.get("runtime_started").is_none(),
        "unknown is not stopped"
    );
}

/// A Compact core loads only its whitelisted markets, so the overview names it — and only it: a
/// full core or one that reported no mode adds nothing to the row.
#[test]
fn an_overview_row_names_a_compact_core() {
    let base = json!({"core":"1","connection":"Ready","stale":false,"trading":true,"problems":0});
    let mut compact = base.clone();
    compact["compact"] = json!(true);
    assert_eq!(brief(&compact)["compact"], true);
    let mut full = base.clone();
    full["compact"] = json!(false);
    assert!(brief(&full).get("compact").is_none());
    assert!(brief(&base).get("compact").is_none(), "no mode reported");
}

/// Regression target: scrubbing the core's text with the log-line filter, which blanked a problem
/// about an exchange key whole, the one place its words must stay.
#[test]
fn a_problem_about_an_api_key_keeps_its_words() {
    let cfg = AppConfig::headless(Vec::new());
    let text = "Exchange rejected the API key: IP not whitelisted, check key secret permissions";
    assert_eq!(scrub(text, &cfg), text);
}

/// A list that never came is not a clean core.
#[test]
fn no_problem_list_is_unknown_not_healthy() {
    let keep = |text: &str| text.to_owned();
    let unknown = problems(&moon_core::feed::CoreProblems::default(), true, keep);
    assert_eq!(unknown["known"], false);
    assert!(unknown["count"].is_null());
    let none = problems(
        &moon_core::feed::CoreProblems {
            supported: true,
            items: Vec::new(),
        },
        true,
        keep,
    );
    assert_eq!(none["known"], true);
    assert_eq!(none["count"], 0);
}

/// Regression target: a disconnected core's last list read as current. The store keeps it across a
/// plain disconnect.
#[test]
fn a_disconnected_cores_list_is_marked_stale() {
    let list = moon_core::feed::CoreProblems {
        supported: true,
        items: Vec::new(),
    };
    let answer = problems(&list, false, |text| text.to_owned());
    assert_eq!(answer["stale"], true);
    assert!(
        answer["interpretation"]
            .as_str()
            .unwrap()
            .contains("disconnected")
    );
}

/// One sent revision of strategy `id`.
fn sent(id: u64) -> SentRevision {
    SentRevision {
        id,
        version: 1,
        last_date: 10,
    }
}

/// A batch reads as confirmed only when every strategy is: one answer missing makes the whole
/// operation unknown, and that strategy is named under it rather than dropped.
#[test]
fn a_batch_reports_its_worst_outcome_and_names_every_strategy() {
    let outcomes = BTreeMap::from([
        (1, json!({"status":"confirmed"})),
        (
            2,
            json!({"status":"adjusted","kept_by_core":[{"field":"OrderSize"}],"kept_by_core_count":19}),
        ),
    ]);
    let result = strategy_result(&[sent(1), sent(2), sent(3)], &outcomes, Some("timeout"));
    assert_eq!(result["status"], "unknown");
    assert_eq!(result["execution_confirmed"], false);
    assert_eq!(result["strategies"]["confirmed"], json!(["1"]));
    assert_eq!(result["strategies"]["adjusted"], json!(["2"]));
    assert_eq!(result["strategies"]["unknown"], json!(["3"]));
    assert_eq!(result["adjusted"][0]["id"], "2");
    assert_eq!(result["adjusted"][0]["kept_by_core_count"], 19);
    assert_eq!(result["reason"], "timeout");
    let absent = BTreeMap::from([(
        1,
        json!({"status":"confirmed","echo":{"requested_state_observed":false}}),
    )]);
    let receipt = strategy_result(&[sent(1)], &absent, None);
    assert_eq!(receipt["status"], "confirmed");
    assert_eq!(receipt["execution_confirmed"], false);
    let all = BTreeMap::from([(
        1,
        json!({"status":"confirmed","echo":{"requested_state_observed":true}}),
    )]);
    let confirmed = strategy_result(&[sent(1)], &all, None);
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(confirmed["execution_confirmed"], true);
}

/// Adjusted strategies past the detail bound are counted, not listed, so the result stays small.
#[test]
fn adjusted_details_are_bounded_and_counted() {
    let ids: Vec<u64> = (0..(MAX_ADJUSTED_DETAILS as u64 + 7)).collect();
    let outcomes: BTreeMap<u64, Value> = ids
        .iter()
        .map(|id| (*id, json!({"status":"adjusted","kept_by_core":[]})))
        .collect();
    let sent: Vec<SentRevision> = ids.iter().map(|id| sent(*id)).collect();
    let result = strategy_result(&sent, &outcomes, None);
    assert_eq!(
        result["adjusted"].as_array().map(Vec::len),
        Some(MAX_ADJUSTED_DETAILS)
    );
    assert_eq!(result["adjusted_details_omitted"], 7);
}

/// `strategy_compare` reads a space-separated coin list (#1448) coin by coin, the way the
/// preview does: the second strategy lacks exactly GALA, not one whole-field item.
#[test]
fn a_space_separated_list_is_compared_coin_by_coin() {
    let rest = (0..40)
        .map(|i| format!("C{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let strategy = |coins: String| BTreeMap::from([("CoinsBlackList".to_string(), coins)]);
    let found = [
        ("1:7".to_string(), strategy(format!("ANC GALA {rest}"))),
        ("2:7".to_string(), strategy(format!("ANC {rest}"))),
    ];
    let answer = compare("Night", &found, false);
    let list = &answer["differing_fields"]["CoinsBlackList"];
    assert_eq!(list["1:7"]["items"], 42);
    assert_eq!(list["2:7"]["items"], 41);
    assert_eq!(list["2:7"]["missing_from_first"], json!(["GALA"]));
    assert_eq!(list["2:7"]["not_in_first"], json!([]));
    let mut different = found.clone();
    different[1].1 = strategy(rest.replace('C', "D"));
    let answer = compare("Night", &different, false);
    let diff = &answer["differing_fields"]["CoinsBlackList"]["2:7"];
    assert_eq!(diff["not_in_first_count"], 40);
    assert_eq!(diff["missing_from_first_count"], 42);
    for key in ["not_in_first", "missing_from_first"] {
        assert_eq!(diff[key].as_array().unwrap().len(), 20);
    }
}

/// A long free-text field is not a coin list: two comments of words without commas compare as one
/// item each, the whole text, as before #1448.
#[test]
fn a_long_comment_is_compared_as_its_whole_text() {
    let first = "watch the big green candles before the night session and do not chase anything that has already doubled today";
    let second = "do not chase anything that has already doubled today and watch the big green candles before the night session";
    let strategy = |text: &str| BTreeMap::from([("Comment".to_string(), text.to_string())]);
    let found = [
        ("1:7".to_string(), strategy(first)),
        ("2:7".to_string(), strategy(second)),
    ];
    let answer = compare("Night", &found, false);
    let comment = &answer["differing_fields"]["Comment"];
    assert_eq!(comment["2:7"]["items"], 1);
    assert_eq!(
        comment["2:7"]["not_in_first"],
        json!([second.to_ascii_uppercase()])
    );
    assert_eq!(
        comment["2:7"]["missing_from_first"],
        json!([first.to_ascii_uppercase()])
    );
}

/// Compact mode must be opt-in and must not remove the full guide from legacy callers.
#[test]
fn schema_context_keeps_legacy_full_and_explicit_compact_reads() {
    let knowledge: super::super::knowledge::Snapshot = serde_json::from_value(json!({
        "revision":"a".repeat(40),"checked_ms":0,"documents":{
            "reference/station-mcp-guide.md":"# Guide\n## Strategies\nRead exact saved values.\n## Orders\nOther.",
            "reference/params/index.tsv":"HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\tWait in milliseconds.",
            "reference/params/02-detectors.md":"# Detectors\n## 2. Hook\nKeep the whole event window."
        }})).unwrap();
    let original = json!({"fields":[{"name":"HookRollBackWait","default":null}],"kinds":[{"id":20,"name":"MoonHook"}],"next_offset":1});
    let mut legacy = original.clone();
    schema_context(
        &mut legacy,
        &json!({"field":"HookRollBackWait"}),
        &knowledge,
    );
    assert_eq!(legacy["kinds"], original["kinds"]);
    assert_eq!(
        legacy["fields"], original["fields"],
        "documentation must not replace null live defaults"
    );
    assert_eq!(
        legacy["task_context"]["text"],
        "## Strategies\nRead exact saved values."
    );
    assert_eq!(
        legacy["parameter_reference"]["meaning"],
        "Wait in milliseconds."
    );
    let mut compact = original.clone();
    schema_context(
        &mut compact,
        &json!({"field":"HookRollBackWait","compact":true}),
        &knowledge,
    );
    assert!(compact.get("kinds").is_none());
    assert!(compact["task_context"].get("text").is_none());
    assert_eq!(compact["fields"], original["fields"]);
    assert_eq!(
        compact["parameter_reference"],
        legacy["parameter_reference"]
    );
    assert_eq!(compact["task_context"]["next"]["tool"], "knowledge_read");
    let mut no_match = json!({"fields":[],"kinds":[]});
    schema_context(
        &mut no_match,
        &json!({"field":"Hook","compact":true}),
        &knowledge,
    );
    assert!(no_match.get("parameter_reference").is_none());
    let mut prefix = original;
    schema_context(
        &mut prefix,
        &json!({"field_prefix":"Hook","compact":true}),
        &knowledge,
    );
    assert!(
        prefix.get("parameter_reference").is_none(),
        "do not multiply references across discovery pages"
    );
}

#[test]
fn schema_kind_context_turns_section_batches_into_exact_field_reads() {
    let knowledge = super::super::knowledge::Snapshot::default();
    let mut schema = json!({"kind":{"id":23},
        "common_fields":{"order":["EmulatorMode"],"trigger":[]},
        "sections":[{"section":"Watcher","fields":2,"fields_read":[["WatchMinVolume"],["WatchPriceDeviation"]]}]});
    let args = json!({"core":"81","view":"kind","strategy_kind":23});
    schema_context(&mut schema, &args, &knowledge);
    let expected_read = |field| {
        json!({"tool":"strategy_schema","arguments":{
        "core":"81","view":"kind","strategy_kind":23,"fields":[field]}})
    };
    assert_eq!(
        schema["common_fields"]["order"],
        expected_read("EmulatorMode")
    );
    assert_eq!(schema["common_fields"]["trigger"], json!([]));
    assert_eq!(schema["sections"][0]["fields"], 2);
    assert_eq!(
        schema["sections"][0]["fields_read"],
        json!([
            expected_read("WatchMinVolume"),
            expected_read("WatchPriceDeviation")
        ])
    );

    let mut selected = json!({"kind":{"id":23},"fields":[{"name":"WatchMinVolume"}]});
    let selected_args = expected_read("WatchMinVolume")["arguments"].clone();
    schema_context(&mut selected, &selected_args, &knowledge);
    assert!(selected.get("sections").is_none());
}

#[tokio::test]
async fn schema_emulator_prerequisite_queues_a_read_of_the_same_cores_settings() {
    use super::super::{LocalClient, local_fixture::read_binding};

    let knowledge = super::super::knowledge::Snapshot::default();
    for core in [79, 81] {
        let mut schema = json!({"kind":{"id":23},"trigger_prerequisites":{
            "requires":"Autotrading or global EmulatorMode","effective":null,
            "evidence":"A strategy EmulatorMode value does not establish the global prerequisite."
        }});
        let evidence = schema["trigger_prerequisites"]["evidence"].clone();
        let core_id = core.to_string();
        schema_context(
            &mut schema,
            &json!({"core":core_id,"view":"kind","strategy_kind":23}),
            &knowledge,
        );
        let prerequisites = &schema["trigger_prerequisites"];
        assert_eq!(prerequisites["evidence"], evidence);
        assert_eq!(prerequisites["effective"], Value::Null);

        let continuation = &prerequisites["global_emulator_read"];
        let name = continuation["tool"].as_str().unwrap().to_owned();
        let arguments = continuation["arguments"].clone();
        let (shared, calls) =
            Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
        let auth = read_binding(core, 1000);
        let client = LocalClient(shared.clone());
        let read = tokio::spawn(async move { client.invoke(auth, name, arguments).await });
        let call = tokio::task::spawn_blocking(move || calls.recv_timeout(Duration::from_secs(2)))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(call.name, "core_state");
        assert_eq!(call.arguments, json!({"core":core_id,"section":"settings"}));
        assert!(call.read_only);
        assert!(call.who.check(&shared, Scope::Read, &[core]).is_ok());
        let settings = json!({"stale":false,"manual_trading":{"emulator":core == 79}});
        assert!(
            call.reply
                .send(Ok(OwnerReply::for_core(core, settings.clone())))
                .is_ok()
        );
        assert_eq!(read.await.unwrap().unwrap(), settings);
    }
}

/// Exercise the shared operation lifecycle with a synthetic Unix identity and feed submission.
mod local_actions {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Revocable fixture binding with an audit history visible to the test.
    struct Access {
        uid: u32,
        allowed: AtomicBool,
        audit: Mutex<Vec<String>>,
    }

    impl Access {
        /// Create a fresh binding so tests can substitute the caller's identity.
        fn for_uid(uid: u32) -> Arc<Self> {
            Arc::new(Self {
                uid,
                allowed: AtomicBool::new(true),
                audit: Mutex::new(Vec::new()),
            })
        }
    }

    impl ActionAccess for Access {
        /// Use the same Unix identity namespace as the native adapter.
        fn identity(&self) -> ActionIdentity {
            ActionIdentity::Unix(self.uid)
        }

        /// Restrict the fixture to core 79 and allow the test to revoke access after enqueue.
        fn check(&self, scope: Scope, core: u64) -> Result<()> {
            ensure!(core == 79 && matches!(scope, Scope::Read | Scope::Trading));
            ensure!(self.allowed.load(Ordering::Acquire), "revoked");
            Ok(())
        }

        /// Expose the admission mark to the fixture feed at handoff.
        fn audit(&self, entry: AuditEntry) -> Result<()> {
            self.audit.lock().unwrap().push(entry.outcome);
            Ok(())
        }

        /// Capture outcome updates without opening a journal file.
        fn audit_outcome(&self, _op: &str, outcome: &str) -> Result<()> {
            self.audit.lock().unwrap().push(outcome.into());
            Ok(())
        }
    }

    /// Seed a retained preview with known identity, epoch and revision without connecting a core.
    fn preview(owner: &mut Owner, who: Arc<dyn ActionAccess>, expires: Instant) {
        owner.operations.insert(
            "fixture-preview".into(),
            Operation {
                who,
                core: 79,
                epoch: 5,
                incarnation: 11,
                origin: None,
                action: Action::OrderCancel { uid: 234 },
                expected: json!({"revision":"fixture-r7","uid":"234"}),
                expires,
                retain_until: Instant::now() + Duration::from_secs(60),
                submitted: false,
                receipt: None,
                admission: None,
                result: json!({"status":"preview"}),
                sent: Vec::new(),
                outcomes: BTreeMap::new(),
                trace: None,
            },
        );
    }

    /// Only one submission carries the preview revision, and revocation and receipt loss stay visible.
    #[test]
    fn one_apply_retains_revision_checks_live_binding_and_records_unknown() {
        let mut owner = Owner::default();
        let who = Access::for_uid(997);
        let id = "fixture-preview";
        preview(
            &mut owner,
            who.clone(),
            Instant::now() + Duration::from_secs(30),
        );
        let mut queued = None;
        let reply = owner
            .apply(
                who.clone(),
                id,
                |_| Some((5, 11)),
                |core, submission| {
                    assert_eq!(core, 79);
                    assert_eq!(&*who.audit.lock().unwrap(), &["admitted"]);
                    queued = Some(submission);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(reply["result"]["status"], "queued_in_station");
        assert_eq!(reply["reused"], false);
        let submission = queued.unwrap();
        assert_eq!(
            submission.expected,
            json!({"revision":"fixture-r7","uid":"234"})
        );
        assert!((submission.authorization.0)());

        let replay = owner
            .apply(
                who.clone(),
                id,
                |_| Some((5, 11)),
                |_, _| panic!("a known preview ID must never dispatch twice"),
            )
            .unwrap();
        assert_eq!(replay["operation_id"], reply["operation_id"]);
        assert_eq!(replay["reused"], true);

        // A grant can be revoked while the feed has the admitted submission queued.
        who.allowed.store(false, Ordering::Release);
        assert!(!(submission.authorization.0)());
        drop(submission);
        let operation = owner.operations.get_mut(id).unwrap();
        let lost = operation.take_receipt().unwrap();
        assert_eq!(lost["status"], "unknown");
        assert!(lost["reason"].as_str().unwrap().contains("do not retry"));
    }

    /// Each failed admission guard leaves the feed and journal untouched.
    #[test]
    fn foreign_identity_stale_epoch_and_expiry_never_dispatch() {
        let mut owner = Owner::default();
        let who = Access::for_uid(997);
        let id = "fixture-preview";
        preview(
            &mut owner,
            who.clone(),
            Instant::now() + Duration::from_secs(30),
        );
        let unexpected = |_, _| panic!("unadmitted preview must never dispatch");
        let err = owner
            .apply(Access::for_uid(998), id, |_| Some((5, 11)), unexpected)
            .unwrap_err();
        assert!(err.to_string().contains("another authorization"));
        let err = owner
            .apply(who.clone(), id, |_| Some((6, 11)), unexpected)
            .unwrap_err();
        assert!(err.to_string().contains("connection changed"));
        let err = owner
            .apply(who.clone(), id, |_| Some((5, 12)), unexpected)
            .unwrap_err();
        assert!(err.to_string().contains("incarnation"));
        owner.operations.get_mut(id).unwrap().expires = Instant::now();
        let err = owner
            .apply(who.clone(), id, |_| Some((5, 11)), unexpected)
            .unwrap_err();
        assert!(err.to_string().contains("expired"));
        assert!(who.audit.lock().unwrap().is_empty());
    }

    /// A reused core ID and epoch cannot make an old feed reply or completed receipt current.
    #[test]
    fn recreated_core_at_epoch_zero_preserves_only_completed_historical_evidence() {
        let now = Instant::now();
        let mut store = moon_core::session::CoreStore::default();
        let core = 79;
        store.ensure(core);
        let old = store.core(core).unwrap();
        let mut owner = Owner::default();
        preview(
            &mut owner,
            Access::for_uid(997),
            now + Duration::from_secs(30),
        );
        let operation = owner.operations.get_mut("fixture-preview").unwrap();
        operation.epoch = old.conn_epoch;
        operation.incarnation = old.operation_incarnation();
        operation.submitted = true;
        operation.result = json!({"status":"queued_in_station"});
        let (send, receipt) = mpsc::sync_channel(2);
        operation.receipt = Some(receipt);
        send.send(Ok(Receipt {
            value: json!({"status":"submitted"}),
            admission: None,
            sent: Vec::new(),
        }))
        .unwrap();
        assert!(operation.same_incarnation(store.core(core)));
        store.remove(core);
        store.ensure(core);
        let recreated = store.core(core).unwrap();
        assert_eq!(operation.epoch, recreated.conn_epoch);
        let current = operation.same_incarnation(Some(recreated));
        assert!(!current);

        let pending =
            operation.receipt_view("fixture-preview", current, || panic!("stale core state"));
        assert_eq!(pending["result"]["status"], "unknown");
        assert!(pending["core_state"].is_null());
        let retired = operation.retire_pending().unwrap();
        assert_eq!(retired["status"], "unknown");
        assert!(operation.take_receipt().is_none());

        operation.result =
            json!({"status":"confirmed","confirmation_scope":"saved strategy values"});
        let historical =
            operation.receipt_view("fixture-preview", current, || panic!("stale core state"));
        assert_eq!(historical["result"]["status"], "confirmed");
        assert_eq!(historical["same_core_incarnation"], false);
        assert!(historical["core_state"].is_null());
        assert!(operation.retire_pending().is_none());
    }

    #[test]
    fn pending_strategy_receipt_cannot_resolve_from_the_next_connection() {
        let mut store = moon_core::session::CoreStore::default();
        store.ensure(79);
        let core = store.core_mut(79).unwrap();
        core.apply(moon_core::feed::FeedMsg::Status(
            moon_core::feed::ConnStatus::Ready,
        ));
        let mut owner = Owner::default();
        preview(
            &mut owner,
            Access::for_uid(997),
            Instant::now() + Duration::from_secs(30),
        );
        let operation = owner.operations.get_mut("fixture-preview").unwrap();
        operation.incarnation = core.operation_incarnation();
        operation.epoch = core.conn_epoch;
        operation.submitted = true;
        operation.result = json!({"status":"submitted"});
        operation.sent.push(SentRevision {
            id: 8,
            version: 12,
            last_date: 42,
        });
        operation.expected = json!({"8":{"attributes":{"checked":true}}});
        let no_echo = operation.strategy_resolution(core, |sent, expected| {
            assert_eq!(sent.id, 8);
            assert_eq!(expected["attributes"]["checked"], true);
            None
        });
        assert!(no_echo.is_none());

        core.apply(moon_core::feed::FeedMsg::Status(
            moon_core::feed::ConnStatus::Disconnected,
        ));
        core.apply(moon_core::feed::FeedMsg::Status(
            moon_core::feed::ConnStatus::Ready,
        ));
        assert_eq!(core.conn_epoch, operation.epoch + 1);
        let result = operation
            .strategy_resolution(core, |_, _| panic!("next epoch cannot resolve revision"))
            .unwrap();
        assert_eq!(result["status"], "unknown");
        assert_eq!(result["execution_confirmed"], false);
        assert_eq!(result["strategies"]["unknown"], json!(["8"]));
    }

    /// Observed per-strategy results survive a core removal while unresolved peers stay unknown.
    #[test]
    fn recreated_core_preserves_partial_batch_evidence() {
        let now = Instant::now();
        let mut store = moon_core::session::CoreStore::default();
        store.ensure(79);
        let mut owner = Owner::default();
        preview(
            &mut owner,
            Access::for_uid(997),
            now + Duration::from_secs(30),
        );
        let operation = owner.operations.get_mut("fixture-preview").unwrap();
        operation.incarnation = store.core(79).unwrap().operation_incarnation();
        operation.submitted = true;
        operation.result = json!({"status":"submitted"});
        operation.sent = (1..=4)
            .map(|id| SentRevision {
                id,
                version: 12,
                last_date: 42,
            })
            .collect();
        operation.outcomes.insert(1, json!({"status":"confirmed"}));
        operation.outcomes.insert(
            2,
            json!({"status":"adjusted","kept_by_core":{"SellPrice":2.5}}),
        );
        operation.outcomes.insert(3, json!({"status":"superseded"}));

        store.remove(79);
        store.ensure(79);
        let current = operation.same_incarnation(store.core(79));
        assert!(!current);
        for result in [
            operation.visible_result(current),
            operation.retire_pending().unwrap(),
        ] {
            assert_eq!(result["status"], "unknown");
            assert_eq!(
                result["strategies"],
                json!({
                    "confirmed":["1"],"adjusted":["2"],"superseded":["3"],"unknown":["4"]
                })
            );
            assert_eq!(result["adjusted"][0]["kept_by_core"]["SellPrice"], 2.5);
            assert!(result.get("runtime_read").is_none());
            assert!(result.get("runtime_membership").is_none());
        }
    }

    #[test]
    fn operation_receipts_distinguish_reconnect_from_process_restart() {
        use moon_core::feed::{ConnStatus, FeedMsg};

        let mut store = CoreStore::default();
        store.ensure(79);
        let core = store.core_mut(79).unwrap();
        core.apply(FeedMsg::Status(ConnStatus::Ready));
        let row_incarnation = core.incarnation();
        let mut owner = Owner::default();
        let who = Access::for_uid(997);
        let id = "fixture-preview";
        preview(
            &mut owner,
            who.clone(),
            Instant::now() + Duration::from_secs(30),
        );
        let operation = owner.operations.get_mut(id).unwrap();
        operation.incarnation = core.operation_incarnation();
        operation.epoch = core.conn_epoch;
        operation.action = Action::Trading { running: true };
        operation.submitted = true;
        operation.result = json!({"status":"submitted","execution_confirmed":false,
            "runtime_read":{"tool":"strategy_list"}});

        // A normal link loss changes the connection epoch and keeps the same receipt incarnation.
        core.apply(FeedMsg::Status(ConnStatus::Disconnected));
        core.apply(FeedMsg::Status(ConnStatus::Ready));
        core.apply(FeedMsg::StrategiesRunning(true, None));
        assert_ne!(core.conn_epoch, operation.epoch);
        let same = operation.same_incarnation(Some(core));
        assert!(same);
        let live = operation.receipt_view(id, same, || json!({"connection_epoch":core.conn_epoch}));
        assert_eq!(live["core_state"]["connection_epoch"], core.conn_epoch);
        let observed = operation
            .current_trading_observation(core, || panic!("ready state is already confirmed"))
            .unwrap();
        assert_eq!(observed["connection_epoch"], core.conn_epoch);
        assert_eq!(observed["requested_state_observed"], true);
        assert!(observed["causal_confirmation"].is_null());

        // The connection departure alone cannot tell whether the process restarted.
        core.apply(FeedMsg::Status(ConnStatus::Disconnected));
        assert!(operation.same_incarnation(Some(core)));
        let epoch = core.conn_epoch;
        core.apply(FeedMsg::CoreProcessRestarted);
        assert_eq!(core.incarnation(), row_incarnation);
        assert_eq!(core.conn_epoch, epoch);
        let same = operation.same_incarnation(Some(core));
        assert!(!same);
        core.apply(FeedMsg::Status(ConnStatus::Ready));
        core.apply(FeedMsg::StrategiesRunning(true, None));
        let historical = operation.receipt_view(id, same, || panic!("replacement core state"));
        assert_eq!(historical["same_core_incarnation"], false);
        assert!(historical["core_state"].is_null());
        assert_eq!(historical["result"]["status"], "submitted");
        assert_eq!(historical["result"]["execution_confirmed"], false);
        assert!(historical["result"].get("runtime_read").is_none());
        assert!(
            operation
                .current_trading_observation(core, || panic!("replacement engine observation"))
                .is_none()
        );
        let replay = owner
            .apply(
                who,
                id,
                |_| Some((core.conn_epoch, core.operation_incarnation())),
                |_, _| panic!("reused operation must never dispatch"),
            )
            .unwrap();
        assert_eq!(replay["operation_id"], id);
        assert_eq!(replay["reused"], true);
        assert_eq!(replay["same_core_incarnation"], false);
        assert_eq!(replay["result"], historical["result"]);
    }
}

/// Replayed receipt facts survive removal, while live links follow the original incarnation.
#[test]
fn operation_event_pages_observe_scope_and_current_incarnation() {
    let mut store = CoreStore::default();
    store.ensure(79);
    let initial = store.core(79).unwrap().operation_incarnation();
    let mut owner = Owner::default();
    let mine = ActionIdentity::Mcp("mine".into());
    for _ in 0..100 {
        owner.event(79, None, None, json!({"kind":"core_state_changed"}));
    }
    owner.event(79, Some(ActionIdentity::Mcp("other".into())), Some(initial),
        json!({"kind":"operation_receipt","operation_id":"foreign","result":{"status":"confirmed"}}));
    owner.event(
        79,
        Some(mine.clone()),
        Some(initial),
        json!({"kind":"operation_receipt","operation_id":"operation","result":{"status":"confirmed",
            "strategies":{"confirmed":["9"]},"runtime_read":{"tool":"strategy_list"},
            "runtime_membership":{"active":["9"]}}}),
    );
    let (main, scoped) = owner.read_events(0, &mine, |core| core == 79, &store);
    assert_eq!(scoped, vec![79]);
    assert_eq!(main["events"].as_array().unwrap().len(), 100);
    let cursor = main["events"][99]["cursor"].as_u64().unwrap();
    assert_eq!(main["next_cursor"], cursor);
    assert_eq!(main["gap"], false);
    let second = |store: &CoreStore| owner.read_events(cursor, &mine, |core| core == 79, store).0;
    let read = second(&store);
    assert_eq!(read["events"].as_array().unwrap().len(), 1);
    assert_eq!(read["next_cursor"], cursor + 2);
    let live = &read["events"][0]["event"];
    assert_eq!(live["operation_id"], "operation");
    assert_eq!(live["same_core_incarnation"], true);
    assert_eq!(live["result"]["runtime_read"]["tool"], "strategy_list");
    assert!(
        owner.read_events(cursor, &mine, |_| false, &store).0["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let historical = |store: &CoreStore| {
        let read = second(store);
        let receipt = &read["events"][0]["event"];
        assert_eq!(receipt["same_core_incarnation"], false);
        assert_eq!(receipt["result"]["status"], "confirmed");
        assert_eq!(receipt["result"]["strategies"]["confirmed"], json!(["9"]));
        assert!(receipt["result"].get("runtime_read").is_none());
        assert!(receipt["result"].get("runtime_membership").is_none());
    };
    store
        .core_mut(79)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::CoreProcessRestarted);
    historical(&store);
    store.remove(79);
    historical(&store);
    store.ensure(79);
    assert_ne!(store.core(79).unwrap().operation_incarnation(), initial);
    historical(&store);
}

#[test]
fn stale_event_cursors_restart_from_the_first_visible_row() {
    let store = CoreStore::default();
    let actor = ActionIdentity::Mcp("test".into());
    let mut owner = Owner::default();
    let read = |owner: &Owner, after| owner.read_events(after, &actor, |id| id == 1, &store).0;
    let empty = read(&owner, 300);
    assert_eq!(empty["gap"], true);
    assert_eq!(empty["next_cursor"], 0);
    for i in 0..400 {
        owner.event(1, None, None, json!({"row":i}));
    }
    for stale in [300, owner.sequence + 1] {
        let page = read(&owner, stale);
        assert_eq!(page["gap"], true);
        assert_eq!(page["events"][0]["event"]["row"], 0);
        let cursor = page["next_cursor"].as_u64().unwrap();
        assert!(cursor < 1 << 53);
        let next = read(&owner, cursor);
        assert_eq!(next["gap"], false);
        assert_eq!(next["events"][0]["event"]["row"], 100);
    }
}

#[test]
fn operation_events_are_bound_to_the_actor_and_readable_core() {
    let mut store = CoreStore::default();
    store.ensure(79);
    store.ensure(81);
    let peer = ActionIdentity::Unix(997);
    let grant = ActionIdentity::Mcp("unix:997".into());
    let mut owner = Owner::default();
    for (core, actor, id) in [
        (79, peer.clone(), "own"),
        (81, peer.clone(), "out-of-scope"),
        (79, ActionIdentity::Unix(998), "other-peer"),
        (79, grant.clone(), "mcp"),
    ] {
        owner.event(core, Some(actor), None, json!({"operation_id":id}));
    }
    for (actor, id) in [(&peer, "own"), (&grant, "mcp")] {
        let (visible, scoped) = owner.read_events(0, actor, |core| core == 79, &store);
        assert_eq!(scoped, vec![79]);
        assert_eq!(visible["events"].as_array().unwrap().len(), 1);
        assert_eq!(visible["events"][0]["event"]["operation_id"], id);
    }
}

/// Compare matching strategies and distinguish current no-match from unavailable retained data.
#[test]
fn compare_reports_mixed_saved_snapshot_coverage() {
    let mut retained = CoreData::new();
    retained.apply(moon_core::feed::FeedMsg::Strategies(vec![]));
    let current = |id, size| {
        Ok(vec![StrategyMatch {
            id,
            fields: BTreeMap::from([("OrderSize".into(), String::from(size))]),
        }])
    };
    let down = || anyhow::anyhow!("core is not connected");
    let result = compare_cores(
        "Night",
        [
            (79, current(7, "7"), None),
            (81, Ok(vec![]), None),
            (82, Err(down()), Some(&retained)),
            (83, Err(down()), None),
            (84, current(17, "8"), None),
        ],
        false,
    );
    assert_eq!(result["coverage"]["79"]["status"], "matched");
    assert_eq!(result["coverage"]["81"]["status"], "missing");
    assert_eq!(result["coverage"]["82"]["status"], "stale");
    assert_eq!(result["coverage"]["82"]["retained_rows"], 0);
    assert_eq!(result["coverage"]["83"]["status"], "unavailable");
    assert_eq!(result["strategies"], json!(["79:7", "84:17"]));
    assert_eq!(
        result["differing_fields"]["OrderSize"],
        json!({"79:7":"7","84:17":"8"})
    );

    let empty = compare_cores("Night", [(79, Err(down()), None)], false);
    assert_eq!(empty["strategies"], json!([]));
    assert_eq!(empty["differing_fields"], json!({}));
    assert_eq!(empty["coverage"]["79"]["status"], "unavailable");
}

#[test]
fn balance_page_keeps_the_last_asset_reachable() {
    let mut core = CoreData::default();
    core.assets.rows = (0..101)
        .map(|i| moon_core::feed::AssetRow {
            market: String::new(),
            coin: format!("COIN{i}"),
            quote: "USD".into(),
            listed: 1,
            qty: 1.0,
            qty_full: 1.0,
            price: 0.0,
            value_usdt: 0.0,
            min_lot_usd: 0.0,
            is_quote_asset: false,
            pos_size: 0.0,
            hedge: None,
            leverage: 1,
            pnl_usdt: 0.0,
            pnl_live: false,
        })
        .collect();
    let page = balance_page(&core, 79, 0);
    assert_eq!(page["rows"].as_array().unwrap().len(), 100);
    assert_eq!(page["has_more"], true);
    assert_eq!(
        page["next_page"],
        json!({"tool":"core_state","arguments":{"core":"79","section":"balances","offset":100}})
    );
    let last = balance_page(&core, 79, 100);
    assert_eq!(last["rows"][0]["coin"], "COIN100");
    assert_eq!(last["has_more"], false);
    assert!(last.get("next_page").is_none());
}
