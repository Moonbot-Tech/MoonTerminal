//! Validate model input before an owner-thread command can run.

use super::*;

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
            json!({"filter":filter,"min_trades":5,"holdout_pct":30}),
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
    let (_, validator) = catalog()
        .iter()
        .find(|(tool, _)| tool.name == "strategy_schema")
        .unwrap();
    for valid in [
        json!({"core":"79"}),
        json!({"core":"79","field":"Hook"}),
        json!({"core":"79","strategy_kind":20,"field_prefix":"Hook","compact":true,"offset":50}),
    ] {
        assert!(validator.is_valid(&valid), "{valid}");
    }
    for invalid in [
        json!({"core":"79","field_prefix":""}),
        json!({"core":"79","field":"Hook","field_prefix":"Hook"}),
        json!({"core":"79","compact":"true"}),
        json!({"core":"79","field_prefix":7}),
    ] {
        assert!(!validator.is_valid(&invalid), "{invalid}");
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

/// The wire schema presents the complete object even for clients that flatten logical branches.
#[test]
fn strategy_selectors_are_listed_as_flat_objects() {
    for name in ["strategy_read", "strategy_schema"] {
        let (tool, _) = catalog().iter().find(|(t, _)| t.name == name).unwrap();
        let schema = &tool.input_schema;
        assert!(!schema.contains_key("anyOf"));
        assert!(!schema.contains_key("not"));
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["core"]["type"], "string");
        if name == "strategy_read" {
            assert_eq!(schema["required"], json!(["core", "strategy_id"]));
            assert_eq!(schema["properties"]["strategy_id"]["type"], "string");
        } else {
            assert_eq!(schema["required"], json!(["core"]));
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
            who: auth::Principal {
                token_hash: String::new(),
                grant_id: String::new(),
            },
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
