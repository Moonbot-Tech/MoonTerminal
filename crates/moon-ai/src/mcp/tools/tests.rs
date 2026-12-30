//! Validate model input before an owner-thread command can run.

use super::*;

#[test]
fn shared_response_budget_preserves_large_receipts_and_classifies_lost_apply() {
    let response = json!({"operation_id":"preview","core":"79","result":{
        "status":"adjusted","strategies":{"adjusted":["1"]},
        "adjusted":[{"id":"1","kept_by_core":"x".repeat(crate::mcp::RESPONSE_BUDGET)}]}});
    let (receipt, bytes) = bound_response(response.clone(), true).unwrap();
    assert_eq!(receipt["operation_id"], "preview");
    assert_eq!(receipt["result"]["strategies"]["adjusted"], json!(["1"]));
    assert_eq!(receipt["result"]["adjusted_details_omitted"], 1);
    assert_eq!(receipt["details_omitted"], true);
    assert!(bytes < 1024);
    let over = bound_response(response, false).unwrap_err();
    assert!(apply_outcome_unknown(&over));
    assert!(!apply_outcome_unknown(&anyhow::anyhow!(
        "Station is busy; no command was admitted"
    )));
}

#[tokio::test]
async fn ready_observation_reply_rechecks_the_exact_returned_core_after_access_changes() {
    use crate::mcp::OwnerReply;
    use moon_core::station_api::mcp::AdminRequest;

    let path =
        std::env::temp_dir().join(format!("station-scoped-reply-{}", auth::random().unwrap()));
    let mut store = auth::Auth::open(path.clone()).unwrap();
    let cores = [79, 81];
    let at = auth::now();
    let allowed = cores.map(|core| CoreAccess {
        core,
        scopes: if core == 79 {
            vec![Scope::Read, Scope::Trading]
        } else {
            vec![Scope::Read]
        },
    });
    store
        .admin(AdminRequest::SetEnabled { enabled: true }, &cores, at)
        .unwrap();
    let code = store.tunnel_pairing("observer", at).unwrap();
    store
        .admin(
            AdminRequest::Approve {
                code,
                access: allowed.to_vec(),
            },
            &cores,
            at,
        )
        .unwrap();
    let caller = store.tunnel_caller("observer", at).unwrap();
    let grant_id = caller.grant_id.clone();
    let (shared, calls) = Shared::channel(String::new(), store, Default::default());
    let start = |name, args, read_only| {
        let server = Server(shared.clone());
        let caller = Caller::Mcp(caller.clone());
        tokio::spawn(async move { server.owner_call(caller, name, args, read_only).await })
    };
    let events = start("events_read".into(), json!({}), true);
    let apply = start(
        "action_apply".into(),
        json!({"preview_id":"original"}),
        false,
    );
    let scoped_overview = start("station_overview".into(), json!({}), true);
    let queued = tokio::task::spawn_blocking(move || {
        [(); 3].map(|_| calls.recv_timeout(Duration::from_secs(2)).unwrap())
    })
    .await
    .unwrap();
    shared
        .auth
        .lock()
        .unwrap()
        .admin(
            AdminRequest::SetAccess {
                grant_id,
                expected: allowed.to_vec(),
                access: vec![allowed[1].clone()],
            },
            &cores,
            auth::now(),
        )
        .unwrap();
    for call in queued {
        let cores = if call.name == "station_overview" {
            vec![79, 81]
        } else {
            vec![79]
        };
        let reply = OwnerReply::ScopedValue {
            cores,
            value: json!({"protected":"old scope"}),
        };
        assert!(call.reply.send(Ok(reply)).is_ok());
    }
    assert!(events.await.unwrap().unwrap_err().is::<auth::Denied>());
    assert!(
        scoped_overview
            .await
            .unwrap()
            .unwrap_err()
            .is::<auth::Denied>()
    );
    let ambiguous = apply.await.unwrap().unwrap_err();
    assert!(ambiguous.is::<ApplyOutcomeUnknown>());
    assert!(apply_outcome_unknown(&ambiguous));
    std::fs::remove_file(path).unwrap();
}

