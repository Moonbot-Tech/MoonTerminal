//! Revision-pinned public MoonDoc snapshots. No bot data is sent to the documentation source.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::auth::now;

/// Maximum uncompressed knowledge bytes, bounding both download and retained cache memory.
const MAX_BYTES: usize = 12 * 1024 * 1024;
const SOURCE: &str = "https://api.github.com/repos/Moonbot-Tech/MoonDoc";

/// A complete set from exactly one public commit, atomically published to readers.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub revision: String,
    pub checked_ms: i64,
    documents: BTreeMap<String, String>,
    #[serde(skip)]
    pub last_error: Option<String>,
}

/// Shared readers never wait for a network call or see a partially downloaded revision.
pub(super) type SharedKnowledge = Arc<RwLock<Snapshot>>;

/// Reuse the last known public documentation without initiating a refresh.
pub(super) fn load_saved() -> SharedKnowledge {
    Arc::new(RwLock::new(read_saved()))
}

/// The last complete snapshot on disk, or an empty one.
fn read_saved() -> Snapshot {
    let path = moon_core::config::paths::station_mcp_knowledge();
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() <= (MAX_BYTES * 2) as u64 => std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default(),
        _ => Snapshot::default(),
    }
}

/// Background refresh lifecycle; stopping wakes the six-hour wait immediately.
pub(super) struct Worker {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    /// Load the last good snapshot, then check the public repository outside the owner thread.
    pub fn start() -> Result<(Self, SharedKnowledge)> {
        Self::run(load_saved(), false)
    }

    /// The same for a caller that may not read the file itself: the snapshot is empty until the
    /// worker has loaded the saved one.
    pub fn start_empty() -> Result<(Self, SharedKnowledge)> {
        Self::run(Default::default(), true)
    }

    /// Let the worker end by itself instead of waiting for it.
    pub fn retire(mut self) {
        self.stop.take();
        self.thread.take();
    }

