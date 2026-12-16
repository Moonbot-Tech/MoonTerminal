//! Retrieval regressions: exact parameter lookup, bounded context and immutable source citations.

use super::*;

/// Task guidance must come from the pinned source and stop before the next unrelated workflow.
#[test]
fn task_context_is_a_revision_pinned_section_with_explicit_absence() {
    let snapshot = Snapshot {
        revision: "b".repeat(40),
        documents: BTreeMap::from([(
            "reference/station-mcp-guide.md".into(),
            "# Guide\n## Strategies\nKeep exact values.\n## Orders\nDifferent workflow.".into(),
        )]),
        ..Default::default()
    };
    let context = snapshot.context("Strategies");
    assert_eq!(context["text"], "## Strategies\nKeep exact values.");
    assert_eq!(context["first_line"], 2);
    assert_eq!(context["knowledge"]["revision"], "b".repeat(40));
    assert_eq!(snapshot.context("Diagnosis")["available"], false);
}

/// Exercise the actual public source separately from deterministic offline regression tests.
#[test]
#[ignore = "requires public GitHub access"]
fn live_public_snapshot_loads_as_one_complete_revision() {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();
    let (_stop, receiver) = mpsc::channel();
    let snapshot = refresh(&agent, "", &receiver).unwrap().unwrap();
    assert!(
        snapshot
            .documents
            .contains_key("reference/settings/index.tsv")
    );
    assert!(
        snapshot
            .documents
            .contains_key("concepts/08-testing-debugging-and-analytics.md")
    );
    assert!(
        !snapshot.search("OrderSize").unwrap()["hits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Exact parameter names must outrank examples and keep citations tied to the cached revision.
#[test]
fn exact_parameter_index_wins_and_context_links_keep_the_source_revision() {
    let snapshot=Snapshot { revision:"a".repeat(40),checked_ms:1,documents:BTreeMap::from([
        ("reference/intro.md".into(),"An OrderSize example\nUse the account quote currency.".into()),
        ("reference/params/index.tsv".into(),"OrderSize\tMain\tDouble\t100\tparams.md\tAmount in trading currency\nOther\tMain\tBool".into()),
    ]),last_error:Some("refresh failed".into()) };
    let result = snapshot.search("OrderSize").expect("search");
    assert_eq!(result["hits"][0]["path"], "reference/params/index.tsv");
    assert!(
        result["hits"][0]["url"]
            .as_str()
            .expect("citation")
            .contains(&format!("/blob/{}/", "a".repeat(40)))
    );
    assert_eq!(result["knowledge"]["refresh_error"], "refresh failed");
    let page = snapshot.read("reference/intro.md", 1, 50).expect("page");
    assert!(
        page["text"]
            .as_str()
            .expect("text")
            .contains("account quote currency")
    );
    assert!(snapshot.read("../../mcp-auth.json", 1, 10).is_err());
}

/// Documentation discovery must stay within the public reference tree and literal paths.
#[test]
fn public_snapshot_cannot_fetch_private_materials_or_url_traversal() {
    for path in [
        "materials/private.md",
        "reference/../secrets.md",
        "reference/name?token.md",
        "reference/%2e%2e/file.md",
        "reference/file\\name.md",
    ] {
        assert!(!published_document(path), "{path}");
    }
}

/// Minimal public parameter-index shape, retaining units and default provenance separately.
fn parameter_snapshot() -> Snapshot {
    Snapshot { revision: "c".repeat(40), documents: BTreeMap::from([
        ("reference/params/index.tsv".into(),
         "ParamName\tTab\tType\tDefault\tFile\tShortMeaning\nHookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\tWait in milliseconds; the whole event must fit HookTimeFrame.\nEmulatorMode\tUI\tbool\tNO\t08-system.md (sec. 2)\tOnly this strategy's emulation setting.\n".into()),
        ("reference/params/02-detectors.md".into(),
         "# Detectors\n## 1. Other\nOther.\n## 2. MoonHook\nTiming and rollback depend on the detected spike.\n## 3. Next\nOther.".into()),
        ("reference/params/08-system.md".into(), "# System\n## 2. Emulator\nDocumentary defaults are not live values.".into()),
        ("reference/station-mcp-guide.md".into(), "# Guide\n## Strategies\nRead saved values and schema.\n## Orders\nOther.".into()),
    ]), ..Default::default() }
}

/// A continuation must resolve a real section at its cached revision, with supported arguments.
#[test]
fn parameter_reference_reuses_index_meaning_and_actual_section() {
    let snapshot = parameter_snapshot();
    let parameter = snapshot.parameter("hookrollbackwait");
    assert_eq!(parameter["available"], true);
    assert!(
        parameter["meaning"]
            .as_str()
            .unwrap()
            .contains("milliseconds")
    );
    assert_eq!(parameter["documentation_default"], "0");
    let reference = &parameter["doc_ref"];
    assert_eq!(reference["first_line"], 4);
    assert_eq!(reference["lines"], 2);
    assert_eq!(reference["next"]["tool"], "knowledge_read");
    let args = &reference["next"]["arguments"];
    assert!(
        args.get("revision").is_none(),
        "there is no revision input to knowledge_read"
    );
    let read = snapshot
        .read(
            args["path"].as_str().unwrap(),
            args["first_line"].as_u64().unwrap() as usize,
            args["lines"].as_u64().unwrap() as usize,
        )
        .unwrap();
    assert_eq!(read["knowledge"]["revision"], reference["revision"]);
    assert_eq!(
        read["text"],
        "## 2. MoonHook\nTiming and rollback depend on the detected spike."
    );
    assert!(
        reference["url"]
            .as_str()
            .unwrap()
            .ends_with("/reference/params/02-detectors.md#L4")
    );
    assert_eq!(
        snapshot.parameter("EmulatorMode")["documentation_default"],
        "NO"
    );
    assert!(
        snapshot
            .parameter("EmulatorMode")
            .get("effective_value")
            .is_none()
    );
    let mut refreshed = parameter_snapshot();
    refreshed.revision = "d".repeat(40);
    assert_ne!(
        refreshed
            .read(args["path"].as_str().unwrap(), 4, 2)
            .unwrap()["knowledge"]["revision"],
        reference["revision"]
    );
    assert!(
        reference["instruction"]
            .as_str()
            .unwrap()
            .contains("resolve the reference again")
    );
}

/// Malformed/ambiguous reference data must never produce a guessed citation or traversal URL.
#[test]
fn malformed_parameter_references_are_explicitly_unavailable() {
    for index in [
        "HookRollBackWait\tMoonHook\tint\t0\t../secrets.md (sec. 2)\tMeaning",
        "HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. 99)\tMeaning",
        "HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. two)\tMeaning",
        "HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md\tMeaning",
        "HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\t",
        "HookRollBackWait\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\tMeaning\nHOOKROLLBACKWAIT\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\tOther",
    ] {
        let mut snapshot = parameter_snapshot();
        snapshot
            .documents
            .insert("reference/params/index.tsv".into(), index.into());
        let reference = snapshot.parameter("HookRollBackWait");
        assert_eq!(reference["available"], false, "{index}");
        assert!(reference.get("doc_ref").is_none());
    }
    let mut duplicate_section = parameter_snapshot();
    duplicate_section.documents.insert(
        "reference/params/02-detectors.md".into(),
        "## 2. One\n## 2. Two".into(),
    );
    assert_eq!(
        duplicate_section.parameter("HookRollBackWait")["available"],
        false
    );
    assert_eq!(
        Snapshot::default().parameter("HookRollBackWait")["available"],
        false
    );
    assert_eq!(
        Snapshot::default().context_reference("Strategies")["available"],
        false
    );
}

/// Section references cap the supported read size and leave a navigable remainder, never silent loss.
#[test]
fn compact_reference_preserves_coverage_and_full_explicit_reads() {
    let mut snapshot = parameter_snapshot();
    snapshot.documents.insert(
        "reference/station-mcp-guide.md".into(),
        format!(
            "## Strategies\n{}\n## Orders\nOther",
            (0..120)
                .map(|n| format!("Line {n}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    );
    let compact = snapshot.context_reference("Strategies");
    assert!(compact.get("text").is_none());
    assert_eq!(compact["lines"], 100);
    assert_eq!(compact["section_lines"], 121);
    assert_eq!(compact["has_more"], true);
    let first = snapshot
        .read("reference/station-mcp-guide.md", 1, 100)
        .unwrap();
    let remaining = snapshot
        .read(
            "reference/station-mcp-guide.md",
            first["next_line"].as_u64().unwrap() as usize,
            21,
        )
        .unwrap();
    assert_eq!(remaining["text"].as_str().unwrap().lines().count(), 21);
    assert_eq!(first["text"].as_str().unwrap().lines().count(), 100);
    assert!(
        snapshot.context("Strategies")["text"]
            .as_str()
            .unwrap()
            .contains("Line 38")
    );
}

/// A byte-limited read can stop before the advertised section end; resume at its actual next line.
#[test]
fn reference_recovery_uses_actual_read_cursor_after_byte_limit() {
    let mut snapshot = parameter_snapshot();
    snapshot.documents.insert(
        "reference/station-mcp-guide.md".into(),
        format!(
            "## Strategies\n{}\n{}\nLast.\n## Orders",
            "A".repeat(12_000),
            "B".repeat(12_000)
        ),
    );
    let reference = snapshot.context_reference("Strategies");
    let first = snapshot
        .read("reference/station-mcp-guide.md", 1, 100)
        .unwrap();
    assert!(first["next_line"].as_u64().unwrap() < reference["next_line"].as_u64().unwrap());
    let next = snapshot
        .read(
            "reference/station-mcp-guide.md",
            first["next_line"].as_u64().unwrap() as usize,
            2,
        )
        .unwrap();
    assert!(next["text"].as_str().unwrap().starts_with('B'));
    assert!(next["text"].as_str().unwrap().ends_with("Last."));
    assert!(
        reference["instruction"]
            .as_str()
            .unwrap()
            .contains("actual knowledge_read response's next_line")
    );
}

#[test]
fn exact_tab_keeps_one_section_and_separates_extra_fields() {
    let mut docs = parameter_snapshot();
    let index = docs
        .documents
        .get_mut("reference/params/index.tsv")
        .unwrap();
    index.push_str("AnotherField\tMoonHook\tint\t0\t02-detectors.md (sec. 2)\tUnknown unit.\n");
    let extra = vec![
        "hookrollbackwait".into(),
        "EmulatorMode".into(),
        "NoDoc".into(),
    ];
    assert_eq!(
        docs.groups_for(["hookrollbackwait"].into_iter()).unwrap(),
        ["MoonHook"]
    );
    let (names, group) = docs.parameter_group("MoonHook", &extra).unwrap();
    assert_eq!(
        names,
        ["HookRollBackWait", "AnotherField", "EmulatorMode", "NoDoc"]
    );
    assert_eq!(group["group_fields"], 2);
    assert_eq!(group["sections"].as_array().unwrap().len(), 2);
    assert_eq!(group["rows"][0][3], group["rows"][1][3]);
    assert_eq!(group["rows"][3], json!(["NoDoc", null, null, null]));
    assert!(docs.parameter_group("Hook", &[]).is_err());
    assert!(
        Snapshot::default()
            .parameter_group("MoonHook", &[])
            .is_err()
    );
    docs.documents
        .get_mut("reference/params/index.tsv")
        .unwrap()
        .push_str("anotherfield\tMoonHook\tint\t1\tother\tDuplicate\n");
    assert!(docs.parameter_group("MoonHook", &[]).is_err());
}

#[test]
fn discovery_joins_saved_and_kind_visible_tabs_and_preserves_unknowns() {
    let docs = parameter_snapshot();
    let saved = ["hookrollbackwait".into()];
    let visible = ["EmulatorMode".into()];
    let result = docs.group_discovery(79, u64::MAX, 20, &saved, Some(&visible));
    assert_eq!(
        result["rows"],
        json!([["MoonHook", true, false], ["UI", false, true]])
    );
    assert_eq!(
        result["read"]["shared_arguments"],
        json!({"core":"79","strategy_id":u64::MAX.to_string()})
    );
    assert_eq!(
        result["columns"][0],
        result["read"]["add_argument_from_column"]
    );
    assert_eq!(
        docs.group_discovery(79, 1, 20, &saved, None)["rows"],
        json!([["MoonHook", true, null]])
    );
    assert!(
        Snapshot::default().group_discovery(79, 1, 20, &saved, Some(&visible))["rows"].is_null()
    );
}

#[test]
fn exact_documentation_reads_only_selected_fields_and_shares_sections() {
    let docs = parameter_snapshot();
    let names = ["hookrollbackwait".into(), "Missing".into()];
    let answer = docs.field_documentation(&names, 0).unwrap();
    assert_eq!(
        answer["rows"][0],
        json!([
            "hookrollbackwait",
            "Wait in milliseconds; the whole event must fit HookTimeFrame.",
            "0",
            0
        ])
    );
    assert_eq!(answer["rows"][1], json!(["Missing", null, null, null]));
    assert_eq!(answer["sections"].as_array().unwrap().len(), 1);
    assert!(answer.get("tab").is_none());
}

#[test]
fn archive_contract_qualifies_matching_pinned_guide_excerpt() {
    let path = "reference/station-mcp-guide.md";
    let revision = "a".repeat(40);
    let snapshot = Snapshot {
        revision: revision.clone(),
        documents: BTreeMap::from([(
            path.into(),
            "strategy_versions at_ms\nOther workflow".into(),
        )]),
        ..Default::default()
    };
    let page = snapshot.read(path, 1, 1).unwrap();
    assert_eq!(page["text"], "strategy_versions at_ms");
    let contract = page["station_archive_contract"].as_str().unwrap();
    assert!(contract.contains("latest archived observation at or before that time"));
    assert!(contract.contains("Applied configuration at order/fill time remains unknown"));
    assert_eq!(
        page["url"],
        format!("https://github.com/Moonbot-Tech/MoonDoc/blob/{revision}/{path}#L1")
    );
    assert!(snapshot.read(path, 2, 1).unwrap()["station_archive_contract"].is_null());
}

/// A stale Guide claim carries the same qualification on every path that returns the claim.
#[test]
fn absent_fields_qualification_follows_the_returned_guide_claim() {
    let path = "reference/station-mcp-guide.md";
    let stale = "A name in `absent_fields` was not sent by the core: it equals the schema default, or it is not a field of this kind.";
    let corrected = "A name in `absent_fields` was omitted by the core. Check field_status for applicability and origin.";
    let long_line = format!("absent_fields {} {stale}", "x".repeat(800));
    let mut snapshot = Snapshot {
        revision: "a".repeat(40),
        documents: BTreeMap::from([
            (
                path.into(),
                format!(
                    "# Guide\n## Strategies\n{stale}\nstrategy_versions at_ms\n## Orders\n{long_line}"
                ),
            ),
            ("reference/other.md".into(), stale.into()),
        ]),
        ..Default::default()
    };
    let field = "station_absent_fields_contract";
    let direct = snapshot.read(path, 3, 1).unwrap();
    let notice = direct[field].as_str().unwrap();
    assert!(notice.contains("Check field_status for applicability and origin"));
    assert!(notice.contains("live schema default is a candidate"));
    assert!(notice.contains("Keep the value unknown"));
    assert!(notice.contains("cannot establish an effective worker value"));
    assert_eq!(direct["text"], stale);
    assert_eq!(direct["next_line"], 4);
    let context = snapshot.context("Strategies");
    assert_eq!(context[field], notice);
    assert!(context["station_archive_contract"].is_string());
    let compact = snapshot.context_reference("Strategies");
    assert!(compact.get(field).is_none());
    let args = &compact["next"]["arguments"];
    assert_eq!(compact["next"]["tool"], "knowledge_read");
    let followed = snapshot
        .read(
            args["path"].as_str().unwrap(),
            args["first_line"].as_u64().unwrap() as usize,
            args["lines"].as_u64().unwrap() as usize,
        )
        .unwrap();
    assert_eq!(followed[field], notice);
    assert_eq!(followed["text"], context["text"]);
    assert_eq!(followed["next_line"], context["next_line"]);
    let hits = snapshot.search("absent_fields").unwrap();
    let hits = hits["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 3);
    let mut qualified = hits.iter().filter(|hit| hit.get(field).is_some());
    let hit = qualified.next().unwrap();
    assert_eq!(hit["excerpt"], stale);
    assert_eq!(hit["url"], direct["url"]);
    assert_eq!(hit[field], notice);
    assert!(qualified.next().is_none());

    snapshot.revision = "b".repeat(40);
    snapshot.documents.insert(
        path.into(),
        format!("# Guide\n## Strategies\n{corrected}\nstrategy_versions at_ms"),
    );
    let context = snapshot.context("Strategies");
    assert!(context.get(field).is_none());
    assert!(context["station_archive_contract"].is_string());
    let hits = snapshot.search("absent_fields").unwrap();
    assert!(
        hits["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|hit| hit.get(field).is_none())
    );
}