/// Optional invalid values must not silently turn into defaults or truncate across integer widths.
#[test]
fn schemas_reject_wrong_types_extra_keys_and_out_of_range_arguments() {
    for (name, arguments) in [
        ("strategy_schema", json!({"core":"1","strategy_kind":256})),
        ("strategy_list", json!({"core":"1","offset":"0"})),
        ("station_overview", json!({"cores":[42]})),
        // The pre-filter shape is gone: cores and the window live in `filter` now.
        ("reports_query", json!({"cores":[],"from_ms":1,"to_ms":2})),
        ("reports_aggregate", json!({"filter":{"from_ms":1}})),
        (
            "reports_aggregate",
            json!({"filter":{"from_ms":1,"to_ms":2,"cores":[3]}}),
        ),
        (
            "reports_aggregate",
            json!({"filter":{"from_ms":1,"to_ms":2},"group_by":["sellreason_like"]}),
        ),
        (
            "reports_whatif",
            json!({"filter":{"from_ms":1,"to_ms":2},"variant":{"sql":"1=1"}}),
        ),
        ("logs_start", json!({"cores":["1"],"seconds":1000})),
        (
            "action_preview",
            json!({"core":"1","action":{"kind":"order_place","market":"BTCUSDT","short":false,"price":100,"base_quantity":1,"use_market_stop":false}}),
        ),
    ] {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(!validator.is_valid(&arguments), "{name}");
    }
}

/// The schema the client sees and the parser behind it accept the same arguments: a field the
/// schema allows but the parser rejects would fail every call that uses it, and the reverse
/// would let the parser accept what the client is never told about.
#[test]
fn report_schemas_agree_with_their_parsers() {
    let filter = json!({"cores":["1","18446744073709551615"],"from_ms":1,"to_ms":2,"date_field":"buy","coins":["JCT"],
        "exclude_coins":["ACE"],"coin_like":"J%","strategy_ids":["0","7"],"strategy_name":"MainShot !test","side":"short",
        "currency":"USDT","reason":["stoploss"],"exclude_reason":["funding"],"lev_min":1,"lev_max":20,"profit_usdt_min":-5,
        "profit_usdt_max":5,"profit_pct_min":-1,"profit_pct_max":1,"hold_sec_min":0,"hold_sec_max":60,
        "hold_ms_min":42,"hold_ms_max":60600,
        "entry":[{"field":"d1m","min":0,"max":3}],"include_emulator":true});
    let cases = [
        (
            "reports_aggregate",
            json!({"filter":filter,"group_by":["coin","strategy_name","bucket","entry_quantile"],"bucket_size":"week",
            "tz":"Europe/Kyiv","entry_quantile":{"field":"d1m","bins":4},"metrics":["trades","native_profit"],
            "having":[{"metric":"trades","op":">=","value":5}],"sort":[{"by":"profit_usdt_sum","dir":"asc"}],"limit":100,"offset":0}),
        ),
        (
            "reports_query",
            json!({"filter":filter,"fields":["coin","d1m"],"sort":[{"by":"coin"}],"limit":10,"offset":5}),
        ),
        (
            "reports_whatif",
            json!({"filter":filter,"variant":{"coins":["JCT"],"entry":[{"field":"d1m","max":1}]},"holdout_pct":30}),
        ),
        (
            "blacklist_candidates",
            json!({"filter":filter,"min_trades":5,"holdout_pct":30,"list":"white"}),
        ),
        (
            "filter_candidates",
            json!({"filter":filter,"fields":["d1m","dvol"],"compose":true,"min_trades":5,"holdout_pct":30,
                "restarts":10,"depth":64,"seed":"18446744073709551615"}),
        ),
        (
            "working_time_candidates",
            json!({"core":"1","strategy_id":"7","from_ms":1,"to_ms":2,"axes":["week","day","hour"],"working_week_time":"1-5",
                "working_time":"5-40","min_trades":5,"holdout_pct":30,"include_emulator":true}),
        ),
        (
            "strategy_effect",
            json!({"core":"1","strategy_id":"7","valid_from_ms":5,"window_days":14,"include_emulator":true,"include_funding":false}),
        ),
        (
            "strategy_versions",
            json!({"core":"1","strategy_id":"7","from_ms":1,"to_ms":2,"at_ms":2,"fields":["StopLoss"],"offset":0}),
        ),
    ];
    for (name, arguments) in cases {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(validator.is_valid(&arguments), "schema rejects {name}");
        moon_core::automation::reports::check_args(name, arguments)
            .unwrap_or_else(|e| panic!("parser rejects {name}: {e}"));
    }
}