    fn run(shared: SharedKnowledge, load_first: bool) -> Result<(Self, SharedKnowledge)> {
        let output = shared.clone();
        let (stop, receiver) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("mcp-moondoc".into())
            .spawn(move || {
                let path = moon_core::config::paths::station_mcp_knowledge();
                if load_first {
                    let saved = read_saved();
                    if let Ok(mut active) = output.write() {
                        *active = saved;
                    }
                }
                let agent: ureq::Agent = ureq::Agent::config_builder()
                    .https_only(true)
                    .max_redirects(0)
                    .timeout_global(Some(Duration::from_secs(15)))
                    .build()
                    .into();
                loop {
                    let current = output
                        .read()
                        .map(|s| s.revision.clone())
                        .unwrap_or_default();
                    let result = refresh(&agent, &current, &receiver);
                    match result {
                        Ok(Some(snapshot)) => {
                            let save = serde_json::to_vec(&snapshot)
                                .map_err(anyhow::Error::from)
                                .and_then(|bytes| {
                                    moon_core::config::write_file_atomic(
                                        &path,
                                        &bytes,
                                        "MoonDoc snapshot",
                                    )
                                });
                            match save {
                                Ok(()) => {
                                    if let Ok(mut active) = output.write() {
                                        *active = snapshot;
                                    }
                                }
                                Err(e) => {
                                    if let Ok(mut active) = output.write() {
                                        active.last_error =
                                            Some(format!("cache write failed: {e}"));
                                    }
                                }
                            }
                        }
                        Ok(None) => {
                            if let Ok(mut active) = output.write() {
                                active.checked_ms = now();
                                active.last_error = None;
                            }
                        }
                        Err(e) => {
                            if let Ok(mut active) = output.write() {
                                active.last_error = Some(e.to_string());
                            }
                        }
                    }
                    match receiver.recv_timeout(Duration::from_secs(6 * 60 * 60)) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
            })?;
        Ok((
            Self {
                stop: Some(stop),
                thread: Some(thread),
            },
            shared,
        ))
    }
}

impl Drop for Worker {
    /// An in-flight fetch is bounded by the HTTP timeout; no new file starts after cancellation.
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Fetch bounded public data only; redirects cannot turn a fixed GitHub source into arbitrary URLs.
fn fetch(agent: &ureq::Agent, url: &str, limit: u64) -> Result<String> {
    let mut response = agent
        .get(url)
        .header("User-Agent", "MoonStation-MoonDoc")
        .call()?;
    ensure!(
        response.status().is_success(),
        "MoonDoc fetch returned {}",
        response.status()
    );
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_string()?)
}

/// Pin the tree and every raw document to one SHA; failure keeps the entire old snapshot.
fn refresh(
    agent: &ureq::Agent,
    current: &str,
    stop: &mpsc::Receiver<()>,
) -> Result<Option<Snapshot>> {
    let head: Value = serde_json::from_str(&fetch(
        agent,
        &format!("{SOURCE}/commits/main"),
        256 * 1024,
    )?)?;
    let revision = head["sha"].as_str().context("MoonDoc commit has no SHA")?;
    ensure!(
        revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid MoonDoc SHA"
    );
    if revision == current {
        return Ok(None);
    }
    let tree: Value = serde_json::from_str(&fetch(
        agent,
        &format!("{SOURCE}/git/trees/{revision}?recursive=1"),
        1024 * 1024,
    )?)?;
    ensure!(
        tree["truncated"].as_bool() == Some(false),
        "incomplete MoonDoc tree"
    );
    let entries = tree["tree"].as_array().context("MoonDoc tree missing")?;
    let mut documents = BTreeMap::new();
    let mut total = 0;
    for entry in entries {
        let Some(path) = entry["path"].as_str() else {
            continue;
        };
        if entry["type"] != "blob" || !published_document(path) {
            continue;
        }
        ensure!(
            matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "MoonDoc refresh stopped"
        );
        ensure!(
            entry["size"]
                .as_u64()
                .is_some_and(|size| size <= 1024 * 1024),
            "MoonDoc file exceeds limit"
        );
        ensure!(documents.len() < 256, "MoonDoc file count exceeds limit");
        let url =
            format!("https://raw.githubusercontent.com/Moonbot-Tech/MoonDoc/{revision}/{path}");
        let text = fetch(agent, &url, 1024 * 1024)?;
        total += text.len();
        ensure!(total <= MAX_BYTES, "MoonDoc snapshot exceeds limit");
        documents.insert(path.to_owned(), text);
    }
    ensure!(
        documents.contains_key("llms.txt") && documents.contains_key("reference/params/index.tsv"),
        "MoonDoc required indexes missing"
    );
    Ok(Some(Snapshot {
        revision: revision.into(),
        checked_ms: now(),
        documents,
        last_error: None,
    }))
}

/// Cache public reference, trading explanations and strategy examples; never follow document links.
fn published_document(path: &str) -> bool {
    !path.contains("..")
        && !path.contains(['?', '#', '%', '\\'])
        && (path == "llms.txt"
            || path == "README.md"
            || (["reference/", "concepts/", "examples/strategies/"]
                .iter()
                .any(|prefix| path.starts_with(prefix))
                && (path.ends_with(".md") || path.ends_with(".tsv"))))
}

impl Snapshot {
    /// Attach the relevant maintained workflow to live facts instead of relying on model memory.
    /// Missing guidance is explicit while an installation waits for its first public snapshot.
    pub fn context(&self, topic: &str) -> Value {
        let path = "reference/station-mcp-guide.md";
        let heading = format!("## {topic}");
        let section = self.documents.get(path).and_then(|document| {
            let first = document.lines().position(|line| line == heading)?;
            let count = 1 + document
                .lines()
                .skip(first + 1)
                .take_while(|line| !line.starts_with("## "))
                .count();
            Some((first, count.min(40)))
        });
        match section {
            Some((first, count)) => self
                .read(path, first + 1, count)
                .unwrap_or_else(|_| json!({"available":false,"path":path})),
            None => {
                json!({"available":false,"path":path,"topic":topic,"instruction":"Use knowledge_search for current reference; do not invent missing capabilities or field meanings."})
            }
        }
    }

    /// A compact, revision-qualified guide continuation; the full section remains explicitly readable.
    pub fn context_reference(&self, topic: &str) -> Value {
        self.section_reference("reference/station-mcp-guide.md", &format!("## {topic}"))
            .unwrap_or_else(|| json!({"available":false,"topic":topic,"reason":"guide section unavailable or ambiguous","instruction":"Use knowledge_search; do not invent missing guidance."}))
    }