#[test]
fn archive_schema_accepts_expected_exchange_on_window_continuations() {
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "recorded_archive")
        .unwrap();
    let mut args = json!({"core":"2","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2});
    assert!(validator.is_valid(&args));
    args["expected_exchange"] = json!("17:12ab34ef");
    assert!(validator.is_valid(&args));
    assert!(super::super::recorded_archive::Selection::parse(&args).is_ok());
    args["expected_exchange"] = json!("too long to be a recorded venue");
    assert!(!validator.is_valid(&args));
}

/// Regression target: one `bytes=-` for every failure. The over-budget answer is the one that
/// says a tool needs narrowing, so it must not look like a refused permission in the log.
#[test]
fn a_failure_is_logged_by_its_kind() {
    let class = |text: &str| error_class(&anyhow::anyhow!(text.to_owned()));
    assert_eq!(
        class("response exceeds the budget; narrow the query or page size"),
        "over_budget"
    );
    assert_eq!(class("invalid tool arguments: x"), "invalid_arguments");
    assert_eq!(class("unknown tool"), "unknown_tool");
    assert_eq!(class("report read failed: disk"), "failed");
}

/// The narrowing arguments are bounded: an empty field name or an unbounded list would let one call
/// ask for everything again.
#[test]
fn narrowing_arguments_are_bounded() {
    let refused = [
        (
            "strategy_read",
            json!({"core":"1","strategy_id":"2","fields":[]}),
        ),
        (
            "strategy_read",
            json!({"core":"1","strategy_id":"2","fields":[""]}),
        ),
        ("logs_get", json!({"capture_id":"x","contains":""})),
        ("core_state", json!({"core":"1","section":"everything"})),
        (
            "core_state",
            json!({"core":"1","section":"orders","order_uid":123}),
        ),
        (
            "reports_query",
            json!({"filter":{"from_ms":1,"to_ms":2,"hold_ms_min":-1}}),
        ),
    ];
    for (name, arguments) in refused {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(!validator.is_valid(&arguments), "{name} {arguments}");
    }
    let accepted = [
        (
            "strategy_read",
            json!({"core":"1","strategy_id":"2","fields":["StopLoss"]}),
        ),
        (
            "logs_get",
            json!({"capture_id":"x","contains":"order","summary":true}),
        ),
        ("core_state", json!({"core":"1","section":"problems"})),
    ];
    for (name, arguments) in accepted {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(validator.is_valid(&arguments), "{name} {arguments}");
    }
}

/// The orders page is continued with the parameters the tool really takes: `next_page` is a field of
/// the answer, and a call passing it as an argument is refused.
#[test]
fn the_orders_page_names_the_parameters_it_accepts() {
    let (tool, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "core_state")
        .unwrap();
    let page = |extra: Value| {
        let mut arguments = json!({"core":"1","section":"orders","limit":50});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        validator.is_valid(&arguments)
    };
    assert!(page(json!({"offset":50})));
    assert!(!page(json!({"next_page":50})));
    let description = tool.description.as_deref().unwrap();
    assert!(description.contains("Section orders accepts limit (1–100) and offset"));
    assert!(description.contains("pass next_offset from the answer as offset"));
}

/// The real order interface accepts a balance-currency amount and excludes the old incorrect unit.
#[test]
fn order_amount_schema_agrees_with_the_typed_action() {
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "action_preview")
        .unwrap();
    let arguments = json!({"core":"1","action":{"kind":"order_place","market":"BTCUSDT","short":false,"price":100,"balance_amount":25,"use_market_stop":false}});
    assert!(validator.is_valid(&arguments));
    let action: Action = serde_json::from_value(arguments["action"].clone()).unwrap();
    assert!(matches!(
        action,
        Action::OrderPlace {
            balance_amount: 25.0,
            ..
        }
    ));
}

/// The clip tool names the player, and the player is served under exactly that name with the
/// MIME type an MCP Apps host requires: a mismatch shows a bare tool result and nothing plays.
#[test]
fn site_clip_names_the_player_the_server_serves() {
    let (clip, _) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "site_clip")
        .unwrap();
    let meta = serde_json::to_value(clip.meta.as_ref().unwrap()).unwrap();
    assert_eq!(meta["ui"]["resourceUri"], clip_ui());
    assert_eq!(meta["ui/resourceUri"], clip_ui());
    let contents = serde_json::to_value(clip_contents()).unwrap();
    let page = &contents["contents"][0];
    assert_eq!(page["uri"], clip_ui());
    // The address carries the page's hash, so a changed page is a new address a host must fetch.
    let suffix = clip_ui()
        .strip_prefix("ui://moonstation/site-clip-")
        .unwrap();
    assert!(suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(page["mimeType"], "text/html;profile=mcp-app");
    // The clip loads from the site, and nothing else may load: no CDN in the CSP or in the page.
    assert_eq!(
        page["_meta"]["ui"]["csp"]["resourceDomains"],
        json!(site::ORIGINS)
    );
    let html = page["text"].as_str().unwrap();
    assert!(!html.contains("<script src") && !html.contains("import "));
    for method in [
        "ui/initialize",
        "ui/notifications/initialized",
        "ui/notifications/tool-result",
    ] {
        assert!(html.contains(method), "the player never speaks {method}");
    }
}

/// Every site tool in the catalog runs on the site worker, and no other tool does: a site tool
/// renamed in one place only would otherwise be queued on the owner, which knows no such call.
#[test]
fn every_site_tool_and_only_they_go_to_the_site() {
    for (tool, _) in catalog() {
        assert_eq!(
            site_tool(&tool.name).is_some(),
            tool.name.starts_with("site_"),
            "{}",
            tool.name
        );
    }
}

/// The site tools refuse what the site would: a language it does not ship, an endless query,
/// a kind it has no endpoint for.
#[test]
fn site_schemas_reject_what_the_site_has_no_answer_for() {
    for (name, arguments) in [
        ("site_search", json!({"query":"ключ","lang":"de"})),
        ("site_search", json!({"query":"a".repeat(257)})),
        ("site_search", json!({"query":"ключ","limit":50})),
        ("site_read", json!({"kind":"page","id":"x"})),
        ("site_read", json!({"kind":"faq"})),
        ("site_clip", json!({"id":""})),
    ] {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(!validator.is_valid(&arguments), "{name} {arguments}");
    }
}

/// The catalog compiles with the nested strategy-edit list, and its schema is the one the
/// typed action parses: a list of strategies within the bound is accepted, an empty list, an
/// old single-id edit and a strategy entry with an unknown key are not.
#[test]
fn the_strategy_edit_schema_takes_a_bounded_list() {
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "action_preview")
        .unwrap();
    let edit = |edits: Value| json!({"core":"1","action":{"kind":"strategy_edit","edits":edits},"full_lists":true});
    let two = edit(json!([{"id":"1","fields":{"FilterMax":5}},{"id":"2","checked":false}]));
    assert!(validator.is_valid(&two));
    assert!(serde_json::from_value::<Action>(two["action"].clone()).is_ok());
    assert!(!validator.is_valid(&edit(json!([]))));
    let many: Vec<Value> = (1..=501).map(|id| json!({"id":id.to_string()})).collect();
    assert!(!validator.is_valid(&edit(json!(many))));
    assert!(!validator.is_valid(&edit(json!([{"id":"1","colour":"red"}]))));
    let old = json!({"core":"1","action":{"kind":"strategy_edit","id":"1","fields":{}}});
    assert!(!validator.is_valid(&old));
}

/// An integer the schema admits is the integer the tool reads. JSON Schema calls `50.0` an
/// integer (a number with a zero fraction), so the validator lets it through; reading it with
/// `as_u64` alone would see no value and fall back to the default — the first page again for an
/// `offset`, sixty lines for a `lines` of a hundred, events from the start for an `after` cursor.
#[test]
fn an_integer_written_with_a_zero_fraction_is_read_as_that_integer() {
    for (name, arguments, key, default, expected) in [
        (
            "strategy_list",
            json!({"core":"1","offset":50.0}),
            "offset",
            0,
            50,
        ),
        (
            "logs_get",
            json!({"capture_id":"x","lines":100.0}),
            "lines",
            60,
            100,
        ),
        ("events_read", json!({"after":7e1}), "after", 0, 70),
        (
            "market_candles",
            json!({"core":"1","markets":["BTCUSDT"],"interval":"1h","limit":500.0}),
            "limit",
            200,
            500,
        ),
    ] {
        let (_, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(validator.is_valid(&arguments), "{name} {arguments}");
        assert_eq!(
            number(&arguments, key, default),
            expected,
            "{name} {arguments}"
        );
    }
}

/// The schema admits `3.0` as the integer 3; the bridge reads `strategy_kind` through
/// `optional_number`, which must see kind 3 — not no kind, which answers the schema of every kind.
/// An absent kind stays absent.
#[test]
fn strategy_kind_written_with_a_zero_fraction_is_read_as_that_kind() {
    let arguments = json!({"core":"1","strategy_kind":3.0});
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "strategy_schema")
        .unwrap();
    assert!(validator.is_valid(&arguments));
    assert_eq!(optional_number(&arguments, "strategy_kind"), Some(3));
    assert_eq!(optional_number(&json!({"core":"1"}), "strategy_kind"), None);
}