    /// Index rows with their canonical parameter and tab; the remaining columns are parsed by parameter().
    fn index_rows(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.documents
            .get("reference/params/index.tsv")
            .into_iter()
            .flat_map(|index| index.lines())
            .filter(|line| !line.starts_with("ParamName\tTab\t"))
            .filter_map(|line| {
                let mut columns = line.split('\t');
                Some((columns.next()?, columns.next()?, line))
            })
    }

    /// Show which maintained tabs actually contain a named saved field.
    pub fn groups_for<'a>(&self, names: impl Iterator<Item = &'a str>) -> Option<Vec<&str>> {
        self.documents.get("reference/params/index.tsv")?;
        let names: std::collections::BTreeSet<_> = names.map(str::to_ascii_lowercase).collect();
        Some(
            self.index_rows()
                .filter(|(field, tab, _)| {
                    !tab.is_empty() && names.contains(&field.to_ascii_lowercase())
                })
                .map(|(_, tab, _)| tab)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
        )
    }

    /// Join indexed tabs for saved keys and schema-visible keys; a missing source stays unknown.
    pub fn group_discovery(
        &self,
        core: u64,
        id: u64,
        kind: u8,
        saved: &[String],
        visible: Option<&[String]>,
    ) -> Value {
        let tabs = self
            .groups_for(saved.iter().map(String::as_str))
            .map(|saved_tabs| {
                let mut rows = BTreeMap::new();
                for tab in saved_tabs {
                    rows.insert(tab, (true, visible.map(|_| false)));
                }
                if let Some(fields) = visible {
                    for tab in self
                        .groups_for(fields.iter().map(String::as_str))
                        .unwrap_or_default()
                    {
                        rows.entry(tab).or_insert((false, None)).1 = Some(true);
                    }
                }
                rows.into_iter()
                    .map(|(tab, (saved, visible))| json!([tab, saved, visible]))
                    .collect::<Vec<_>>()
            });
        json!({"kind":kind,"kind_schema_available":visible.is_some(),"columns":["doc_group","has_saved_fields","has_kind_visible_fields"],"rows":tabs,
            "read":{"tool":"strategy_read","shared_arguments":{"core":core.to_string(),"strategy_id":id.to_string()},"add_argument_from_column":"doc_group"},
            "scope":"Add the chosen doc_group cell to shared_arguments. Each flag means at least one indexed field in this tab. Null rows mean index unavailable; null visibility means kind schema unavailable. Other tabs can affect operation."})
    }

    /// Resolve a documented tab once, then use the existing selected-read path for live status.
    /// Meaning and documentary defaults have a separate source from saved or schema-candidate values.
    pub fn parameter_group(&self, tab: &str, extra: &[String]) -> Result<(Vec<String>, Value)> {
        ensure!(
            self.documents.contains_key("reference/params/index.tsv"),
            "MoonDoc parameter index unavailable; use strategy_read with known fields"
        );
        let mut names = Vec::new();
        for (field, _, _) in self.index_rows().filter(|(_, group, _)| *group == tab) {
            ensure!(
                !field.is_empty()
                    && field.len() <= 128
                    && !names
                        .iter()
                        .any(|name: &String| name.eq_ignore_ascii_case(field)),
                "ambiguous or malformed MoonDoc group; select known fields explicitly"
            );
            names.push(field.to_owned());
            ensure!(
                names.len() <= 64,
                "MoonDoc group exceeds 64 fields; select known fields explicitly"
            );
        }
        ensure!(
            !names.is_empty(),
            "MoonDoc tab not found at this revision; use strategy_read view doc_groups or search the parameter index"
        );
        let group_fields = names.len();
        for field in extra {
            if !names.iter().any(|name| name.eq_ignore_ascii_case(field)) {
                names.push(field.clone());
            }
        }
        ensure!(
            names.len() <= 64,
            "MoonDoc group plus additional fields exceeds 64; reduce the additional selection"
        );
        let mut docs = self.field_documentation(&names, group_fields)?;
        docs["tab"] = json!(tab);
        docs["group_fields"] = json!(group_fields);
        docs["scope"] = json!(
            "First group_fields rows are the indexed tab; remaining rows are requested extras. Other tabs can affect operation. Null documentation cells are unknown. Defaults here are documentary; see field_status for saved/schema origins. Section reads must return the knowledge.revision of this result; if it changed, resolve the group again."
        );
        Ok((names, docs))
    }