/// The call validator rejects ambiguous discovery and retains every legacy selector.
#[test]
fn strategy_schema_optional_discovery_is_bounded_and_exclusive() {
    let (tool, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "strategy_schema")
        .unwrap();
    let published =
        jsonschema::validator_for(&Value::Object((*tool.input_schema).clone())).unwrap();
    for valid in [
        json!({"core":"79"}),
        json!({"core":"79","field":"Hook"}),
        json!({"core":"79","view":"offered"}),
        json!({"core":"79","offset":1_000_000_000}),
        json!({"core":"79","view":"unavailable"}),
        json!({"core":"79","view":"kind","strategy_kind_name":"Watcher"}),
        json!({"core":"79","view":"kind","strategy_kind":23.0,"fields":["WatchDirection","WatchMinVolume"]}),
        json!({"core":"79","strategy_kind":20,"field_prefix":"Hook","compact":true,"offset":50}),
    ] {
        assert!(validator.is_valid(&valid), "{valid}");
        assert!(published.is_valid(&valid), "{valid}");
    }
    for invalid in [
        json!({"core":"79","field_prefix":""}),
        json!({"core":"79","field":"Hook","field_prefix":"Hook"}),
        json!({"core":"79","compact":"true"}),
        json!({"core":"79","offset":1_000_000_001}),
        json!({"core":"79","field_prefix":7}),
        json!({"core":"79","view":"kind"}),
        json!({"core":"79","view":"offered","strategy_kind":23}),
        json!({"core":"79","view":"offered","compact":false}),
        json!({"core":"79","view":"defined","offset":0}),
        json!({"core":"79","view":"unavailable","strategy_kind_name":"Watcher"}),
        json!({"core":"79","view":"kind","strategy_kind":23,"strategy_kind_name":"Watcher"}),
        json!({"core":"79","strategy_kind_name":"Watcher"}),
        json!({"core":"79","view":"kind","strategy_kind":12,"field":"IgnoreTime"}),
        json!({"core":"79","strategy_kind":23,"fields":["WatchDirection"]}),
    ] {
        assert!(!validator.is_valid(&invalid), "{invalid}");
        assert!(!published.is_valid(&invalid), "{invalid}");
    }
}

#[test]
fn strategy_read_only_accepts_typed_group_selection() {
    let (_, validator) = catalog()
        .iter()
        .find(|(t, _)| t.name == "strategy_read")
        .unwrap();
    let args =
        json!({"core":"79","strategy_id":"1","doc_group":"Filters / Time","fields":["Other"]});
    assert!(validator.is_valid(&args));
    for invalid in [
        json!(""),
        json!(true),
        json!({"group":"Time"}),
        json!("x".repeat(129)),
    ] {
        let mut bad = args.clone();
        bad["doc_group"] = invalid;
        assert!(!validator.is_valid(&bad));
    }
}

#[test]
fn strategy_read_views_accept_only_compatible_selections() {
    let (_, validator) = catalog()
        .iter()
        .find(|(t, _)| t.name == "strategy_read")
        .unwrap();
    let base = json!({"core":"79","strategy_id":"18446744073709551615"});
    for (extra, valid) in [
        (json!({}), true),
        (json!({"fields":["A"]}), true),
        (json!({"doc_group":"Tab","fields":["A"]}), true),
        (json!({"view":"doc_groups"}), true),
        (json!({"view":"field_docs","fields":["A"]}), true),
        (json!({"view":"field_docs"}), false),
        (json!({"view":"field_docs","fields":[]}), false),
        (
            json!({"view":"field_docs","fields":["A"],"doc_group":"Tab"}),
            false,
        ),
        (json!({"view":"doc_groups","fields":["A"]}), false),
        (json!({"view":"doc_groups","doc_group":"Tab"}), false),
        (json!({"view":"all"}), false),
    ] {
        let mut args = base.clone();
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(validator.is_valid(&args), valid, "{args}");
    }
}

/// Typed properties remain available at the root, with the accepted variants published too.
#[test]
fn strategy_selectors_are_listed_as_flat_objects() {
    for name in ["strategy_read", "strategy_schema"] {
        let (tool, _) = catalog().iter().find(|(t, _)| t.name == name).unwrap();
        let schema = &tool.input_schema;
        assert_eq!(schema["oneOf"].as_array().unwrap().len(), 3);
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["core"]["type"], "string");
        if name == "strategy_read" {
            assert_eq!(schema["required"], json!(["core", "strategy_id"]));
            assert_eq!(schema["properties"]["strategy_id"]["type"], "string");
        } else {
            assert_eq!(schema["required"], json!(["core"]));
            assert_eq!(schema["not"]["required"], json!(["field", "field_prefix"]));
        }
    }
}

#[test]
fn issue54_busy_is_retryable_only_for_the_typed_report_reader_refusal() {
    let busy = tool_error(&ReportReadersBusy.into());
    assert_eq!(busy["error_code"], "REPORT_READERS_BUSY");
    assert_eq!(busy["retryable"], true);
    for other in [
        "report readers busy; retry later",
        "invalid tool arguments: wrong type",
        "operation timed out",
    ] {
        assert!(
            tool_error(&anyhow::anyhow!(other))
                .get("retryable")
                .is_none()
        );
    }
    for (name, args, valid) in [
        ("settings_read", json!({"core":"1","compact":true}), true),
        ("settings_read", json!({"core":"1","compact":"true"}), false),
        (
            "core_state",
            json!({"core":"1","section":"orders","limit":1}),
            true,
        ),
        (
            "core_state",
            json!({"core":"1","section":"orders","limit":101}),
            false,
        ),
    ] {
        let (_, validator) = catalog().iter().find(|(t, _)| t.name == name).unwrap();
        assert_eq!(validator.is_valid(&args), valid);
    }
}

#[tokio::test]
async fn owner_channel_preserves_chart_busy_and_read_timeout_recovery() {
    let (reply, result) = oneshot::channel::<anyhow::Result<super::super::OwnerReply>>();
    assert!(reply.send(Err(ReportReadersBusy.into())).is_ok());
    let Err(error) = result.await.unwrap() else {
        panic!("busy owner admission succeeded");
    };
    assert_eq!(tool_error(&error)["error_code"], "REPORT_READERS_BUSY");
    // A saved chart or edit history refused for want of a core-read slot is its own retryable
    // refusal, not the local report readers' one.
    let (reply, result) = oneshot::channel::<anyhow::Result<super::super::OwnerReply>>();
    assert!(reply.send(Err(CoreReadsBusy.into())).is_ok());
    let Err(error) = result.await.unwrap() else {
        panic!("busy core-read admission succeeded");
    };
    let busy = tool_error(&error);
    assert_eq!(busy["error_code"], "CORE_READS_BUSY");
    assert_eq!(busy["retryable"], true);
    assert_eq!(
        tool_error(&owner_timeout(true))["error_code"],
        "STATION_READ_TIMEOUT"
    );
    let mutation = tool_error(&owner_timeout(false));
    assert!(mutation.get("retryable").is_none());
    assert!(
        mutation["error"]
            .as_str()
            .unwrap()
            .contains("operation status")
    );
}

#[tokio::test]
async fn expired_owner_queue_calls_use_read_or_mutation_recovery() {
    let expires = Instant::now();
    for (name, read_only) in [("report_chart", true), ("action_apply", false)] {
        let (reply, result) = oneshot::channel();
        let call = Call {
            who: Caller::Mcp(auth::Principal {
                token_hash: String::new(),
                grant_id: String::new(),
            }),
            name: name.into(),
            arguments: json!({}),
            expires,
            read_only,
            runtime: tokio::runtime::Handle::current(),
            reply,
        };
        assert!(call.admit(expires).is_none());
        let Err(error) = result.await.unwrap() else {
            panic!("expired owner call was dispatched");
        };
        let response = tool_error(&error);
        if read_only {
            assert_eq!(response["error_code"], "STATION_READ_TIMEOUT");
            assert_eq!(response["retryable"], true);
        } else {
            assert!(response.get("retryable").is_none());
            assert!(
                response["error"]
                    .as_str()
                    .unwrap()
                    .contains("operation status")
            );
        }
    }
}

/// The new readers parse with serde, which would refuse `5.0` for an integer field the schema
/// admits; `integral_args` hands them the integer, as `optional_number` reads one. A fraction is
/// left for the reader to refuse.
#[test]
fn new_reader_integers_written_with_a_zero_fraction_are_read_as_integers() {
    let mut args = json!({"core":"1","source":"tape","market":"BTCUSDT","view":"prints",
        "from_ms":1.0,"to_ms":2e3,"limit":5.0});
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == super::super::recorded_archive::TOOL)
        .unwrap();
    assert!(validator.is_valid(&args));
    assert!(super::super::recorded_archive::Selection::parse(&args).is_err());
    integral_args(&mut args, &["offset", "limit", "from_ms", "to_ms"]);
    assert_eq!(args["limit"], json!(5));
    assert_eq!(args["to_ms"], json!(2000));
    assert!(super::super::recorded_archive::Selection::parse(&args).is_ok());
    let mut filter = json!({"hold_ms_min":1500.0,"hold_ms_max":0.5});
    integral_args(&mut filter, &["hold_ms_min", "hold_ms_max"]);
    assert_eq!(filter, json!({"hold_ms_min":1500,"hold_ms_max":0.5}));
    assert_eq!(optional_number(&json!({"limit":7.0}), "limit"), Some(7));
}