    /// The public index carries units and dependencies in its short meaning when documented.
    /// Indexed group members require a unique reference; an exact extra can lack documentation.
    pub fn field_documentation(&self, names: &[String], group_fields: usize) -> Result<Value> {
        let mut sections = Vec::new();
        let mut rows = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let item = self.parameter(name);
            ensure!(
                i >= group_fields || item["available"] == true,
                "MoonDoc tab contains an unavailable or ambiguous parameter reference for {name}; select known fields explicitly"
            );
            let section = item
                .get("doc_ref")
                .and_then(|reference| reference.get("next"))
                .map(|next| {
                    if let Some(position) = sections.iter().position(|known| known == next) {
                        position
                    } else {
                        sections.push(next.clone());
                        sections.len() - 1
                    }
                });
            rows.push(json!([
                name,
                item["meaning"],
                item["documentation_default"],
                section
            ]));
        }
        Ok(
            json!({"columns":["name","indexed_meaning","documentation_default","section_index"],"rows":rows,"sections":sections,
            "scope":"Exact requested fields. Units and dependencies are stated only where documented in the indexed meaning. Null cells are unknown; documentary defaults do not establish live values. Check knowledge.revision when reading sections."}),
        )
    }

    /// Project maintained meaning and a real section from the cached TSV, never a second catalogue.
    pub fn parameter(&self, name: &str) -> Value {
        let unavailable = || json!({"available":false,"reason":"parameter index or section unavailable, malformed or ambiguous"});
        let matches: Vec<_> = self
            .index_rows()
            .filter(|(field, _, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, _, line)| line)
            .collect();
        if matches.len() != 1 {
            return unavailable();
        }
        let columns: Vec<_> = matches[0].splitn(6, '\t').collect();
        if columns.len() != 6 || columns.iter().any(|column| column.trim().is_empty()) {
            return unavailable();
        }
        let Some((file, section)) = columns[4].split_once(" (sec. ") else {
            return unavailable();
        };
        let Some(section) = section
            .strip_suffix(')')
            .and_then(|number| number.parse::<u16>().ok())
        else {
            return unavailable();
        };
        let Some(basename) = file.strip_suffix(".md") else {
            return unavailable();
        };
        if basename.is_empty() || basename.contains(['/', '\\', '.', '?', '#', '%']) {
            return unavailable();
        }
        let path = format!("reference/params/{file}");
        let Some(document) = self.documents.get(&path) else {
            return unavailable();
        };
        let prefix = format!("## {section}. ");
        let headings: Vec<_> = document
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .collect();
        if headings.len() != 1 {
            return unavailable();
        }
        let Some(reference) = self.section_reference(&path, headings[0]) else {
            return unavailable();
        };
        json!({"available":true,"name":columns[0],"meaning":columns[5],
            "documentation_default":columns[3],"default_origin":"public documentation, not a live schema or runtime value",
            "doc_ref":reference})
    }

    /// Resolve an actual unique heading, with bounded read arguments and explicit remainder.
    fn section_reference(&self, path: &str, heading: &str) -> Option<Value> {
        if self.revision.len() != 40 || !self.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let document = self.documents.get(path)?;
        let lines: Vec<_> = document.lines().collect();
        let positions: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| **line == heading)
            .map(|(index, _)| index)
            .collect();
        if positions.len() != 1 {
            return None;
        }
        let first = positions[0];
        let total = 1 + lines
            .iter()
            .skip(first + 1)
            .take_while(|line| !line.starts_with("## "))
            .count();
        let count = total.min(100);
        Some(
            json!({"available":true,"revision":self.revision,"path":path,"first_line":first+1,
            "lines":count,"section_lines":total,"has_more":total>count,"next_line":first+1+count,
            "url":self.url(path,first+1),
            "next":{"tool":"knowledge_read","arguments":{"path":path,"first_line":first+1,"lines":count}},
            "instruction":"Compare the knowledge_read revision with this reference; if it changed, resolve the reference again. knowledge_read cannot pin a revision. If truncated, continue from the actual knowledge_read response's next_line (not this reference's requested end); the byte budget may return fewer lines."}),
        )
    }

    /// Every answer carries revision, age and refresh failure so stale knowledge is visible.
    pub fn metadata(&self) -> Value {
        json!({"source":"Moonbot-Tech/MoonDoc", "revision":self.revision, "checked_at_ms":self.checked_ms,
            "age_ms":now().saturating_sub(self.checked_ms), "refresh_error":self.last_error,
            "content_is_reference_data":true})
    }

    /// Exact parameter spelling wins, then lexical matches; results include navigable line ranges.
    pub fn search(&self, query: &str) -> Result<Value> {
        ensure!(
            !self.documents.is_empty(),
            "MoonDoc is not available yet; retry after synchronization"
        );
        ensure!(
            !query.trim().is_empty() && query.len() <= 256,
            "query must contain 1..256 bytes"
        );
        let needle = query.to_lowercase();
        let terms: Vec<_> = needle.split_whitespace().collect();
        let mut matches = Vec::new();
        for (path, text) in &self.documents {
            for (index, line) in text.lines().enumerate() {
                let lower = line.to_lowercase();
                let exact = line
                    .split('\t')
                    .next()
                    .is_some_and(|field| field.eq_ignore_ascii_case(query));
                let score = if exact {
                    100
                } else if lower.contains(&needle) {
                    20
                } else {
                    terms.iter().filter(|term| lower.contains(**term)).count()
                };
                if score == 0 {
                    continue;
                }
                matches.push((score, path, index + 1, line));
            }
        }
        matches.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        let hits: Vec<_> = matches
            .into_iter()
            .take(12)
            .map(|(_, path, line, text)| {
                let excerpt: String = text.chars().take(800).collect();
                let mut hit =
                    json!({"path":path,"line":line,"excerpt":excerpt,"url":self.url(path,line)});
                qualify_strategy_absence(path, &excerpt, &mut hit);
                hit
            })
            .collect();
        Ok(
            json!({"knowledge":self.metadata(),"hits":hits,"next":"Use knowledge_read for the surrounding section; preserve exact field names."}),
        )
    }

    /// Read a bounded neighborhood, including surrounding causal context rather than isolated hits.
    pub fn read(&self, path: &str, first: usize, count: usize) -> Result<Value> {
        let document = self
            .documents
            .get(path)
            .context("document is not in the public snapshot")?;
        let first = first.max(1);
        let mut lines = Vec::new();
        let mut bytes = 0;
        let mut truncated_line = None;
        for line in document.lines().skip(first - 1).take(count.clamp(1, 100)) {
            if bytes + line.len() > 20_000 {
                if lines.is_empty() {
                    let end = line.floor_char_boundary(20_000);
                    lines.push(&line[..end]);
                    truncated_line = Some(first);
                }
                break;
            }
            bytes += line.len();
            lines.push(line);
        }
        let text = lines.join("\n");
        let mut answer = json!({"knowledge":self.metadata(),"path":path,"first_line":first,"next_line":first+lines.len(),
            "text":text,"truncated_line":truncated_line,"url":self.url(path,first)});
        qualify_strategy_absence(path, &text, &mut answer);
        if path == "reference/station-mcp-guide.md"
            && lines
                .iter()
                .any(|line| line.contains("at_ms") || line.contains("version in effect"))
        {
            answer["station_archive_contract"] = json!(
                "strategy_versions.at_ms returns the latest archived observation at or before that time. Inspect valid_to_ms. Applied configuration at order/fill time remains unknown."
            );
        }
        Ok(answer)
    }

    /// Link to the exact cached revision so later publication cannot change the cited evidence.
    fn url(&self, path: &str, line: usize) -> String {
        format!(
            "https://github.com/Moonbot-Tech/MoonDoc/blob/{}/{path}#L{line}",
            self.revision
        )
    }
}

/// Qualify the cached Guide claim alongside the returned text until MoonDoc corrects the line.
fn qualify_strategy_absence(path: &str, excerpt: &str, answer: &mut Value) {
    if path == "reference/station-mcp-guide.md"
        && excerpt.lines().any(|line| {
            line.contains("absent_fields")
                && line.contains("it equals the schema default, or it is not a field of this kind")
        })
    {
        answer["station_absent_fields_contract"] = json!(
            "Requested fields under absent_fields were omitted by the core. Check field_status for applicability and origin. For a visible field, a supplied live schema default is a candidate. Keep the value unknown when the schema or the visible field’s usable default is missing. These observations cannot establish an effective worker value."
        );
    }
}

#[cfg(test)]
mod tests;