/// The report and strategy-history readers parse with serde too: every integer their schema
/// admits written with a zero fraction (`10.0`, `1.7e12`) reaches them as that integer, nested
/// members included, through the normalisation `invoke` runs. A fraction is left for the reader.
#[test]
fn report_tools_read_an_integer_written_as_a_whole_float() {
    let filter = json!({"cores":["1"],"from_ms":1.0,"to_ms":2.0,"hold_ms_min":5.0});
    let cases = [
        (
            "reports_query",
            json!({"filter":filter,"limit":10.0,"offset":5.0}),
        ),
        (
            "reports_aggregate",
            json!({"filter":filter,"group_by":["entry_quantile"],
                "entry_quantile":{"field":"x","bins":3.0},"limit":10.0,"offset":5.0}),
        ),
        (
            "blacklist_candidates",
            json!({"filter":filter,"min_trades":5.0,"holdout_pct":30.0}),
        ),
        (
            "filter_candidates",
            json!({"filter":filter,"min_trades":5.0,"holdout_pct":30.0,"restarts":10.0,"depth":32.0}),
        ),
        (
            "working_time_candidates",
            json!({"core":"1","strategy_id":"2","from_ms":1.0,"to_ms":2.0,"min_trades":5.0,"holdout_pct":30.0}),
        ),
        (
            "reports_whatif",
            json!({"filter":filter,"variant":{"coins":["JCT"],"from_ms":1.0},"holdout_pct":30.0}),
        ),
        (
            "strategy_versions",
            json!({"core":"1","strategy_id":"2","from_ms":1.0,"to_ms":2.0,"at_ms":1.0,"offset":5.0}),
        ),
        (
            "strategy_effect",
            json!({"core":"1","strategy_id":"2","valid_from_ms":1.7e12,"window_days":14.0}),
        ),
    ];
    let normalised = |name: &str, mut arguments: Value| {
        let (tool, validator) = catalog()
            .iter()
            .find(|(tool, _)| tool.name == name)
            .unwrap();
        assert!(validator.is_valid(&arguments), "schema rejects {name}");
        integral_tool_args(tool, &mut arguments);
        arguments
    };
    for (name, arguments) in cases {
        moon_core::automation::reports::check_args(name, normalised(name, arguments))
            .unwrap_or_else(|e| panic!("parser rejects {name}: {e}"));
    }
    let history = normalised(
        super::super::history::TOOL,
        json!({"core":"1","strategy_id":"2","from_ms":1.0,"to_ms":2.0,"at_ms":1.0,"offset":5.0}),
    );
    serde_json::from_value::<moon_core::automation::strategy_history::CoreInterval>(history)
        .unwrap_or_else(|e| panic!("parser rejects the strategy history read: {e}"));
    let (query, _) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "reports_query")
        .unwrap();
    let mut fraction = json!({"filter":{"cores":["1"],"from_ms":1,"to_ms":2.5},"limit":10.5});
    integral_tool_args(query, &mut fraction);
    assert_eq!(
        fraction,
        json!({"filter":{"cores":["1"],"from_ms":1,"to_ms":2.5},"limit":10.5})
    );
}

#[test]
fn agent_market_chart_schema_separates_start_and_poll() {
    let (tool, schema) = catalog()
        .iter()
        .find(|(t, _)| t.name == "market_chart_text")
        .unwrap();
    assert!(tool.input_schema.contains_key("oneOf"));
    assert!(schema.is_valid(&json!({"core":"79","market":"@206"})));
    assert!(schema.is_valid(&json!({"core":"79","request_id":"r"})));
    assert!(!schema.is_valid(&json!({"core":"79"})));
    assert!(!schema.is_valid(&json!({"core":"79","market":"@206","request_id":"r"})));
    let (stats, _) = catalog()
        .iter()
        .find(|(t, _)| t.name == "market_stats_refresh")
        .unwrap();
    assert_eq!(
        stats.annotations.as_ref().unwrap().idempotent_hint,
        Some(false)
    );
}

#[test]
fn shared_catalogue_includes_every_tool_for_action_capable_grants() {
    let names: std::collections::BTreeSet<_> = visible_tools(true, true)
        .map(|tool| tool.name.as_ref())
        .collect();
    assert_eq!(names.len(), catalog().len());
    let read_only: std::collections::BTreeSet<_> = visible_tools(true, false)
        .map(|tool| tool.name.as_ref())
        .collect();
    assert_eq!(
        names.difference(&read_only).copied().collect::<Vec<_>>(),
        vec!["action_apply", "action_preview"]
    );
}

/// Both discovery surfaces advertise the same source branches the archive parser accepts.
#[test]
fn archive_schema_matches_source_specific_arguments() {
    let (tool, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "recorded_archive")
        .unwrap();
    let schema = Value::Object((*tool.input_schema).clone());
    let published = jsonschema::validator_for(&schema).unwrap();
    let trace =
        json!({"core":"79","source":"traces","report_uid":"33","offset":64,"from_ms":1,"to_ms":2});
    let tape = json!({"core":"79","source":"tape","market":"BTCUSDT","expected_exchange":"17:12ab34ef",
        "from_ms":1,"to_ms":2,"view":"prints","offset":25,"limit":25});
    let prices = json!({"core":"79","source":"prices","market":"BTCUSDT","expected_exchange":"17:12ab34ef",
        "from_ms":1,"to_ms":2,"view":"states","offset":25,"limit":25});
    let change = |base: &Value, key: &str, value: Value| {
        let mut changed = base.clone();
        changed[key] = value;
        changed
    };
    let mut unpaired = trace.clone();
    unpaired.as_object_mut().unwrap().remove("to_ms");
    for (args, valid) in [
        (trace.clone(), true),
        (tape.clone(), true),
        (prices.clone(), true),
        (change(&trace, "limit", json!(25)), false),
        (change(&trace, "view", json!("spans")), false),
        (unpaired, false),
        (change(&tape, "view", json!("states")), false),
        (change(&prices, "view", json!("prints")), false),
        (change(&prices, "view", json!("spans")), false),
    ] {
        assert_eq!(validator.is_valid(&args), valid, "{args}");
        assert_eq!(published.is_valid(&args), valid, "{args}");
        assert_eq!(
            super::super::recorded_archive::Selection::parse(&args).is_ok(),
            valid,
            "{args}"
        );
    }
}

/// Keep report wire invariants when equivalent integral JSON numbers reach the typed parser.
#[test]
fn report_integer_normalization_preserves_exact_values() {
    let (tool, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "reports_query")
        .unwrap();
    let args = |number| {
        serde_json::from_str::<Value>(
        &format!(r#"{{"filter":{{"from_ms":{number},"to_ms":2,"hold_ms_min":{number}}},"limit":{number},"offset":{number}}}"#)
    ).unwrap()
    };
    let expected = args("1");
    for number in ["1", "1.0", "1e0"] {
        let mut query = args(number);
        assert!(validator.is_valid(&query));
        integral_tool_args(tool, &mut query);
        assert_eq!(query, expected);
        moon_core::automation::reports::check_args("reports_query", query).unwrap();
    }
    for number in ["1.5", "-1", "1001", "1e30"] {
        assert!(!validator.is_valid(&args(number)));
    }
    let mut oversized = expected;
    oversized["offset"] = json!(1e30);
    integral_tool_args(tool, &mut oversized);
    assert!(moon_core::automation::reports::check_args("reports_query", oversized).is_err());
}

/// Classify authorization using the refusal type, never words from a read failure.
#[test]
fn permission_refusal_is_distinct_from_unavailable_data() {
    let denied = anyhow::Error::new(auth::Denied("core is outside the authorization".into()));
    assert_eq!(error_class(&denied), "not_authorized");
    assert_eq!(tool_error(&denied)["error_code"], "PERMISSION_DENIED");
    let unavailable = anyhow::anyhow!("no saved strategies available on the authorized core");
    assert_eq!(error_class(&unavailable), "failed");
    assert!(tool_error(&unavailable).get("error_code").is_none());
}
#[test]
fn selected_book_discovery_describes_only_exact_start_and_bounded_continuations() {
    let (tool, validator) = catalog()
        .iter()
        .find(|(t, _)| t.name == super::super::book_observation::TOOL)
        .unwrap();
    let advertised = visible_tools(true, false)
        .find(|candidate| candidate.name == tool.name)
        .expect("read-only clients can discover selected-book observations");
    assert_eq!(advertised.input_schema, tool.input_schema);
    assert_eq!(
        tool.annotations.as_ref().and_then(|a| a.idempotent_hint),
        Some(false)
    );
    let id = "00000000000000000000000000000000";
    for (arguments, valid) in [
        (
            json!({"core":"79","market":"DOGEUSDT","kind":"futures","seconds":20}),
            true,
        ),
        (
            json!({"core":"79","observation_id":id,"after":"0","wait_ms":2000}),
            true,
        ),
        (json!({"core":"79","observation_id":id,"cancel":true}), true),
        (
            json!({"core":"79","observation_id":id,"market":"DOGEUSDT","kind":"futures"}),
            false,
        ),
        (
            json!({"core":"79","observation_id":id,"after":"0","cancel":true}),
            false,
        ),
        (
            json!({"core":"79","market":"DOGEUSDT","kind":"futures","seconds":31}),
            false,
        ),
    ] {
        assert_eq!(validator.is_valid(&arguments), valid, "{arguments}");
    }
}
