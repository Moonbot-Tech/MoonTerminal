//! Static contracts for the build, macOS probe and release workflows: CI must run the whole test
//! suite on pull requests, runner-starved probes retry only without executing steps, and releases
//! must build one exact canonical tag and verify the published executable.
//!
//! This exists because the workflow built the binary and nothing else for the project's whole
//! history, so a test suite that did not even compile sat on `main` unnoticed. The guard is
//! deliberately textual, like `moonproto_feature_guard.rs` next to it: the workspace declares
//! no dev-dependencies, and a YAML parser is not worth becoming the first one.
//!
//! What it does NOT catch, stated plainly rather than implied:
//!
//! - **Deleting the job.** These assertions only run because CI runs the suite. Remove the job
//!   and they stop running in CI too — they would redden only for someone running `cargo test`
//!   locally. The same goes for any narrowing that drops `moon-core` from the run.
//! - **Merging past a red check.** The ruleset on `main` requires a pull request and the
//!   `alena-review` mark but none of the CI checks, so nothing mechanically stops a red merge.
//!   Closing both holes needs these checks to be required, which is a repository admin setting
//!   and cannot be expressed in this file.
//! - **A deliberately defeated command.** The command shape is checked, not its runtime
//!   behaviour; someone determined to neuter the gate can. The target is the plausible
//!   accident — shaving CI minutes, silencing a red job to land something else — not sabotage.
//! - **Narrowing the trigger rather than the job.** [`the_workflow_still_runs_on_pull_requests`]
//!   only checks that the trigger exists. Adding `paths:` or `branches:` filters under it would
//!   quietly exclude pull requests from CI while the assertion still passes.
//! - **A wholesale reindent of the YAML**, or renaming the job. Both fail loudly rather than
//!   silently, which is the safe direction for a gate — fix [`TEST_JOB`] and move on.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

/// The job key this guard is pinned to.
///
/// Pinned by NAME rather than by "whichever job mentions `cargo test`": with the loose form, a
/// second test-running job added above this one in the file would silently capture every
/// assertion below, leaving the real gate unchecked while the suite still reported green.
const TEST_JOB: &str = "tests";

/// The job that builds, tests and lints the station for the Linux target it ships for.
const STATION_JOB: &str = "station-linux";

/// The env line that holds the x86_64 station's C at the target's own baseline, in the gate and in
/// the release alike: without it the C inherits the runner image's compiler default, and v0.67.1
/// inherited AVX2/FMA from `ubuntu-latest` = 26.04 and died with SIGILL on pre-Haswell servers.
const STATION_BASELINE_CFLAGS: &str =
    "CFLAGS_x86_64_unknown_linux_musl: -march=x86-64 -mtune=generic";

/// The script that starts an x86_64 station under an emulated CPU without AVX.
const STATION_BASELINE_SMOKE: &str = "bash .github/scripts/station-baseline-smoke.sh";

/// Every `build.yml` job that compiles the workspace and therefore runs the lockfile contract's
/// three steps (verify -> refresh MoonUI -> assert nothing else moved). `audit` is deliberately
/// excluded: it runs cargo-deny over the already-committed lock and never touches it.
const COMPILING_JOBS: [&str; 4] = ["windows", TEST_JOB, "clippy", STATION_JOB];

/// The diagnostic macOS compile, separated so its cancellation cannot fail the gating build.
const MACOS_PROBE_JOB: &str = "macos-probe";

/// The diagnostic Linux build of the graphical terminal, separated from the gating build for the
/// same reason as the macOS probe: a platform that is not a gate must not fail like one.
const LINUX_PROBE_JOB: &str = "linux-probe";

/// The job that starts the Linux probe's binary on a virtual display.
const LINUX_SMOKE_JOB: &str = "linux-smoke";

/// The job that runs the tests only a Linux machine can: the self-update's Linux steps and the
/// terminal crate's unit tests.
const LINUX_TESTS_JOB: &str = "linux-tests";

/// The `release.yml` jobs that compile the terminal, and so must ship MoonUI at its latest master
/// through the same lockfile contract as `build.yml`'s compiling jobs. The station jobs are left
/// out: `moon-station` does not depend on MoonUI.
const RELEASE_TERMINAL_JOBS: [&str; 3] = ["windows", "macos-slice", "linux"];

/// Every job that must run the lockfile contract, with the workflow text it lives in: the build's
/// compiling jobs, the standalone macOS and Linux probes and `release.yml`'s terminal jobs.
fn lockfile_contract_jobs() -> Vec<(&'static str, String, &'static str)> {
    let build = workflow_text();
    let release = release_workflow_text();
    let mut jobs: Vec<(&'static str, String, &'static str)> = COMPILING_JOBS
        .iter()
        .map(|job| ("build.yml", build.clone(), *job))
        .collect();
    jobs.push((
        "macos-probe.yml",
        macos_probe_workflow_text(),
        MACOS_PROBE_JOB,
    ));
    // The Linux probe uploads a binary people run, so it is held to the same contract.
    jobs.push((
        "linux-probe.yml",
        linux_probe_workflow_text(),
        LINUX_PROBE_JOB,
    ));
    jobs.push((
        "linux-probe.yml",
        linux_probe_workflow_text(),
        LINUX_TESTS_JOB,
    ));
    jobs.extend(
        RELEASE_TERMINAL_JOBS
            .iter()
            .map(|job| ("release.yml", release.clone(), *job)),
    );
    jobs
}

/// The compiling jobs that BLOCK a merge — the Windows `.exe` gate, the `tests` gate, the
/// `clippy` gate and the station's Linux gate — and so must neither be silently skipped nor
/// downgraded to a probe. The diagnostic macOS job lives in another workflow and is not a gate.
const GATING_JOBS: [&str; 4] = ["windows", TEST_JOB, "clippy", STATION_JOB];

/// The only job-level `if:` a `GATING_JOBS` member may carry, normalized the same way
/// [`normalize_if_condition`] normalizes what it reads from `build.yml`. The weekly `schedule:`
/// trigger (`build.yml`'s `on:` header) exists for the `audit` job alone, so these gates skip
/// it and nothing else.
const EXPECTED_SCHEDULE_EXCLUSION: &str = "github.event_name != 'schedule'";

/// Normalize a job-level `if:` line for comparison against [`EXPECTED_SCHEDULE_EXCLUSION`]:
/// strip the `if:` prefix, unwrap the optional `${{ ... }}` expression form (GitHub accepts a
/// bare condition and an explicitly-wrapped one equally), collapse internal whitespace, and fold
/// `'schedule'`/`"schedule"` to one quote style. A semantics-preserving YAML reformat (requoting,
/// re-wrapping, incidental spacing) must not redden the guard that checks this — only an actual
/// widening of the condition may.
fn normalize_if_condition(line: &str) -> String {
    let after_if = line
        .trim()
        .strip_prefix("if:")
        .unwrap_or_else(|| line.trim())
        .trim();
    let unwrapped = after_if
        .strip_prefix("${{")
        .and_then(|s| s.strip_suffix("}}"))
        .map(str::trim)
        .unwrap_or(after_if);
    unwrapped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('"', "'")
}

/// The third blocking gate CONTRIBUTING.md promises, alongside `TEST_JOB` and the Windows `.exe`
/// job: cargo-deny over the committed lock. Runs on its own weekly `schedule:` trigger too, so an
/// advisory published against a pinned version doesn't sit unnoticed between PRs — the three
/// `COMPILING_JOBS` skip that trigger instead.
const AUDIT_JOB: &str = "audit";

/// The formatting gate's job key, separate from compilation and test gates.
const FMT_JOB: &str = "fmt";

/// The clippy gate's job key. It compiles, so it is also in [`COMPILING_JOBS`] and [`GATING_JOBS`].
const CLIPPY_JOB: &str = "clippy";

fn workspace_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("moon-core must live under workspace/crates")
        .to_path_buf()
}

fn workflow_path() -> PathBuf {
    workspace_dir().join(".github/workflows/build.yml")
}

fn workflow_text() -> String {
    let path = workflow_path();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn release_workflow_path() -> PathBuf {
    workspace_dir().join(".github/workflows/release.yml")
}

fn release_workflow_text() -> String {
    let path = release_workflow_path();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Read one of the standalone macOS probe workflows by its repository-relative file name.
fn macos_workflow_text(file: &str) -> String {
    let path = workspace_dir().join(".github/workflows").join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Read the standalone diagnostic macOS probe workflow.
fn macos_probe_workflow_text() -> String {
    macos_workflow_text("macos-probe.yml")
}

/// Read the standalone diagnostic workflow that builds and starts the Linux terminal.
fn linux_probe_workflow_text() -> String {
    let path = workspace_dir().join(".github/workflows/linux-probe.yml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Read the build guide whose Linux package lists the probe is the proof of.
fn mac_linux_build_guide_text() -> String {
    let path = workspace_dir().join("docs/MAC_LINUX_BUILD.md");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Package names a job's named step hands to `apt-get install`.
///
/// Reads the continuation lines of that one command: the step's body up to the next step, minus
/// the command words and its flags. Returns nothing when the step or the command is missing, so a
/// caller asserting on the result also catches a renamed step.
fn apt_packages_of_step(body: &[&str], step_name: &str) -> Vec<String> {
    let Some(start) = body
        .iter()
        .position(|line| line.trim() == format!("- name: {step_name}"))
    else {
        return Vec::new();
    };
    let step: Vec<&str> = body[start + 1..]
        .iter()
        .take_while(|line| !line.trim_start().starts_with("- "))
        .copied()
        .collect();
    let Some(install) = step
        .iter()
        .position(|line| line.contains("apt-get install"))
    else {
        return Vec::new();
    };
    let mut packages = Vec::new();
    for line in &step[install..] {
        packages.extend(
            line.split_whitespace()
                .filter(|word| {
                    !word.starts_with('-') && !["apt-get", "install", "\\"].contains(word)
                })
                .map(str::to_string),
        );
        // The command ends on the first line that does not continue onto the next.
        if !line.trim_end().ends_with('\\') {
            break;
        }
    }
    packages
}

/// Read the workflow that listens for completed macOS probe attempts.
fn macos_probe_retry_workflow_text() -> String {
    macos_workflow_text("macos-probe-retry.yml")
}

/// Read the runner-acquisition classifier invoked by the retry workflow.
fn macos_probe_retry_script_text() -> String {
    let path = workspace_dir().join(".github/scripts/retry-macos-probe.sh");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn release_verifier_text() -> String {
    let path = release_workflow_path()
        .parent()
        .expect("release workflow must have a parent")
        .parent()
        .expect("workflows must live under .github")
        .join("scripts/verify-release-assets.sh");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn release_validator_text() -> String {
    let path = release_workflow_path()
        .parent()
        .expect("release workflow must have a parent")
        .parent()
        .expect("workflows must live under .github")
        .join("scripts/validate-release-tag.sh");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn release_publisher_text() -> String {
    let path = release_workflow_path()
        .parent()
        .expect("release workflow must have a parent")
        .parent()
        .expect("workflows must live under .github")
        .join("scripts/publish-verified-release.sh");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Remove shell comment lines so disabled security checks cannot satisfy static contracts.
fn shell_code(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every job key in the `jobs:` section, in file order.
///
/// Enumerated rather than listed by hand: a rule that must hold for "every release job" has to
/// find a job added after the rule was written, which a hardcoded list cannot do.
fn job_names(text: &str) -> Vec<&str> {
    let after_jobs = text
        .split_once(
            "
jobs:
",
        )
        .map(|(_, rest)| rest)
        .expect("the workflow must declare a top-level `jobs:` section");

    after_jobs
        .lines()
        .filter(|line| {
            line.starts_with("  ")
                && !line.starts_with("   ")
                && line.trim_end().ends_with(':')
                && !line.trim_start().starts_with('#')
        })
        .map(|line| line.trim().trim_end_matches(':'))
        .collect()
}

/// The value of `key` in a job's `container:`, read from either spelling GitHub accepts: the
/// one-line `container: <image>` (which carries only `image`) or the mapping, whose keys sit on
/// the indented lines right below it. Comments are already stripped from `body` by `job_body`.
fn container_field(body: &[&str], key: &str) -> Option<String> {
    let at = body
        .iter()
        .position(|line| line.trim_start().starts_with("container:"))?;
    let inline = body[at].trim().trim_start_matches("container:").trim();
    if !inline.is_empty() {
        return (key == "image").then(|| inline.to_owned());
    }
    let indent = body[at].len() - body[at].trim_start().len();
    body[at + 1..]
        .iter()
        .take_while(|line| line.len() - line.trim_start().len() > indent)
        .find_map(|line| line.trim().strip_prefix(&format!("{key}:")))
        .map(|value| value.trim().to_owned())
}

/// Body lines of the named job, comments stripped.
///
/// A job key is the only thing indented exactly two spaces inside the `jobs:` section, so the
/// split needs no YAML parser.
fn job_body<'a>(text: &'a str, want: &str) -> Option<Vec<&'a str>> {
    let after_jobs = text
        .split_once("\njobs:\n")
        .map(|(_, rest)| rest)
        .expect("the workflow must declare a top-level `jobs:` section");

    let is_comment = |line: &str| line.trim_start().starts_with('#');
    let is_job_key = |line: &str| {
        line.starts_with("  ")
            && !line.starts_with("   ")
            && line.trim_end().ends_with(':')
            && !is_comment(line)
    };

    let mut body: Option<Vec<&str>> = None;
    for line in after_jobs.lines() {
        if is_job_key(line) {
            if body.is_some() {
                break; // the next job starts here
            }
            if line.trim().trim_end_matches(':') == want {
                body = Some(Vec::new());
            }
        } else if let Some(body) = body.as_mut() {
            if !is_comment(line) {
                body.push(line);
            }
        }
    }
    body
}

/// The complete run command beginning with `prefix`, including block-form continuations.
///
/// Anchored on `run:` rather than matched anywhere in the body, because a step's `name:` line
/// precedes its `run:` line — a step renamed to "Run cargo test suite" would otherwise be
/// picked up as the command itself. Both the inline and the block form (`run: |` with the
/// command on the following line) are accepted: a meaning-preserving reformat must not turn the
/// gate red.
fn run_command(body: &[&str], prefix: &str) -> Option<String> {
    for (i, line) in body.iter().enumerate() {
        let Some(rest) = line.trim().strip_prefix("run:") else {
            continue;
        };
        let rest = rest.trim();
        let cmd = if rest.is_empty() || rest.starts_with('|') || rest.starts_with('>') {
            let indent = line.len() - line.trim_start().len();
            body[i + 1..]
                .iter()
                .take_while(|l| l.trim().is_empty() || l.len() - l.trim_start().len() > indent)
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            rest.to_string()
        };
        if cmd.starts_with(prefix) {
            return Some(cmd);
        }
    }
    None
}

/// Find the suite command in the named test gate rather than an unrelated job or doc-test step.
fn test_command(text: &str) -> String {
    let body = job_body(text, TEST_JOB)
        .unwrap_or_else(|| panic!("build.yml must keep a `{TEST_JOB}:` job that runs the suite"));
    run_command(&body, "cargo nextest run").unwrap_or_else(|| {
        panic!("job `{TEST_JOB}` must run `cargo nextest run` — CI that only builds lets a broken suite reach main")
    })
}

/// Breakage guarded: narrowing the suite in `.github/workflows/build.yml` — the `tests` job's
/// command changed from `cargo nextest run --workspace` to `cargo nextest run --workspace --exclude
/// moon-ui-gpui` (or `-p moon-core`, or `--lib`, or `--no-run`) to shave CI minutes off the
/// heaviest crate. Test binaries would stop being compiled or run, and a break in them would
/// reach `main` silently — the exact failure this job was added to end.
#[test]
fn ci_runs_the_whole_workspace_test_suite() {
    let cmd = test_command(&workflow_text());

    assert!(
        cmd.starts_with("cargo nextest run "),
        "job `{TEST_JOB}` must invoke nextest directly, so its exit status gates the job: `{cmd}`"
    );

    // Chaining lets the suite fail while the step still succeeds.
    for sep in [";", "&&", "||", "|", "\n"] {
        assert!(
            !cmd.contains(sep),
            "job `{TEST_JOB}` must not chain anything onto the suite — `{sep}` can swallow a \
             failure: `{cmd}`"
        );
    }

    // An allow-list also rejects nextest filters (-E, partitions, positional names), package
    // selectors and future narrowing flags instead of trusting an incomplete deny-list.
    assert_eq!(
        cmd,
        "cargo nextest run --workspace --profile ci --no-fail-fast --target x86_64-pc-windows-msvc",
        "job `{TEST_JOB}` must run the whole workspace with no filters or chained commands"
    );
}

/// Breakage guarded: nextest skips doc-tests, so dropping or narrowing the separate pass would
/// silently stop checking public examples. Skipping it after a failing suite loses no-fail-fast.
#[test]
fn ci_runs_workspace_doc_tests_even_after_a_test_failure() {
    let text = workflow_text();
    let body = job_body(&text, TEST_JOB).expect("workspace test job");
    assert_eq!(
        run_command(&body, "cargo test").as_deref(),
        Some("cargo test --doc --workspace --no-fail-fast --target x86_64-pc-windows-msvc"),
        "nextest must be supplemented by an unfiltered workspace doc-test pass"
    );
    let doc_step = body
        .split(|line| line.trim_start().starts_with("- "))
        .find(|step| {
            step.iter()
                .any(|line| line.contains("run: cargo test --doc"))
        })
        .expect("doc-test step");
    assert!(
        doc_step
            .iter()
            .any(|line| line.trim() == "if: ${{ !cancelled() }}"),
        "doc-tests must run even if nextest failed, unless the job was cancelled"
    );
}

/// Breakage guarded: dropping the diagnostics pass from the `tests` job. The strategy-schema tests
/// compile only with that feature; while no job enabled it, their build broke and nobody saw it.
#[test]
fn ci_runs_the_tests_behind_the_sdk_diagnostics_feature() {
    let text = workflow_text();
    let body = job_body(&text, TEST_JOB).expect("workspace test job");
    let step = body
        .split(|line| line.trim_start().starts_with("- "))
        .find(|step| {
            step.iter()
                .any(|line| line.contains("--features moonproto-diagnostics"))
        })
        .expect("a step that enables moonproto-diagnostics");
    assert_eq!(
        run_command(step, "cargo nextest run").as_deref(),
        Some(
            "cargo nextest run -p moon-core --lib --features moonproto-diagnostics --profile ci --no-fail-fast --target x86_64-pc-windows-msvc"
        ),
        "the diagnostics pass must stay unfiltered"
    );
    assert!(
        step.iter()
            .any(|line| line.trim() == "if: ${{ !cancelled() }}"),
        "the diagnostics pass must run even if the default suite failed"
    );
}

/// Breakage guarded: demoting a gate in `.github/workflows/build.yml` — `continue-on-error:
/// true` added to `windows` or `tests` to unblock an unrelated PR (matching what `macos-probe`
/// legitimately carries), or a job-level `if:` that quietly skips one of them on a trigger that
/// matters (`push`, `pull_request`, `workflow_dispatch`) — e.g. narrowing the Windows `.exe`
/// gate's condition to `github.event_name == 'push'` would silently skip the release-binary gate
/// on every PR with nothing reddening. The check would still be reported, and still look like a
/// check, while a red PR merged green.
///
/// The ONE narrowing either job accepts: [`EXPECTED_SCHEDULE_EXCLUSION`], compared after
/// [`normalize_if_condition`] — added because the weekly audit-only cron (`build.yml`'s `on:`
/// header) has no reason to also recompile the whole workspace. Anything else that happens to
/// exclude `schedule` too — but excludes something else alongside it — must still redden; only
/// that exact condition, in any equally-valid YAML spelling, is whitelisted.
#[test]
fn the_gating_jobs_stay_gates_not_probes() {
    let text = workflow_text();
    for job in GATING_JOBS {
        let body =
            job_body(&text, job).unwrap_or_else(|| panic!("build.yml must keep a `{job}:` job"));

        // `continue-on-error: false` is equivalent to omitting the key, so judge the value, not
        // the key's presence.
        for line in &body {
            let Some(value) = line.trim().strip_prefix("continue-on-error:") else {
                continue;
            };
            assert_eq!(
                value.trim(),
                "false",
                "job `{job}` blocks a merge, so a failure must fail the check: `{}`",
                line.trim()
            );
        }

        // A job-level key sits at four spaces; a step-level `if:` is nested deeper and is not
        // this test's business.
        let skipped = body.iter().find(|line| line.starts_with("    if:"));
        if let Some(line) = skipped {
            assert_eq!(
                normalize_if_condition(line),
                EXPECTED_SCHEDULE_EXCLUSION,
                "job `{job}` must run on every trigger that matters (push, pull_request, \
                 workflow_dispatch) — the only accepted narrowing skips the audit-only weekly \
                 schedule, nothing broader: `{}`",
                line.trim()
            );
        }
    }
}

/// An unconditional release build ties up a PR runner for LTO. A dev build on main stops
/// warming the release cache, and uploading from the wrong profile loses the downloadable exe.
#[test]
fn windows_builds_the_dev_exe_only_on_pull_requests() {
    let text = workflow_text();
    let windows = job_body(&text, "windows").expect("Windows exe job");
    let steps = || windows.chunk_by(|_, next| !next.starts_with("      - "));
    let builds: Vec<_> = steps()
        .filter_map(|step| {
            let command = step[0]
                .trim()
                .strip_prefix("- run: ")
                .filter(|command| command.starts_with("cargo build"))
                .map(str::to_owned)
                .or_else(|| run_command(step, "cargo build"))?;
            let condition = step
                .iter()
                .find(|line| line.trim().starts_with("if:"))
                .expect("each Windows build must select its event");
            Some((normalize_if_condition(condition), command))
        })
        .collect();
    assert_eq!(
        builds,
        [
            (
                "github.event_name == 'pull_request'".to_owned(),
                "cargo build -p moon-ui-gpui --bin moonterminal --target x86_64-pc-windows-msvc".to_owned(),
            ),
            (
                "github.event_name != 'pull_request'".to_owned(),
                "cargo build -p moon-ui-gpui --bin moonterminal --release --target x86_64-pc-windows-msvc".to_owned(),
            ),
        ]
    );
    let upload = steps()
        .find(|step| {
            step[0]
                .trim()
                .starts_with("- uses: actions/upload-artifact@")
        })
        .expect("Windows exe upload");
    for required in [
        "name: moonterminal-windows-x86_64",
        "path: target/x86_64-pc-windows-msvc/${{ github.event_name == 'pull_request' && 'debug' || 'release' }}/moonterminal.exe",
    ] {
        assert!(upload.iter().any(|line| line.trim() == required));
    }
}

/// Breakage guarded: dropping `pull_request` from `.github/workflows/build.yml`'s `on:`
/// triggers — narrowing CI to pushes to save minutes on branch churn. Every job, this one
/// included, would keep passing on `main` while pull requests stopped being checked at all,
/// so a broken suite would be discovered only after it had already landed.
#[test]
fn the_workflow_still_runs_on_pull_requests() {
    let text = workflow_text();
    let triggers = text
        .split_once("\non:\n")
        .and_then(|(_, rest)| rest.split_once("\njobs:\n"))
        .map(|(on, _)| on)
        .expect("build.yml must declare `on:` before `jobs:`");

    // Exact, not a prefix: `pull_request_target:` is a different trigger that runs against the
    // base ref, and must not satisfy this.
    assert!(
        triggers.lines().any(|line| line.trim() == "pull_request:"),
        "build.yml must stay triggered by pull_request, or nothing is checked before merge:\n{triggers}"
    );
}

/// Breakage guarded: `.github/workflows/build.yml`'s `audit` job — the third of the three
/// blocking gates CONTRIBUTING.md now promises — gets deleted, demoted with `continue-on-error:
/// true` (matching what `macos-probe` legitimately carries), or narrowed to drop the `sources`
/// (or `advisories`) check from cargo-deny's `command:`. Any of the three lets a supply-chain
/// regression — an advisory published against a pinned version, or a git source nobody approved
/// — merge silently while the job still looks green, or simply stops existing.
#[test]
fn the_audit_job_is_a_gate_that_actually_runs_cargo_deny() {
    let text = workflow_text();
    let body = job_body(&text, AUDIT_JOB).unwrap_or_else(|| {
        panic!("build.yml must keep an `{AUDIT_JOB}:` job — CONTRIBUTING.md promises three blocking gates")
    });

    // `continue-on-error: false` is equivalent to omitting the key, so judge the value, not the
    // key's presence — same convention as `the_gating_jobs_stay_gates_not_probes`.
    for line in &body {
        let Some(value) = line.trim().strip_prefix("continue-on-error:") else {
            continue;
        };
        assert_eq!(
            value.trim(),
            "false",
            "job `{AUDIT_JOB}` runs the supply-chain gate, so a failure must block: `{}`",
            line.trim()
        );
    }

    // A job-level key sits at four spaces, same as `the_gating_jobs_stay_gates_not_probes`.
    // Unlike `GATING_JOBS`, `audit` legitimately has no `if:` at all — the weekly `schedule:`
    // trigger exists FOR this job, so it must run on every trigger, not skip any of them.
    let skipped = body.iter().find(|line| line.starts_with("    if:"));
    assert!(
        skipped.is_none(),
        "job `{AUDIT_JOB}` must run unconditionally — the weekly schedule trigger exists for it: `{}`",
        skipped.map(|l| l.trim()).unwrap_or_default()
    );

    let command_line = body
        .iter()
        .find(|line| line.trim().starts_with("command:"))
        .unwrap_or_else(|| panic!("job `{AUDIT_JOB}` must invoke cargo-deny's `command:` input"));
    let command = command_line
        .trim()
        .strip_prefix("command:")
        .expect("matched by the find() above")
        .trim();

    for check in ["advisories", "sources"] {
        assert!(
            command.split_whitespace().any(|token| token == check),
            "job `{AUDIT_JOB}` must run cargo-deny's `{check}` check — dropping it lets exactly \
             the regression this gate exists for merge unnoticed: `{command}`"
        );
    }
}

/// Breakage guarded: changing `.github/workflows/build.yml`'s `fmt` job `run:` command from
/// `cargo fmt --all -- --check` to `cargo fmt`, or adding a job-level `if:` that skips a
/// trigger, lets a future PR silently stop enforcing the formatting gate while the CI suite
/// stays green.
#[test]
fn the_fmt_job_is_a_gate_that_actually_runs_cargo_fmt() {
    let text = workflow_text();
    let body = job_body(&text, FMT_JOB)
        .unwrap_or_else(|| panic!("build.yml must keep an `{FMT_JOB}:` formatting job"));

    // `continue-on-error: false` is equivalent to omitting the key, so judge the value, not the
    // key's presence — same convention as `the_audit_job_is_a_gate_that_actually_runs_cargo_deny`.
    for line in &body {
        let Some(value) = line.trim().strip_prefix("continue-on-error:") else {
            continue;
        };
        assert_eq!(
            value.trim(),
            "false",
            "job `{FMT_JOB}` runs the formatting gate, so a failure must block: `{}`",
            line.trim()
        );
    }

    // A job-level key sits at four spaces, same as `the_gating_jobs_stay_gates_not_probes`.
    // Unlike `GATING_JOBS`, `fmt` legitimately has no `if:` at all — it compiles nothing and
    // costs seconds, so unlike the compiling jobs it has no reason to skip the weekly
    // `schedule:` trigger (which exists for `audit`), and it must run on every trigger.
    let skipped = body.iter().find(|line| line.starts_with("    if:"));
    assert!(
        skipped.is_none(),
        "job `{FMT_JOB}` must run unconditionally — the weekly schedule trigger exists for it: `{}`",
        skipped.map(|l| l.trim()).unwrap_or_default()
    );

    let command_line = body
        .iter()
        .find(|line| line.trim().starts_with("run:"))
        .unwrap_or_else(|| panic!("job `{FMT_JOB}` must run cargo fmt"));
    let command = command_line
        .trim()
        .strip_prefix("run:")
        .expect("matched by the find() above")
        .trim();
    assert_eq!(
        command, "cargo fmt --all -- --check",
        "job `{FMT_JOB}` must run the documented formatting check, not a command that leaves \
         unformatted code able to merge: `{command}`"
    );
}

/// Breakage guarded: changing `.github/workflows/build.yml`'s `clippy` job command away from
/// `cargo clippy --workspace --all-targets --locked -- -D warnings`, dropping `--locked` or
/// `-D warnings`, or demoting the job with `continue-on-error: true`. A warning would then merge
/// while the check still looked green.
#[test]
fn the_clippy_job_is_a_gate_that_actually_runs_cargo_clippy() {
    let text = workflow_text();
    let body = job_body(&text, CLIPPY_JOB)
        .unwrap_or_else(|| panic!("build.yml must keep a `{CLIPPY_JOB}:` lint job"));

    for line in &body {
        let Some(value) = line.trim().strip_prefix("continue-on-error:") else {
            continue;
        };
        assert_eq!(
            value.trim(),
            "false",
            "job `{CLIPPY_JOB}` runs the lint gate, so a failure must block: `{}`",
            line.trim()
        );
    }

    let skipped = body.iter().find(|line| line.starts_with("    if:"));
    let line = skipped.unwrap_or_else(|| {
        panic!("job `{CLIPPY_JOB}` compiles, so it must skip the audit-only weekly schedule")
    });
    assert_eq!(
        normalize_if_condition(line),
        EXPECTED_SCHEDULE_EXCLUSION,
        "job `{CLIPPY_JOB}` must run on push, pull_request, and workflow_dispatch: `{}`",
        line.trim()
    );

    let command = body
        .iter()
        .filter_map(|line| line.trim().strip_prefix("run:"))
        .map(str::trim)
        .find(|command| command.contains("cargo clippy"))
        .unwrap_or_else(|| panic!("job `{CLIPPY_JOB}` must run cargo clippy"));
    assert_eq!(
        command, "cargo clippy --workspace --all-targets --locked -- -D warnings",
        "job `{CLIPPY_JOB}` must deny warnings on the whole workspace: `{command}`"
    );
    for sep in [";", "&&", "||", "|"] {
        assert!(
            !command.contains(sep),
            "job `{CLIPPY_JOB}` must not chain anything onto clippy — `{sep}` can swallow a \
             failure: `{command}`"
        );
    }
}

/// Breakage guarded: the station's Linux gate quietly narrowing — its test step dropped, clippy
/// allowed to warn, either of them losing `moon-ai` (the AI service the station hosts, whose tests
/// moved out of the station crate), a command chained to swallow a failure, or the target switched
/// away from the static musl build the terminal installs on the user's server. Any of those turns
/// the only Linux compile in CI into a job that passes whatever the station does there. Or the
/// baseline C flags or the smoke on a CPU without AVX dropping out, so a runner image whose
/// compiler defaults past baseline x86-64 reaches a release before anything starts the station
/// without AVX2.
#[test]
fn the_station_job_builds_tests_and_lints_for_linux() {
    let text = workflow_text();
    let body = job_body(&text, STATION_JOB)
        .unwrap_or_else(|| panic!("build.yml must keep a `{STATION_JOB}:` job"));
    // Job-level `env:` (six spaces in): a step's own `env:` would not reach the cargo build.
    assert!(
        body.contains(&format!("      {STATION_BASELINE_CFLAGS}").as_str()),
        "job `{STATION_JOB}` must build the station's C with `{STATION_BASELINE_CFLAGS}` in its \
         job-level env"
    );
    let smoke = format!(
        "run: {STATION_BASELINE_SMOKE} target/x86_64-unknown-linux-musl/debug/moon-station"
    );
    let build = body
        .iter()
        .position(|line| {
            line.trim()
                == "run: cargo build -p moon-station --locked --target x86_64-unknown-linux-musl"
        })
        .unwrap_or_else(|| panic!("job `{STATION_JOB}` must build the station"));
    assert!(
        body.iter()
            .position(|line| line.trim() == smoke)
            .is_some_and(|at| at > build),
        "job `{STATION_JOB}` must `{smoke}` after the build"
    );
    let commands: Vec<&str> = body
        .iter()
        .filter_map(|line| line.trim().strip_prefix("run:"))
        .map(str::trim)
        .filter(|command| command.starts_with("cargo "))
        .collect();
    for expected in [
        "cargo build -p moon-station --locked --target x86_64-unknown-linux-musl",
        "cargo nextest run -p moon-station -p moon-ai --profile ci --locked --target x86_64-unknown-linux-musl",
        "cargo clippy -p moon-station -p moon-ai --all-targets --locked --target x86_64-unknown-linux-musl -- -D warnings",
    ] {
        assert!(
            commands.contains(&expected),
            "job `{STATION_JOB}` must run `{expected}`; it runs {commands:?}"
        );
    }
    for command in &commands {
        for sep in [";", "&&", "||", "|"] {
            assert!(
                !command.contains(sep),
                "job `{STATION_JOB}` must not chain anything onto cargo — `{sep}` can swallow a                  failure: `{command}`"
            );
        }
    }
}

/// Breakage guarded: putting the diagnostic macOS job back into the gating build, or removing its
/// `continue-on-error`, lets a runner cancellation or expected Metal compile failure redden main.
#[test]
fn the_macos_probe_is_diagnostic_and_outside_the_gating_build() {
    assert!(
        job_body(&workflow_text(), MACOS_PROBE_JOB).is_none(),
        "build.yml must not contain the diagnostic macOS probe"
    );
    let probe = macos_probe_workflow_text();
    for trigger in ["push:", "pull_request:", "workflow_dispatch:", "schedule:"] {
        assert!(
            probe.lines().any(|line| line.trim() == trigger),
            "macos-probe.yml must keep build.yml's `{trigger}` trigger"
        );
    }
    let body = job_body(&probe, MACOS_PROBE_JOB).expect("standalone macOS probe job");
    assert!(
        body.iter()
            .any(|line| line.trim() == "continue-on-error: true"),
        "the macOS probe must remain diagnostic"
    );
    assert!(
        body.iter()
            .any(|line| line.trim() == "if: github.event_name != 'schedule'"),
        "the macOS probe must skip the audit-only weekly schedule"
    );
}

/// Breakage guarded: the Linux probe moved into the gating build or stripped of
/// `continue-on-error` — a platform that is not a gate would then redden main — or quietly
/// hollowed out while staying green: built on the runner's own image instead of the bare
/// container (which stops proving the documented package list), the build narrowed to a `check`
/// that links nothing, the smoke run dropped or chained to swallow its exit code, so a binary
/// is uploaded that nothing ever started, or the Linux-only update tests dropped, which no other
/// job runs.
#[test]
fn the_linux_probe_is_diagnostic_builds_in_a_bare_container_and_starts_the_binary() {
    assert!(
        job_body(&workflow_text(), LINUX_PROBE_JOB).is_none()
            && job_body(&workflow_text(), LINUX_TESTS_JOB).is_none()
            && job_body(&workflow_text(), LINUX_SMOKE_JOB).is_none(),
        "build.yml must not contain the diagnostic Linux probe"
    );
    let probe = linux_probe_workflow_text();
    for trigger in ["push:", "pull_request:", "workflow_dispatch:"] {
        assert!(
            probe.lines().any(|line| line.trim() == trigger),
            "linux-probe.yml must keep its `{trigger}` trigger"
        );
    }
    for job in [LINUX_PROBE_JOB, LINUX_TESTS_JOB, LINUX_SMOKE_JOB] {
        let body = job_body(&probe, job)
            .unwrap_or_else(|| panic!("linux-probe.yml must keep a `{job}:` job"));
        assert!(
            body.iter()
                .any(|line| line.trim() == "continue-on-error: true"),
            "job `{job}` must remain diagnostic"
        );
    }

    let build = job_body(&probe, LINUX_PROBE_JOB).expect("Linux probe job");
    assert_eq!(
        container_field(&build, "image").as_deref(),
        Some("ubuntu:22.04"),
        "the Linux probe must build in the bare ubuntu:22.04 container — on the runner's own \
         image the install step no longer proves the documented package list, and a newer base \
         raises the glibc the uploaded binary demands"
    );
    let expected = "run: cargo build -p moon-ui-gpui --bin moonterminal --release --target x86_64-unknown-linux-gnu";
    assert!(
        build.iter().any(|line| line.trim() == expected),
        "the Linux probe must link the release terminal with `{expected}`"
    );
    assert!(
        !build.iter().any(|line| line.contains("cargo test")),
        "the Linux probe job must not run tests: a red one would stop it before the binary is \
         built and uploaded, and the smoke job would have nothing to start"
    );

    let tests = job_body(&probe, LINUX_TESTS_JOB).expect("Linux tests job");
    assert!(
        tests
            .iter()
            .any(|line| line.trim() == "container: ubuntu:22.04"),
        "the Linux tests must run in the same bare container the probe builds in"
    );
    assert_eq!(
        apt_packages_of_step(&tests, "Install the build dependencies"),
        apt_packages_of_step(&build, "Install the build dependencies"),
        "the Linux tests job must install exactly the probe job's build packages — a second \
         list that drifts stops proving the documented one"
    );
    let expected =
        "run: cargo test -p moon-core --lib 'update::' --target x86_64-unknown-linux-gnu";
    assert!(
        tests.iter().any(|line| line.trim() == expected),
        "the Linux tests must run `{expected}` — the self-update's Linux file and process steps \
         compile on Linux only, and no other job would ever execute their tests"
    );
    let expected =
        "run: cargo test -p moon-ui-gpui --bin moonterminal --target x86_64-unknown-linux-gnu";
    assert!(
        tests.iter().any(|line| line.trim() == expected),
        "the Linux tests must run `{expected}` — a single test naming a Windows-only module \
         once kept the terminal crate's whole test target from compiling on Linux, unnoticed"
    );

    let smoke = job_body(&probe, LINUX_SMOKE_JOB).expect("Linux smoke job");
    assert!(
        smoke
            .iter()
            .any(|line| line.trim() == format!("needs: {LINUX_PROBE_JOB}")),
        "the smoke job must start the binary the probe job built"
    );
    assert!(
        smoke
            .iter()
            .any(|line| line.trim() == "container: ${{ matrix.image }}"),
        "the smoke job must run in a bare distribution container, not on the runner's image"
    );
    let expected = "run: bash .github/scripts/linux-gui-smoke.sh dist/moonterminal crates/moon-core/fixtures smoke-out";
    assert!(
        smoke.iter().any(|line| line.trim() == expected),
        "the smoke job must start the terminal with exactly `{expected}` — nothing chained \
         after it that could swallow a failure"
    );
}

/// Package sets of the guide's fenced `apt install` commands, one set per code block.
///
/// Only the command blocks count: a package named in a sentence is not an instruction anyone
/// pastes, so prose must not satisfy the comparison with the workflow.
fn guide_apt_blocks(guide: &str) -> Vec<std::collections::BTreeSet<String>> {
    let mut blocks = Vec::new();
    let mut open: Option<Vec<&str>> = None;
    for line in guide.lines() {
        if !line.trim_start().starts_with("```") {
            if let Some(lines) = open.as_mut() {
                lines.push(line);
            }
            continue;
        }
        let Some(lines) = open.take() else {
            open = Some(Vec::new());
            continue;
        };
        let text = lines.join(" ");
        if text.contains("apt install") {
            blocks.push(
                text.split_whitespace()
                    .filter(|word| {
                        !word.starts_with('-')
                            && !["sudo", "apt", "update", "&&", "install", "\\"].contains(word)
                    })
                    .map(str::to_string)
                    .collect(),
            );
        }
    }
    blocks
}

/// Breakage guarded: the Linux package lists in `docs/MAC_LINUX_BUILD.md` drifting from the ones
/// the probe actually installs, in either direction. The probe's bare containers are the only
/// proof those lists are complete, so a package added to the workflow to get it green and never
/// to the guide leaves the guide exactly as unverified as it was before the probe existed — and a
/// package dropped from the workflow but kept in the guide is a line nothing proves any more.
#[test]
fn the_build_guide_and_the_linux_probe_install_the_same_packages() {
    let probe = linux_probe_workflow_text();
    let blocks = guide_apt_blocks(&mac_linux_build_guide_text());
    for (job, step) in [
        (LINUX_PROBE_JOB, "Install the build dependencies"),
        (
            LINUX_SMOKE_JOB,
            "Install what the terminal needs at run time",
        ),
    ] {
        let body = job_body(&probe, job)
            .unwrap_or_else(|| panic!("linux-probe.yml must keep a `{job}:` job"));
        let installed: std::collections::BTreeSet<String> =
            apt_packages_of_step(&body, step).into_iter().collect();
        assert!(
            installed.len() >= 5,
            "job `{job}` must keep its `{step}` step with an `apt-get install` list; \
             found {installed:?}"
        );
        assert!(
            blocks.contains(&installed),
            "docs/MAC_LINUX_BUILD.md must carry an `apt install` block with exactly the packages \
             job `{job}` installs in `{step}`: {installed:?}; the guide's blocks are {blocks:?}"
        );
    }
}

/// Breakage guarded: broadening the retry listener to another workflow, dropping its attempt cap,
/// or granting unrelated token permissions turns a narrowly scoped infrastructure retry into an
/// automatic re-run of real failures.
#[test]
fn the_macos_retry_listener_is_scoped_and_capped() {
    let retry = macos_probe_retry_workflow_text();
    for required in [
        "workflow_run:",
        "workflows: [\"macOS probe\"]",
        "types: [completed]",
        "actions: write",
        "checks: read",
        "contents: read",
        "github.event.workflow_run.conclusion == 'cancelled'",
        "github.event.workflow_run.conclusion == 'failure'",
        "github.event.workflow_run.run_attempt < 3",
        "GH_TOKEN: ${{ github.token }}",
        "bash .github/scripts/retry-macos-probe.sh \"$RUN_ID\" \"$RUN_ATTEMPT\"",
    ] {
        assert!(
            retry.contains(required),
            "macos-probe-retry.yml must contain `{required}`"
        );
    }
    assert!(
        !retry.contains("pull_request_target"),
        "the retry listener must run only for completed macOS probe workflows"
    );
}

/// Render one list-jobs response, optionally with a steps field, for the retry classifier.
fn macos_job_json(conclusion: &str, steps: Option<&str>) -> String {
    let steps_field = steps
        .map(|steps| format!(r#", "steps": {steps}"#))
        .unwrap_or_default();
    format!(
        r#"{{"jobs":[{{"id":42,"name":"macOS probe (arm64 build, x86_64 check) — diagnostic","conclusion":"{conclusion}"{steps_field}}}]}}"#
    )
}

/// Execute the retry classifier against fixture API responses and assert whether it re-runs.
fn assert_macos_retry(
    purpose: &str,
    event_attempt: &str,
    current_attempt: &str,
    jobs_json: &str,
    annotations_json: &str,
    expect_rerun: bool,
) {
    let root = std::env::temp_dir().join(format!(
        "moonterminal-macos-retry-{purpose}-{}",
        std::process::id()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("remove stale macOS retry fixture");
    }
    std::fs::create_dir_all(root.join(".github/scripts")).expect("create retry script directory");
    std::fs::create_dir_all(root.join("bin")).expect("create retry fixture bin directory");
    std::fs::write(
        root.join(".github/scripts/retry-macos-probe.sh"),
        macos_probe_retry_script_text(),
    )
    .expect("write retry classifier fixture");
    std::fs::write(
        root.join("run.json"),
        format!(r#"{{"status":"completed","run_attempt":{current_attempt}}}"#),
    )
    .expect("write current-run fixture");
    std::fs::write(root.join("jobs.json"), jobs_json).expect("write jobs fixture");
    std::fs::write(root.join("annotations.json"), annotations_json)
        .expect("write annotations fixture");
    std::fs::write(root.join("requests.log"), "").expect("reset retry request log");
    std::fs::write(
        root.join("bin/gh"),
        r#"#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$GH_FIXTURE_DIR/requests.log"
if [[ "${1:-}" == "api" ]]; then
    case "${2:-}" in
        *"/actions/runs/4242") cat "$GH_FIXTURE_DIR/run.json" ;;
        *"/jobs?per_page=100") cat "$GH_FIXTURE_DIR/jobs.json" ;;
        *"/annotations?per_page=100") cat "$GH_FIXTURE_DIR/annotations.json" ;;
        *) echo "[FAIL] unexpected API endpoint: ${2:-}" >&2; exit 1 ;;
    esac
elif [[ "${1:-}" == "run" ]] && [[ "${2:-}" == "rerun" ]]; then
    exit 0
else
    echo "[FAIL] unexpected gh invocation: $*" >&2
    exit 1
fi
"#,
    )
    .expect("write fake gh for retry fixture");
    make_fixture_executable(&root.join("bin/gh"));

    let mut paths = vec![root.join("bin")];
    if let Some(current) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current));
    }
    let fixture_path: OsString = std::env::join_paths(paths).expect("join retry fixture PATH");
    let output = Command::new(release_script_bash())
        .arg(".github/scripts/retry-macos-probe.sh")
        .args(["4242", event_attempt])
        .current_dir(&root)
        .env("PATH", fixture_path)
        .env("GH_FIXTURE_DIR", &root)
        .env("GITHUB_REPOSITORY", "Moonbot-Tech/MoonTerminal")
        .env("GH_TOKEN", "fixture-token")
        .output()
        .expect("run macOS retry classifier fixture");
    assert!(
        output.status.success(),
        "retry fixture {purpose} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let requests =
        std::fs::read_to_string(root.join("requests.log")).expect("read retry fixture requests");
    assert_eq!(
        requests.contains("run rerun 4242 --failed"),
        expect_rerun,
        "retry fixture {purpose} made unexpected requests: {requests}"
    );
    std::fs::remove_dir_all(root).expect("remove macOS retry fixture");
}

/// Breakage guarded: treating a compile failure or deliberate supersession as runner starvation
/// re-runs jobs the automation cannot fix and can cancel a newer probe. Empty steps are accepted
/// only without a different failure annotation; the explicit acquisition message is the fallback.
#[test]
fn the_macos_retry_reruns_only_when_no_step_ran() {
    if !script_fixtures_can_run() {
        return;
    }
    assert_macos_retry(
        "empty-steps",
        "1",
        "1",
        &macos_job_json("cancelled", Some("[]")),
        "[]",
        true,
    );
    assert_macos_retry(
        "compile-failure",
        "2",
        "2",
        &macos_job_json(
            "failure",
            Some(r#"[{"name":"Probe-compile chartdx Metal backend"}]"#),
        ),
        "[]",
        false,
    );
    assert_macos_retry(
        "superseded",
        "1",
        "1",
        &macos_job_json("cancelled", Some("[]")),
        r#"[{"annotation_level":"failure","message":"Canceling since a higher priority waiting request for macOS-probe-refs/heads/main-push exists"}]"#,
        false,
    );
    assert_macos_retry(
        "acquisition-annotation",
        "1",
        "1",
        &macos_job_json("failure", None),
        r#"[{"annotation_level":"failure","message":"The job was not acquired by Runner of type hosted even after multiple attempts"}]"#,
        true,
    );
    assert_macos_retry(
        "unrelated-annotation",
        "1",
        "1",
        &macos_job_json("failure", None),
        r#"[{"annotation_level":"notice","message":"Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times."}]"#,
        false,
    );
    assert_macos_retry(
        "successful-job",
        "1",
        "1",
        &macos_job_json("success", Some("[]")),
        "[]",
        false,
    );
}

/// Breakage guarded: dropping the numeric attempt check creates an unbounded retry loop, while
/// accepting a historical listener event lets an old empty-steps attempt authorize a later retry.
#[test]
fn the_macos_retry_stops_after_two_extra_attempts() {
    if !script_fixtures_can_run() {
        return;
    }
    assert_macos_retry(
        "retry-cap",
        "3",
        "3",
        &macos_job_json("cancelled", Some("[]")),
        "[]",
        false,
    );
    assert_macos_retry(
        "stale-listener",
        "1",
        "3",
        &macos_job_json("cancelled", Some("[]")),
        "[]",
        false,
    );
}

/// Breakage guarded: a well-meaning reorder in the lockfile contract (verify -> refresh MoonUI ->
/// assert nothing else moved), in any compiling job of `build.yml`, the standalone macOS and
/// Linux probes or a terminal job of `release.yml`. `cargo fetch --locked` only proves the committed lock agrees with the manifests
/// when it runs BEFORE anything can rewrite the lock; run after `cargo update`, it only proves the
/// lock agrees with itself. `assert-only-moonui-moved.sh` only has a refreshed lock to inspect once
/// `cargo update` has actually run — moved ahead of it, or deleted outright, a MoonUI refresh that
/// drags an unaudited third-party version along goes unnoticed while the job stays green. Dropping
/// the refresh from a release job ships the lock's stale MoonUI pin, which the terminal was never
/// tested against (v0.65.5 failed to compile exactly that way).
#[test]
fn the_lockfile_contracts_three_steps_run_in_order_in_every_compiling_job() {
    for (file, text, job) in lockfile_contract_jobs() {
        let body =
            job_body(&text, job).unwrap_or_else(|| panic!("{file} must keep a `{job}:` job"));

        let fetch_idx = body
            .iter()
            .position(|line| {
                line.trim_start().starts_with("run:") && line.contains("cargo fetch --locked")
            })
            .unwrap_or_else(|| {
                panic!("job `{job}` must verify the committed lockfile with `cargo fetch --locked`")
            });
        let update_idx = body
            .iter()
            .position(|line| line.trim_start().starts_with("run:") && line.contains("cargo update"))
            .unwrap_or_else(|| {
                panic!("job `{job}` must refresh MoonUI with a `cargo update` step")
            });
        let assert_idx = body
            .iter()
            .position(|line| {
                line.trim_start().starts_with("run:")
                    && line.contains("assert-only-moonui-moved.sh")
            })
            .unwrap_or_else(|| {
                panic!(
                    "job `{job}` must run `.github/scripts/assert-only-moonui-moved.sh` — without \
                     it, a MoonUI refresh that drags an unaudited third-party version along goes \
                     unnoticed"
                )
            });

        assert!(
            fetch_idx < update_idx,
            "job `{job}` must run `cargo fetch --locked` BEFORE `cargo update` — afterwards \
             `--locked` only proves the lock agrees with itself, not with the manifests"
        );
        assert!(
            update_idx < assert_idx,
            "job `{job}` must run `assert-only-moonui-moved.sh` AFTER `cargo update` — it \
             inspects the refresh's result, so run any earlier it has nothing yet to compare"
        );
        let compiles = |line: &&str| {
            line.trim_start().starts_with("run:")
                && [
                    "cargo build",
                    "cargo test",
                    "cargo nextest",
                    "cargo clippy",
                    "cargo check",
                ]
                .iter()
                .any(|cmd| line.contains(cmd))
        };
        assert!(
            !body[..assert_idx].iter().any(compiles),
            "{file} job `{job}` must not compile before `assert-only-moonui-moved.sh` — a build \
             ahead of the refresh compiles the lock's stale MoonUI pin"
        );
    }
}

/// Breakage guarded: a release whose terminal jobs each refresh MoonUI to "master" on their own.
/// A MoonUI push landing mid-run then ships the .exe and the .dmg against different MoonUI
/// revisions, and re-running one job later picks yet another. `validate` must resolve master once
/// and every terminal job must refresh to exactly that revision.
#[test]
fn a_release_builds_every_terminal_job_against_one_moonui_revision() {
    let text = release_workflow_text();
    let validate = job_body(&text, "validate").expect("release.yml must keep the `validate` job");
    assert!(
        validate
            .iter()
            .any(|line| line.trim() == "moonui: ${{ steps.moonui.outputs.rev }}"),
        "release.yml:validate must output the MoonUI revision as `moonui`"
    );
    assert!(
        validate.iter().any(|line| line
            .contains("git ls-remote https://github.com/Moonbot-Tech/MoonUI refs/heads/master")),
        "release.yml:validate must read MoonUI master once, with `git ls-remote`"
    );
    for job in RELEASE_TERMINAL_JOBS {
        let body =
            job_body(&text, job).unwrap_or_else(|| panic!("release.yml must keep a `{job}:` job"));
        let refresh = body
            .iter()
            .find(|line| line.trim_start().starts_with("run:") && line.contains("cargo update"))
            .unwrap_or_else(|| panic!("release.yml job `{job}` must refresh MoonUI"));
        assert!(
            refresh.contains("--precise ${{ needs.validate.outputs.moonui }}"),
            "release.yml job `{job}` must refresh MoonUI to the revision `validate` resolved: \
             `{}`",
            refresh.trim()
        );
    }
}

/// The three, and only three, crates the CI refresh is allowed to name — matching
/// `build.yml`'s own header ("refreshes the three Moonbot-owned MoonUI crates, and only those").
const MOONUI_REFRESH_CRATES: [&str; 3] = ["moon-gpui", "moon-gpui-platform", "moon-ui"];

/// The `-p <name>` package arguments a `cargo update ...` command line names, in the order they
/// appear. Anchored on the token immediately following each `-p`, so an unrelated flag elsewhere
/// on the line cannot be mistaken for a package name.
fn dash_p_packages(command: &str) -> Vec<&str> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    tokens
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1])
        .collect()
}

/// Breakage guarded: a compiling job's MoonUI refresh drifts from EXACTLY `moon-gpui`,
/// `moon-gpui-platform` and `moon-ui` — a bare `cargo update` (moving every third-party version
/// the committed lock exists to freeze), a `-p moonproto` grown onto it (letting MoonProto move
/// on every CI run instead of by a deliberate, reviewed `cargo update -p moonproto` commit), or
/// one of the three swapped for something else entirely (e.g. `-p serde`, which would leave
/// MoonUI itself never refreshed while still looking like the documented step ran).
#[test]
fn the_moonui_refresh_stays_scoped_and_never_touches_moonproto() {
    let mut expected = MOONUI_REFRESH_CRATES.to_vec();
    expected.sort_unstable();

    for (file, text, job) in lockfile_contract_jobs() {
        let body =
            job_body(&text, job).unwrap_or_else(|| panic!("{file} must keep a `{job}:` job"));

        let update_lines: Vec<&str> = body
            .iter()
            .filter(|line| line.trim_start().starts_with("run:") && line.contains("cargo update"))
            .copied()
            .collect();

        assert!(
            !update_lines.is_empty(),
            "job `{job}` must refresh MoonUI with a `cargo update` step"
        );

        for line in update_lines {
            let mut named = dash_p_packages(line);
            named.sort_unstable();
            assert_eq!(
                named,
                expected,
                "job `{job}` must refresh exactly the three MoonUI crates \
                 (moon-gpui, moon-gpui-platform, moon-ui) and nothing else — a bare `cargo \
                 update`, a dropped crate, an added one, or `-p moonproto` all defeat the \
                 lockfile freeze: `{}`",
                line.trim()
            );
        }
    }
}

/// Breakage guarded: manual release dispatch checks out the default branch while publishing under
/// the requested tag, or a bare numeric/prerelease tag bypasses release validation. Either change
/// can put bytes from the wrong commit behind a version the updater trusts.
#[test]
fn releases_build_the_exact_canonical_tag() {
    let text = release_workflow_text();
    let validator = release_validator_text();
    let triggers = text
        .split_once("\non:\n")
        .and_then(|(_, rest)| rest.split_once("\npermissions:\n"))
        .map(|(triggers, _)| triggers)
        .expect("release.yml must declare triggers before permissions");

    assert!(
        triggers.contains("tags: [\"v*\"]") && !triggers.contains("[0-9]*"),
        "release.yml must trigger only on v-prefixed tags"
    );
    assert!(
        text.contains("validate-release-tag.sh \"$RELEASE_TAG\"")
            && validator.contains(
                "if [[ ! \"$release_tag\" =~ ^v(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$ ]]"
            )
            && validator.contains("echo \"[FAIL] release tag must use canonical form"),
        "release.yml must reject non-canonical and prerelease tag forms"
    );
    // Over every job the file declares, rather than a count: the building side is split by
    // architecture, and a job added later must satisfy this rule instead of breaking the number
    // that expressed it.
    let jobs = job_names(&text);
    assert!(
        jobs.contains(&"validate") && jobs.len() >= 4,
        "release.yml must keep a validate job and the jobs it gates, found {jobs:?}"
    );
    for job in jobs {
        let body =
            job_body(&text, job).unwrap_or_else(|| panic!("release.yml must keep the `{job}` job"));
        let refs: Vec<&str> = body
            .iter()
            .map(|line| line.trim())
            .filter(|line| line.starts_with("ref:"))
            .collect();
        // Counted apart from the `ref:` lines: a bare `uses: actions/checkout` carries no `with:`
        // block at all, so it would leave `refs` looking right while checking out `github.ref`.
        let checkouts = body
            .iter()
            .filter(|line| line.trim().starts_with("- uses: actions/checkout"))
            .count();
        assert_eq!(
            checkouts, 1,
            "job `{job}` must check out exactly once: none leaves it building the default ref, two make the second win"
        );
        // `validate` RESOLVES the tag, so it is the only job allowed to check out by name.
        let want_ref = if job == "validate" {
            "ref: ${{ inputs.tag || github.ref_name }}"
        } else {
            "ref: ${{ needs.validate.outputs.commit }}"
        };
        assert!(
            refs == [want_ref],
            "job `{job}` must check out `{want_ref}`, found {refs:?}: a floating ref builds something other than what validation approved"
        );
        assert!(
            body.iter().any(|line| line.trim() == "fetch-depth: 0"),
            "job `{job}` needs full tag history: validation walks tags and `origin/main`, and publishing re-resolves the tag"
        );
    }
    assert!(
        text.contains("group: release-${{ inputs.tag || github.ref_name }}")
            && text.contains("cancel-in-progress: false"),
        "release runs for the same canonical tag must not overlap"
    );
    let macos = job_body(&text, "macos-slice").expect("release.yml must keep the macOS job");
    assert!(
        macos
            .iter()
            .any(|line| line.trim() == "RELEASE_TAG: ${{ needs.validate.outputs.tag }}")
            && macos
                .iter()
                .any(|line| line.contains("make-dmg.sh \"$RELEASE_TAG\"")),
        "the .dmg must be stamped with the validated tag, not GITHUB_REF_NAME — on \
         workflow_dispatch that is the branch name"
    );
    assert!(
        validator.contains("git show-ref --verify --quiet \"$tag_ref\"")
            && validator.contains("git rev-list -n 1 \"$tag_ref\"")
            && validator.contains("git merge-base --is-ancestor \"$head_commit\" origin/main")
            && validator.contains("release tag aliases an existing stable version")
            && validator.contains("normalized_tag=\"${existing_tag}.0\"")
            && validator.contains("if [[ \"$release_tag\" != \"$latest_tag\" ]]")
            && validator.contains("echo \"[FAIL] only the greatest canonical stable tag"),
        "release validation must bind a real tag to HEAD on main and reject historical versions"
    );
}

fn make_dmg_text() -> String {
    std::fs::read_to_string(
        release_workflow_path()
            .parent()
            .expect("release workflow has a parent")
            .parent()
            .expect("workflows directory has a parent")
            .join("scripts/make-dmg.sh"),
    )
    .expect("read make-dmg.sh")
}

/// The deployment floor lives in two files: the compiler flag in the slice job and the
/// `LSMinimumSystemVersion` the packaging script stamps into Info.plist. Raised on one side only,
/// the .dmg claims a floor it was not built for — it installs on that macOS and dies on launch,
/// which no build gate can see.
#[test]
fn the_macos_deployment_floor_matches_the_bundle_it_ships() {
    let text = release_workflow_text();
    let slice = job_body(&text, "macos-slice").expect("release.yml must keep the slice job");
    let floor = slice
        .iter()
        .map(|line| line.trim())
        .find_map(|line| line.strip_prefix("MACOSX_DEPLOYMENT_TARGET:"))
        // Either quoting style, since YAML treats them the same and a reformat must not redden
        // a gate about macOS versions.
        .map(|value| value.trim().trim_matches(['"', '\'']).to_string())
        .expect("the slice job must pin MACOSX_DEPLOYMENT_TARGET");

    assert!(
        make_dmg_text().contains(&format!(
            "<key>LSMinimumSystemVersion</key><string>{floor}</string>"
        )),
        "make-dmg.sh must stamp the bundle with the floor the arm64 binary was compiled against ({floor})"
    );
}

/// A separate packaging job queues for another Mac. Keep the arm64 binary outside the build
/// tree so freeing disk for hdiutil and retrying packaging cannot destroy the only copy.
#[test]
fn one_macos_runner_builds_and_packages_the_arm64_release() {
    let text = release_workflow_text();
    let script = shell_code(&make_dmg_text());
    let slice = job_body(&text, "macos-slice").expect("release.yml must keep the slice job");
    let publish = job_body(&text, "publish").expect("release must publish the dmg");
    let has = |body: &[&str], want: &str| body.iter().any(|line| line.trim() == want);
    let mac_jobs: Vec<_> = job_names(&text)
        .into_iter()
        .filter(|job| {
            job_body(&text, job)
                .expect("release job")
                .iter()
                .any(|line| line.trim().starts_with("runs-on:") && line.contains("macos-"))
        })
        .collect();
    assert_eq!(mac_jobs, ["macos-slice"]);
    assert!(
        !has(&slice, "matrix:") && !slice.iter().any(|line| line.contains("x86_64")),
        "the release must not build an Intel macOS slice"
    );
    assert!(
        script.contains("stage/moonterminal-arm64")
            && !script.contains("stage/moonterminal-x86_64")
            && !script.contains("lipo -create"),
        "make-dmg.sh must package the staged arm64 binary directly, without an Intel slice or lipo join"
    );
    assert!(
        !script.contains("rm -rf stage"),
        "make-dmg.sh must preserve the staged binary for another attempt"
    );
    let mut steps = slice.iter().map(|line| line.trim());
    for required in [
        "run: cargo build -p moon-ui-gpui --bin moonterminal --release --locked --target aarch64-apple-darwin",
        "mv target/aarch64-apple-darwin/release/moonterminal stage/moonterminal-arm64",
        "rm -rf target",
        "for attempt in 1 2 3; do",
        "if bash .github/scripts/make-dmg.sh \"$RELEASE_TAG\"; then",
        "exit 0",
        "done",
        "exit 1",
        "name: macos",
        "path: dist/MoonTerminal.dmg",
    ] {
        assert!(
            steps.any(|line| line == required),
            "missing or out of order: {required}"
        );
    }
    assert!(
        has(&publish, "name: macos")
            && has(&publish, "path: dist/macos")
            && has(&publish, "dist/macos/MoonTerminal.dmg"),
        "publish must download the macos artifact and ship its dmg"
    );
}

/// Replacing semantic mixed-version selection with string-only validation would either reject
/// patch releases or allow `v0.21.0` to alias the historical `v0.21` release.
#[test]
fn release_validator_orders_patch_tags_and_rejects_legacy_aliases() {
    let root = std::env::temp_dir().join(format!(
        "moonterminal-release-policy-{}",
        std::process::id()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("remove stale release-policy fixture");
    }
    std::fs::create_dir(&root).expect("create release-policy fixture");
    std::fs::copy(
        release_workflow_path()
            .parent()
            .expect("release workflow has a parent")
            .parent()
            .expect("workflows directory has a parent")
            .join("scripts/validate-release-tag.sh"),
        root.join("validate-release-tag.sh"),
    )
    .expect("copy release validator into fixture");
    run_git(&root, &["init", "-b", "main"]);
    run_git(&root, &["config", "user.name", "MoonTerminal Test"]);
    run_git(
        &root,
        &["config", "user.email", "moonterminal@example.invalid"],
    );

    commit_fixture(&root, "legacy");
    run_git(&root, &["tag", "v0.21"]);
    run_git(&root, &["tag", "v0.21.0"]);
    commit_fixture(&root, "minor");
    run_git(&root, &["tag", "v0.24.0"]);
    run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let minor = run_release_validator(&root, "v0.24.0");
    assert!(
        minor.status.success(),
        "minor release rejected: status={} stdout={} stderr={}",
        minor.status,
        String::from_utf8_lossy(&minor.stdout),
        String::from_utf8_lossy(&minor.stderr)
    );

    commit_fixture(&root, "patch");
    run_git(&root, &["tag", "v0.24.1"]);
    run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let patch = run_release_validator(&root, "v0.24.1");
    assert!(
        patch.status.success(),
        "patch release rejected: status={} stdout={} stderr={}",
        patch.status,
        String::from_utf8_lossy(&patch.stdout),
        String::from_utf8_lossy(&patch.stderr)
    );
    assert!(!run_release_validator(&root, "v0.24").status.success());
    assert!(
        !run_release_validator(&root, "v18446744073709551616.0.0")
            .status
            .success()
    );

    commit_fixture(&root, "patch-nine");
    run_git(&root, &["tag", "v0.24.9"]);
    commit_fixture(&root, "patch-ten");
    run_git(&root, &["tag", "v0.24.10"]);
    run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let patch_ten = run_release_validator(&root, "v0.24.10");
    assert!(
        patch_ten.status.success(),
        "multi-digit patch release rejected: status={} stdout={} stderr={}",
        patch_ten.status,
        String::from_utf8_lossy(&patch_ten.stdout),
        String::from_utf8_lossy(&patch_ten.stderr)
    );
    run_git(&root, &["checkout", "--detach", "v0.24.9"]);
    let patch_nine = run_release_validator(&root, "v0.24.9");
    assert!(!patch_nine.status.success());
    assert!(
        String::from_utf8_lossy(&patch_nine.stderr)
            .contains("only the greatest canonical stable tag")
    );

    run_git(&root, &["checkout", "--detach", "v0.21.0"]);
    let alias = run_release_validator(&root, "v0.21.0");
    assert!(!alias.status.success());
    assert!(
        String::from_utf8_lossy(&alias.stderr)
            .contains("release tag aliases an existing stable version")
    );
    std::fs::remove_dir_all(root).expect("remove release-policy fixture");
}

/// Run Git inside the isolated release-policy fixture and require success.
fn run_git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .expect("run Git for release-policy fixture");
    assert!(
        output.status.success(),
        "Git fixture command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Add one fixture commit so release tags can express strict semantic ordering.
fn commit_fixture(root: &Path, label: &str) {
    std::fs::write(root.join("release.txt"), label).expect("write release-policy fixture");
    run_git(root, &["add", "release.txt"]);
    run_git(root, &["commit", "-m", label]);
}

/// Execute the repository's release validator against one isolated fixture tag.
fn run_release_validator(root: &Path, tag: &str) -> Output {
    assert!(
        tag.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.'),
        "release-policy fixture tag must be shell-safe"
    );
    Command::new(release_script_bash())
        .arg("validate-release-tag.sh")
        .arg(tag)
        .env("GITHUB_OUTPUT", "github-output.txt")
        .current_dir(root)
        .output()
        .expect("run release validator fixture")
}

/// Resolve Git for Windows' Bash instead of the higher-priority WSL compatibility launcher.
#[cfg(windows)]
fn release_script_bash() -> PathBuf {
    static BASH: OnceLock<PathBuf> = OnceLock::new();
    BASH.get_or_init(|| {
        let output = Command::new("where.exe")
            .arg("git.exe")
            .output()
            .expect("locate Git for Windows");
        assert!(
            output.status.success(),
            "Git for Windows lookup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("Git path must be UTF-8");
        let bash = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .flat_map(|git| Path::new(git).ancestors().skip(1).take(4))
            .map(|root| root.join("bin/bash.exe"))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("Git for Windows Bash is missing below: {stdout}"));
        bash
    })
    .clone()
}

/// Resolve the ordinary Bash executable for release scripts on non-Windows CI hosts.
#[cfg(not(windows))]
fn release_script_bash() -> PathBuf {
    PathBuf::from("bash")
}

/// Report whether script fixtures can run here, asking the same shell they run under.
///
/// They parse GitHub's JSON with `jq`, which neither macOS nor a stock Windows box installs. A
/// developer without it gets an announced skip instead of a red suite; CI never does, because
/// every hosted runner ships `jq` — a missing tool there is a broken image, not a local gap.
fn script_fixtures_can_run() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| {
        let present = Command::new(release_script_bash())
            .arg("-c")
            .arg("command -v jq >/dev/null")
            .output()
            .is_ok_and(|probe| probe.status.success());
        assert!(
            present || std::env::var_os("CI").is_none(),
            "CI must provide jq to the tests that execute script fixtures"
        );
        if !present {
            // Written straight to the handle: libtest captures the `eprintln!` macro and swallows
            // it for a passing test, which would report a green suite with no hint that fixtures
            // did nothing at all.
            let notice = b"[skip] jq is not installed, so script fixtures were not executed\n";
            let _ = std::io::stderr().write_all(notice);
        }
        present
    })
}

/// Breakage guarded: a draft-only release is looked up through the published-tag endpoint, or the
/// publisher mutates a tag instead of the exact verified release id. The release would either stay
/// permanently hidden after a 404 or publish different metadata than the updater was meant to trust.
#[test]
fn releases_verify_the_published_windows_digest() {
    let text = release_workflow_text();
    let publish = job_body(&text, "publish").expect("release.yml must keep the publish job");
    let upload = publish
        .iter()
        .position(|line| line.contains("softprops/action-gh-release"))
        .expect("publish must upload a draft release");
    let verify = publish
        .iter()
        .position(|line| line.contains("verify-release-assets.sh"))
        .expect("publish must verify the uploaded release");
    let finalize = publish
        .iter()
        .position(|line| line.contains("publish-verified-release.sh"))
        .expect("publish must finalize the verified draft");
    assert!(
        upload < verify && verify < finalize,
        "digest verification must happen between draft upload and publication"
    );
    assert!(
        publish[upload..verify]
            .iter()
            .any(|line| line.trim() == "draft: true")
            && publish[upload..verify]
                .iter()
                .any(|line| line.trim() == "make_latest: false"),
        "the uploaded release must remain a non-latest draft until verification"
    );

    let verifier = shell_code(&release_verifier_text());
    assert!(
        verifier.contains(
            "if [[ ! \"$release_tag\" =~ ^v(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$ ]]"
        ),
        "release asset verification must accept only the three-component publication contract"
    );
    for required in [
        "max_release_pages=10",
        "/releases?per_page=${releases_per_page}&page=${page}",
        "select(.tag_name == $tag)",
        "release list must contain exactly one release tagged $release_tag",
        "release_by_id",
        "release_json=\"$(release_by_id \"$listed_release_id\")\"",
        "'[\"MoonBotAI.exe\",\"MoonTerminal-linux-x86_64\",\"MoonTerminal.dmg\",\"MoonTerminal.exe\",\"moon-station-aarch64\",\"moon-station-x86_64\"]'",
        "STATION_ASSET_DIR",
        "LINUX_ASSET_PATH",
        "require_asset_matches \"$release_json\" \"$asset_name\"",
        "require_asset_matches \"$release_json\" \"$station_asset\"",
        "require_asset_matches \"$release_json\" \"$linux_asset\"",
        "remote_digest=",
        "local_digest=",
        "remote_digest_lower=\"$(printf '%s' \"$remote_digest\" | tr '[:upper:]' '[:lower:]')\"",
        "[[ \"$remote_digest_lower\" == \"$local_digest\" ]]",
        "remote_size=",
        "local_size=",
        "[[ \"$remote_size\" == \"$local_size\" ]]",
        "MoonTerminal.exe",
    ] {
        assert!(
            verifier.contains(required),
            "release verifier must check `{required}`"
        );
    }
    assert!(
        !verifier.contains("--argjson current") && !verifier.contains("--argjson found"),
        "release pages and accumulated matches must never be passed through process arguments"
    );

    let publisher = shell_code(&release_publisher_text());
    let preflight = publisher
        .find("/immutable-releases\" --silent")
        .expect("publisher must preflight immutable releases");
    assert!(
        publisher.contains("gh api \"${repository_api}/releases/${release_id}\""),
        "publication must PATCH the exact verified numeric release id"
    );
    let publish_draft = publisher
        .find("--method PATCH")
        .expect("publisher must patch the verified release id");
    let post_publish = publisher
        .find("published \"$release_id\"")
        .expect("publisher must verify the same public immutable release id");
    assert!(
        preflight < publish_draft && publish_draft < post_publish,
        "immutable-release preflight must run before publication and confirmation after it"
    );
    assert!(
        publisher.matches("require_remote_tag_commit \"").count() == 3,
        "publisher must check the remote tag at all three publication boundaries"
    );
    let verified_draft = publisher
        .find("release_id=\"$(bash .github/scripts/verify-release-assets.sh")
        .expect("publisher must capture the verified draft id");
    let pre_publish_tag = publisher
        .find("require_remote_tag_commit \"remote release tag moved before publication\"")
        .expect("publisher must recheck the remote tag before publication");
    assert!(
        verified_draft < pre_publish_tag && pre_publish_tag < publish_draft,
        "publisher must recheck the remote tag between draft verification and numeric-id PATCH"
    );
    assert!(
        !publisher.contains("gh release edit"),
        "draft publication must never resolve its mutation target by tag"
    );
    assert!(
        text.matches("secrets.RELEASE_ADMIN_TOKEN").count() == 1
            && publish
                .iter()
                .filter(|line| line.contains("secrets.RELEASE_ADMIN_TOKEN"))
                .count()
                == 1
            && text.contains("GH_TOKEN: ${{ secrets.RELEASE_ADMIN_TOKEN }}")
            && publisher.contains("RELEASE_ADMIN_TOKEN is required"),
        "only the publication step may use an explicit token with Administration read permission"
    );
}

/// Breakage guarded: the station stops shipping, or ships under a name its updater never looks for
/// (`moon_core::update::station_asset_name_for_arch`), or one architecture quietly drops out — the
/// release still publishes, and every server either cannot be installed from it or never sees an
/// update. Or a station built without the tags goes out as `dev`, which its updater never offers
/// anything to, or links a shared library the user's server does not have. Or the x86_64 station
/// is built on a moving image (`ubuntu-latest`), without the baseline C flags, or ships without
/// having started on a CPU without AVX — v0.67.1 did all three and died with SIGILL on every
/// server older than Haswell.
#[test]
fn releases_ship_the_station_under_the_names_its_updater_reads() {
    let text = release_workflow_text();
    let station = job_body(&text, "station").expect("release.yml must keep the station job");
    let publish = job_body(&text, "publish").expect("release.yml must keep the publish job");
    let has = |body: &[&str], want: &str| body.iter().any(|line| line.trim() == want);
    let windows =
        job_body(&text, "windows").expect("Windows must also build the Classic companion");
    for step in [
        "run: cargo build -p moon-station --release --locked --target x86_64-pc-windows-msvc",
        "cp target/x86_64-pc-windows-msvc/release/moon-station.exe dist/MoonBotAI.exe",
        "name: station-windows",
        "path: dist/MoonBotAI.exe",
    ] {
        assert!(has(&windows, step), "missing Classic release step `{step}`");
    }
    assert!(has(&publish, "dist/station/MoonBotAI.exe"));

    assert!(
        !station.iter().any(|line| line.contains("ubuntu-latest")),
        "the station job must build on pinned runner images, never `ubuntu-latest`"
    );
    // Job-level `env:` (six spaces in): a step's own `env:` would not reach the cargo build.
    assert!(
        station.contains(&format!("      {STATION_BASELINE_CFLAGS}").as_str()),
        "the station job must build the x86_64 C with `{STATION_BASELINE_CFLAGS}` in its \
         job-level env"
    );
    assert!(
        !station
            .iter()
            .any(|line| line.contains("continue-on-error")),
        "no step of the station job may be allowed to fail: the baseline smoke must block"
    );
    let smoke = format!("run: {STATION_BASELINE_SMOKE} dist/moon-station-x86_64");
    let staged = station
        .iter()
        .position(|line| line.trim() == "- name: Stage the station")
        .expect("the station job must stage the station");
    let smoked = station.iter().position(|line| line.trim() == smoke);
    let uploaded = station
        .iter()
        .position(|line| line.trim() == "- uses: actions/upload-artifact@v7");
    assert!(
        matches!((smoked, uploaded), (Some(s), Some(u)) if staged < s && s < u),
        "the station job must `{smoke}` after staging and before the upload"
    );
    // Its condition is exactly the x86_64 leg: anything else (`if: false`, a wrong arch) skips it.
    assert!(
        smoked.is_some_and(|s| station[s - 1].trim() == "if: matrix.arch == 'x86_64'"),
        "the baseline smoke must run on the x86_64 leg, guarded by exactly \
         `if: matrix.arch == 'x86_64'`"
    );

    for (arch, runner) in [("x86_64", "ubuntu-24.04"), ("aarch64", "ubuntu-24.04-arm")] {
        let asset = moon_core::update::station_asset_name_for_arch(arch)
            .unwrap_or_else(|| panic!("the updater must know a station asset for {arch}"));
        assert_eq!(asset, format!("moon-station-{arch}"));
        assert!(
            has(&station, &format!("- arch: {arch}"))
                && has(&station, &format!("runner: {runner}")),
            "the station job must build {arch} on {runner}"
        );
        assert!(
            has(&publish, &format!("dist/station/{asset}")),
            "the release must publish {asset}"
        );
    }
    for want in [
        "runs-on: ${{ matrix.runner }}",
        "fetch-depth: 0",
        "run: cargo build -p moon-station --release --locked --target ${{ matrix.arch }}-unknown-linux-musl",
        "cp target/${{ matrix.arch }}-unknown-linux-musl/release/moon-station dist/moon-station-${{ matrix.arch }}",
        "file dist/moon-station-${{ matrix.arch }} | grep -Eq 'statically linked|static-pie linked'",
        "name: station-${{ matrix.arch }}",
        "path: dist/moon-station-${{ matrix.arch }}",
    ] {
        assert!(has(&station, want), "the station job must keep `{want}`");
    }
    assert!(
        has(&publish, "pattern: station-*")
            && has(&publish, "merge-multiple: true")
            && has(&publish, "path: dist/station"),
        "the publish job must download every station binary into dist/station"
    );
    assert!(
        has(
            &publish,
            "needs: [validate, windows, macos-slice, station, linux, linux-smoke]"
        ),
        "publication must wait for the packaged terminal and station binaries"
    );
    assert_eq!(
        publish
            .iter()
            .filter(|line| line.trim() == "STATION_ASSET_DIR: dist/station")
            .count(),
        2,
        "both the draft verification and the publisher must check the station digests"
    );
}

/// Breakage guarded: the fat-LTO link of the Linux terminal loses its swap in the release or in
/// the probe, or the two drift apart. The link needs far more than the runner's 16 GB of RAM, and
/// some machines have no swap of their own; with 8 GB added it was OOM-killed again in 10 builds
/// of 48 (2026-12-14..16). The swap must come before the build, the container must be started with
/// the options `swapon` needs and with its RAM capped below the runner's (uncapped, 2 runs of
/// 10 lost the runner agent itself; capped at 13 or 14 GB, 10 of 10 green), and the probe must
/// do all of it exactly as the release does, or a green probe stops predicting a green release.
#[test]
fn the_linux_release_link_and_the_probe_add_the_same_swap_before_the_build() {
    let release = release_workflow_text();
    let probe = linux_probe_workflow_text();
    let swap = "run: bash .github/scripts/add-build-swap.sh 16";
    let options =
        "--cap-add=SYS_ADMIN --security-opt seccomp=unconfined --memory=13g --memory-swap=-1";
    for (workflow, text, job, build) in [
        (
            "release.yml",
            &release,
            "linux",
            "run: cargo build -p moon-ui-gpui --bin moonterminal --release --locked --target x86_64-unknown-linux-gnu",
        ),
        (
            "linux-probe.yml",
            &probe,
            LINUX_PROBE_JOB,
            "run: cargo build -p moon-ui-gpui --bin moonterminal --release --target x86_64-unknown-linux-gnu",
        ),
    ] {
        let body =
            job_body(text, job).unwrap_or_else(|| panic!("{workflow} must keep the `{job}` job"));
        assert_eq!(
            container_field(&body, "options").as_deref(),
            Some(options),
            "{workflow}:{job} must start its container with `{options}` — swapon is denied \
             without the capability, and without the cap the link starves the runner agent"
        );
        let swapped = body.iter().position(|line| line.trim() == swap);
        let built = body.iter().position(|line| line.trim() == build);
        assert!(
            matches!((swapped, built), (Some(s), Some(b)) if s < b),
            "{workflow}:{job} must `{swap}` before `{build}`"
        );
    }
}

/// Breakage guarded: the Linux terminal stops shipping, ships under a name its updater never
/// looks for (`moon_core::update::linux_terminal_asset_name`), is built on the runner's own image
/// (a newer glibc than users have), goes out without the tags and so never asks for an update,
/// is published without its digest being checked, or is published without ever having been
/// started — the one thing nobody does by hand before a release that cannot be replaced.
#[test]
fn releases_ship_the_linux_terminal_built_started_and_verified() {
    let text = release_workflow_text();
    let linux = job_body(&text, "linux").expect("release.yml must keep the linux job");
    let smoke = job_body(&text, "linux-smoke").expect("release.yml must keep the linux-smoke job");
    let publish = job_body(&text, "publish").expect("release.yml must keep the publish job");
    let has = |body: &[&str], want: &str| body.iter().any(|line| line.trim() == want);
    let asset = moon_core::update::linux_terminal_asset_name();

    assert_eq!(
        container_field(&linux, "image").as_deref(),
        Some("ubuntu:22.04"),
        "the release must build the Linux terminal in the bare ubuntu:22.04 container"
    );
    for want in [
        "fetch-depth: 0".to_owned(),
        "run: cargo build -p moon-ui-gpui --bin moonterminal --release --locked --target x86_64-unknown-linux-gnu".to_owned(),
        format!("cp target/x86_64-unknown-linux-gnu/release/moonterminal dist/{asset}"),
        "if grep -q 'not found' ldd.txt; then".to_owned(),
        "name: linux".to_owned(),
        format!("path: dist/{asset}"),
    ] {
        assert!(has(&linux, &want), "the linux job must keep `{want}`");
    }
    assert!(
        !linux.iter().any(|line| line.contains("continue-on-error")),
        "the release's linux job is not a probe: a failed build must stop the release"
    );

    let probe = linux_probe_workflow_text();
    let probe_build = job_body(&probe, LINUX_PROBE_JOB).expect("Linux probe job");
    let probe_smoke = job_body(&probe, LINUX_SMOKE_JOB).expect("Linux smoke job");
    assert_eq!(
        apt_packages_of_step(&linux, "Install the build dependencies"),
        apt_packages_of_step(&probe_build, "Install the build dependencies"),
        "the release must build the Linux terminal with the probe's build packages — the list \
         every pull request proves"
    );
    assert_eq!(
        apt_packages_of_step(&smoke, "Install what the terminal needs at run time"),
        apt_packages_of_step(&probe_smoke, "Install what the terminal needs at run time"),
        "the release must start the Linux terminal on the probe's run-time packages"
    );

    for want in [
        "needs: [validate, linux]".to_owned(),
        "container: ubuntu:24.04".to_owned(),
        format!("run: chmod +x dist/linux/{asset}"),
        format!(
            "run: bash .github/scripts/linux-gui-smoke.sh dist/linux/{asset} crates/moon-core/fixtures smoke-out"
        ),
    ] {
        assert!(has(&smoke, &want), "the linux-smoke job must keep `{want}`");
    }
    assert!(
        !smoke
            .iter()
            .any(|line| line.contains("continue-on-error") || line.contains("SMOKE_BLANK_FRAME")),
        "the release's start-up check must fail on a blank frame and must stop the release"
    );

    assert!(
        has(&publish, "name: linux") && has(&publish, "path: dist/linux"),
        "the publish job must download the Linux terminal into dist/linux"
    );
    assert!(
        has(&publish, &format!("dist/linux/{asset}")),
        "the release must publish {asset}"
    );
    assert_eq!(
        publish
            .iter()
            .filter(|line| line.trim() == format!("LINUX_ASSET_PATH: dist/linux/{asset}"))
            .count(),
        2,
        "both the draft verification and the publisher must check the Linux digest"
    );
}

/// Breakage guarded: the publish job leaves the `release` environment. Publication then stops
/// waiting for a required reviewer, and the admin token has to move back to repository secrets,
/// where a workflow run from any branch can read it.
#[test]
fn publication_waits_in_the_release_environment() {
    let text = release_workflow_text();
    let publish = job_body(&text, "publish").expect("release.yml must keep the publish job");
    assert!(
        publish
            .iter()
            .any(|line| line.trim_end() == "    environment: release"),
        "the publish job must run in the `release` environment that gates publication"
    );
}

/// Breakage guarded: `alena-gate.yml` starts checking out or running the pull request's code, or
/// leaves its environment. It runs on `pull_request_target` holding the App key that signs the
/// `alena-review` mark `main` requires, so code from a pull request executed there could mint its
/// own green mark, and outside the `main`-only environment a side branch could reach the key.
#[test]
fn the_alena_gate_never_runs_pull_request_code() {
    let path = workspace_dir().join(".github/workflows/alena-gate.yml");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let code: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect();
    assert!(
        !code.iter().any(|line| line.contains("actions/checkout")),
        "alena-gate.yml must not check anything out: it decides from the API alone"
    );
    let mark = job_body(&text, "mark").expect("alena-gate.yml must keep the mark job");
    let environment = mark
        .iter()
        .position(|line| line.trim_end() == "    environment:")
        .expect("the mark job must run in an environment");
    assert!(
        mark[environment + 1].trim_end() == "      name: alena-gate",
        "the mark job must take the App key from the `alena-gate` environment"
    );
}

/// Collect every shell script at or below one directory, so moving one into a subdirectory cannot
/// quietly take it out of the portability gate.
fn shell_scripts_below(directory: &Path) -> Vec<PathBuf> {
    let mut pending = vec![directory.to_path_buf()];
    let mut scripts = Vec::new();
    while let Some(current) = pending.pop() {
        let entries = std::fs::read_dir(&current)
            .unwrap_or_else(|err| panic!("read {}: {err}", current.display()));
        for entry in entries {
            let path = entry.expect("read one shell-script entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("sh") {
                scripts.push(path);
            }
        }
    }
    scripts.sort();
    scripts
}

/// Breakage guarded: a repository shell script grows a GNU- or bash-4-only construct. Every hosted
/// runner that executes these scripts is Ubuntu, so CI stays green while `cargo test` fails on each
/// macOS checkout — `/bin/bash` there is 3.2 and the userland is BSD, not coreutils.
#[test]
fn repository_shell_scripts_stay_portable_to_bsd_userlands() {
    // (fragment, why it cannot survive a BSD userland or bash 3.2)
    const BANNED: [(&str, &str); 17] = [
        (",,}", "bash 4 lowercase expansion; pipe through tr instead"),
        ("^^}", "bash 4 uppercase expansion; pipe through tr instead"),
        ("mapfile", "bash 4 builtin; read in a while loop instead"),
        ("readarray", "bash 4 builtin; read in a while loop instead"),
        ("declare -A", "bash 4 associative array"),
        ("typeset -A", "bash 4 associative array"),
        ("local -n", "bash 4 nameref"),
        ("readlink -f", "GNU flag; BSD readlink has no -f"),
        ("sed -r", "GNU flag; POSIX spells it sed -E"),
        ("sed -i ", "GNU form; BSD sed -i demands a backup suffix"),
        ("grep -P", "GNU flag; BSD grep has no PCRE mode"),
        ("stat -c", "GNU flag; BSD stat spells it -f"),
        ("date -d", "GNU flag; BSD date spells it -v or -j"),
        ("base64 -w", "GNU flag; BSD base64 has no -w"),
        ("xargs -r", "GNU flag; BSD xargs skips an empty run anyway"),
        (" -printf", "GNU find action; BSD find has no -printf"),
        ("timeout ", "GNU coreutils command; macOS ships no timeout"),
    ];

    let workspace = workspace_dir();
    for directory in [
        workspace.join(".github/scripts"),
        workspace.join("tools/macos"),
    ] {
        let scripts = shell_scripts_below(&directory);
        assert!(
            !scripts.is_empty(),
            "shell-script discovery found nothing under {}",
            directory.display()
        );
        for path in scripts {
            let name = path
                .strip_prefix(&workspace)
                .unwrap_or(&path)
                .display()
                .to_string();
            let code = shell_code(
                &std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {name}: {err}")),
            );

            for (fragment, reason) in BANNED {
                assert!(
                    !code.contains(fragment),
                    "{name} uses `{fragment}`, which macOS cannot run: {reason}"
                );
            }
            assert!(
                !code.contains("sha256sum")
                    || (code.contains("command -v sha256sum") && code.contains("shasum -a 256")),
                "{name} reaches for sha256sum without probing for it and falling back to the \
                 shasum every macOS ships"
            );
            // A ternary is scanned file-wide rather than on the `awk` line itself: an awk program
            // long enough to hold one is exactly the program spread across continuation lines.
            let holds_awk = code.contains("awk");
            for line in code.lines() {
                let ternary = holds_awk && line.contains(" ? ") && line.contains(" : ");
                assert!(
                    !ternary,
                    "{name} uses an awk ternary, which BSD awk rejects: {}",
                    line.trim()
                );
                // `-E` unanchored on purpose: the flag is as often bundled (`grep -qE`) as it is
                // separate, and an extended regex spells alternation with a bare pipe anyway.
                let gnu_alternation = (line.contains("grep ") || line.contains("sed "))
                    && line.contains("\\|")
                    && !line.contains("-E");
                assert!(
                    !gnu_alternation,
                    "{name} uses GNU basic-regex alternation, which BSD reads as a literal pipe \
                     and silently never matches: {}",
                    line.trim()
                );
            }
        }
    }
}

/// Create an isolated tagged repository, exact release metadata, and a recording fake GitHub CLI.
///
/// `purpose` keeps fixture roots disjoint when Rust runs release-script tests in parallel.
///
/// Returns the fixture root and the tagged commit expected by both draft metadata and publication.
fn create_release_script_fixture(purpose: &str) -> (PathBuf, String) {
    let root = std::env::temp_dir().join(format!(
        "moonterminal-release-{purpose}-{}",
        std::process::id()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("remove stale release-publish fixture");
    }
    std::fs::create_dir_all(root.join(".github/scripts")).expect("create release script directory");
    std::fs::create_dir_all(root.join("bin")).expect("create fixture bin directory");
    std::fs::write(
        root.join(".github/scripts/verify-release-assets.sh"),
        release_verifier_text(),
    )
    .expect("write release verifier into fixture");
    std::fs::write(
        root.join(".github/scripts/publish-verified-release.sh"),
        release_publisher_text(),
    )
    .expect("write release publisher into fixture");
    std::fs::write(root.join("MoonTerminal.exe"), b"abc")
        .expect("write local Windows asset fixture");
    std::fs::write(root.join(LINUX_ASSET.0), LINUX_ASSET.1)
        .expect("write local Linux asset fixture");
    std::fs::create_dir_all(root.join("station")).expect("create station asset directory");
    for (name, bytes) in STATION_ASSETS {
        std::fs::write(root.join("station").join(name), bytes)
            .expect("write local station asset fixture");
    }

    run_git(&root, &["init", "-b", "main"]);
    run_git(&root, &["config", "user.name", "MoonTerminal Test"]);
    run_git(
        &root,
        &["config", "user.email", "moonterminal@example.invalid"],
    );
    commit_fixture(&root, "release-script-fixture");
    run_git(&root, &["tag", "-a", "v0.24.2", "-m", "v0.24.2"]);
    let commit = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&root)
            .output()
            .expect("read fixture commit")
            .stdout,
    )
    .expect("fixture commit must be UTF-8")
    .trim()
    .to_owned();
    run_git(&root, &["init", "--bare", "remote.git"]);
    let remote = root.join("remote.git").to_string_lossy().into_owned();
    run_git(&root, &["remote", "add", "origin", &remote]);
    run_git(&root, &["push", "origin", "main", "--tags"]);

    let unrelated = (0..100)
        .map(|index| format!(r#"{{"id":{},"tag_name":"v0.0.{}"}}"#, 10_000 + index, index))
        .collect::<Vec<_>>()
        .join(",");
    std::fs::write(root.join("page-1.json"), format!("[{unrelated}]"))
        .expect("write full first release page");
    write_draft_fixture(&root, &release_fixture_json(&commit, true, false));
    let published = release_fixture_json(&commit, false, true);
    std::fs::write(root.join("published.json"), published)
        .expect("write published release fixture");
    std::fs::write(root.join("bin/gh"), fake_gh_script()).expect("write fake GitHub CLI");
    make_fixture_executable(&root.join("bin/gh"));
    (root, commit)
}

/// SHA-256 of the three-byte `abc` Windows asset the fixture writes, in GitHub's lowercase hex.
const WINDOWS_ASSET_SHA256: &str =
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// The Linux terminal the fixture writes beside the Windows one: asset name and bytes.
const LINUX_ASSET: (&str, &[u8]) = ("MoonTerminal-linux-x86_64", b"linux terminal");

/// The published `assets` entry of the Linux fixture: the file's own size and digest, or
/// `sha256` in place of its digest.
fn linux_asset_json(sha256: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let (name, bytes) = LINUX_ASSET;
    let digest = match sha256 {
        Some(forced) => forced.to_owned(),
        None => format!("{:x}", Sha256::digest(bytes)),
    };
    format!(
        r#"{{"name":"{name}","size":{},"digest":"sha256:{digest}"}}"#,
        bytes.len()
    )
}

/// The station binaries the fixture writes beside the Windows one, by asset name.
const STATION_ASSETS: [(&str, &[u8]); 3] = [
    ("MoonBotAI.exe", b"Windows Classic companion"),
    ("moon-station-x86_64", b"x86-64 station"),
    ("moon-station-aarch64", b"aarch64 station"),
];

/// The published `assets` entries of the station fixture: each file's own size and digest, or
/// `x86_sha256` in place of the x86-64 one.
fn station_assets_json(x86_sha256: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    STATION_ASSETS
        .iter()
        .map(|(name, bytes)| {
            let digest = match (*name, x86_sha256) {
                ("moon-station-x86_64", Some(forced)) => forced.to_owned(),
                _ => format!("{:x}", Sha256::digest(bytes)),
            };
            format!(
                r#"{{"name":"{name}","size":{},"digest":"sha256:{digest}"}}"#,
                bytes.len()
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Render one independent GitHub release response for the three-byte `abc` Windows fixture.
fn release_fixture_json(commit: &str, draft: bool, immutable: bool) -> String {
    release_fixture_json_with_digest(commit, draft, immutable, WINDOWS_ASSET_SHA256)
}

/// Render the same release response while choosing the published Windows digest.
///
/// GitHub documents the digest as hex without fixing its case, so verification must normalize it
/// rather than compare the bytes it happens to receive.
fn release_fixture_json_with_digest(
    commit: &str,
    draft: bool,
    immutable: bool,
    exe_sha256: &str,
) -> String {
    release_fixture_json_full(commit, draft, immutable, exe_sha256, None)
}

/// The same release response, optionally with the x86-64 station binary's digest replaced.
fn release_fixture_json_full(
    commit: &str,
    draft: bool,
    immutable: bool,
    exe_sha256: &str,
    station_x86_sha256: Option<&str>,
) -> String {
    release_fixture_json_assets(
        commit,
        draft,
        immutable,
        exe_sha256,
        station_x86_sha256,
        Some(&linux_asset_json(None)),
    )
}

/// The same release response with the Linux terminal's `assets` entry chosen by the caller:
/// `None` leaves the Linux terminal out of the release altogether.
fn release_fixture_json_assets(
    commit: &str,
    draft: bool,
    immutable: bool,
    exe_sha256: &str,
    station_x86_sha256: Option<&str>,
    linux: Option<&str>,
) -> String {
    let station = match linux {
        Some(linux) => format!("{linux},{}", station_assets_json(station_x86_sha256)),
        None => station_assets_json(station_x86_sha256),
    };
    format!(
        r#"{{"id":4242,"tag_name":"v0.24.2","target_commitish":"{commit}","draft":{draft},"prerelease":false,"immutable":{immutable},"assets":[{{"name":"MoonTerminal.dmg","size":7,"digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}},{{"name":"MoonTerminal.exe","size":3,"digest":"sha256:{exe_sha256}"}},{station}]}}"#
    )
}

/// Point the fixture's release page and its by-id response at one release body.
///
/// Both files answer for the same release, so every scenario rewrites them together; splitting
/// them is how a fixture starts proving that list discovery and the by-id read disagree.
fn write_draft_fixture(root: &Path, release_json: &str) {
    std::fs::write(root.join("page-2.json"), format!("[{release_json}]"))
        .expect("write the release list page");
    std::fs::write(root.join("draft.json"), release_json).expect("write the release by id");
}

/// Run the verifier against whatever draft the fixture currently answers with, and require one
/// outcome: `Ok(release_id)` on stdout, or `Err(fragment)` in the refusal on stderr.
fn assert_verifier(root: &Path, expected: Result<&str, &str>) {
    let run = run_release_script(
        root,
        ".github/scripts/verify-release-assets.sh",
        &["v0.24.2", "MoonTerminal.exe"],
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let held = match expected {
        Ok(release_id) => run.status.success() && stdout.trim() == release_id,
        Err(refusal) => !run.status.success() && stderr.contains(refusal),
    };
    assert!(
        held,
        "verifier did not {expected:?}: status={} stdout={stdout} stderr={stderr}",
        run.status
    );
}

/// Render a full release-list page whose ASCII representation exceeds one process argument.
fn oversized_release_page_json() -> String {
    let padding = "x".repeat(2_048);
    let releases = (0..100)
        .map(|index| {
            format!(
                r#"{{"id":{},"tag_name":"v0.0.{}","body":"{padding}"}}"#,
                10_000 + index,
                index
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("[{releases}]")
}

/// Return a fake `gh api` implementation that models draft 404 and records exact PATCH fields.
fn fake_gh_script() -> &'static str {
    r#"#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == "api" ]] || { echo "[FAIL] fake gh accepts only api" >&2; exit 1; }
shift
endpoint="${1:?endpoint is required}"
shift
printf '%s\t%s\n' "$endpoint" "$*" >> "$GH_FIXTURE_DIR/requests.log"

case "$endpoint" in
    repos/Moonbot-Tech/MoonTerminal/immutable-releases)
        exit 0
        ;;
    repos/Moonbot-Tech/MoonTerminal/releases\?per_page=100\&page=*)
        page="${endpoint##*page=}"
        file="$GH_FIXTURE_DIR/page-${page}.json"
        [[ -f "$file" ]] && cat "$file" || printf '[]\n'
        ;;
    repos/Moonbot-Tech/MoonTerminal/releases/4242)
        if [[ " $* " == *" --method PATCH "* ]]; then
            [[ " $* " == *" -F draft=false "* ]]
            [[ " $* " == *" -F prerelease=false "* ]]
            [[ " $* " == *" -f make_latest=true "* ]]
            [[ " $* " != *" -F make_latest=true "* ]]
            : > "$GH_FIXTURE_DIR/published.state"
            cat "$GH_FIXTURE_DIR/published.json"
        elif [[ -f "$GH_FIXTURE_DIR/published.state" ]]; then
            cat "$GH_FIXTURE_DIR/published.json"
        else
            cat "$GH_FIXTURE_DIR/draft.json"
        fi
        ;;
    repos/Moonbot-Tech/MoonTerminal/releases/tags/v0.24.2)
        if [[ -f "$GH_FIXTURE_DIR/published.state" ]]; then
            cat "$GH_FIXTURE_DIR/published.json"
        else
            echo "gh: Not Found (HTTP 404)" >&2
            exit 1
        fi
        ;;
    *)
        echo "[FAIL] unexpected fake gh endpoint: $endpoint" >&2
        exit 1
        ;;
esac
"#
}

/// Give a generated fixture command executable permissions where Unix requires them.
fn make_fixture_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = std::fs::metadata(path)
            .expect("read fixture command metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).expect("make fixture command executable");
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Run one release script with the recording fake GitHub CLI first on `PATH`.
fn run_release_script(root: &Path, script: &str, args: &[&str]) -> Output {
    let mut paths = vec![root.join("bin")];
    if let Some(current) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current));
    }
    let fixture_path: OsString = std::env::join_paths(paths).expect("join fixture PATH");
    Command::new(release_script_bash())
        .arg(script)
        .args(args)
        .current_dir(root)
        .env("PATH", fixture_path)
        .env("GH_FIXTURE_DIR", root)
        .env("GITHUB_REPOSITORY", "Moonbot-Tech/MoonTerminal")
        .env("GH_TOKEN", "fixture-token")
        .env("STATION_ASSET_DIR", root.join("station"))
        .env("LINUX_ASSET_PATH", root.join(LINUX_ASSET.0))
        .output()
        .expect("run release script fixture")
}

/// Replacing draft-list discovery with the tag endpoint reproduces GitHub's 404.
#[test]
fn release_verifier_discovers_the_exact_draft_from_release_lists() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("list-discovery");

    let draft = release_fixture_json(&commit, true, false);
    write_draft_fixture(&root, &draft);
    std::fs::write(root.join("requests.log"), "").expect("reset fake gh request log");
    assert_verifier(&root, Ok("4242"));
    let verify_calls =
        std::fs::read_to_string(root.join("requests.log")).expect("read draft verification calls");
    assert!(
        verify_calls.contains("releases?per_page=100&page=1")
            && verify_calls.contains("releases?per_page=100&page=2")
            && !verify_calls.contains("releases/tags/v0.24.2"),
        "draft verification did not use bounded list discovery: {verify_calls}"
    );
    std::fs::remove_dir_all(root).expect("remove list-discovery fixture");
}

/// Accepting a draft for another commit would publish bytes outside the verified tag.
#[test]
fn release_verifier_rejects_the_wrong_target_commit() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, _) = create_release_script_fixture("wrong-target");
    write_draft_fixture(&root, &release_fixture_json(&"0".repeat(40), true, false));
    assert_verifier(
        &root,
        Err("release target does not match the tagged commit"),
    );
    std::fs::remove_dir_all(root).expect("remove wrong-target fixture");
}

/// Hex case must not make GitHub's valid digest appear different from the local asset.
#[test]
fn release_verifier_accepts_an_uppercase_digest() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("uppercase-digest");
    // GitHub documents the asset digest as hex without fixing its case, so the comparison must
    // normalize what it receives — and must still refuse bytes that are not the local ones.
    let uppercase = WINDOWS_ASSET_SHA256.to_uppercase();
    write_draft_fixture(
        &root,
        &release_fixture_json_with_digest(&commit, true, false, &uppercase),
    );
    assert_verifier(&root, Ok("4242"));
    std::fs::remove_dir_all(root).expect("remove uppercase-digest fixture");
}

/// Accepting a mismatched Windows digest would install unverified bytes.
#[test]
fn release_verifier_rejects_a_bad_windows_digest() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("bad-windows-digest");
    write_draft_fixture(
        &root,
        &release_fixture_json_with_digest(&commit, true, false, &"f".repeat(64)),
    );
    assert_verifier(
        &root,
        Err("published digest does not match the local Windows asset"),
    );
    std::fs::remove_dir_all(root).expect("remove bad-windows-digest fixture");
}

/// Classic must never be offered a companion that differs from the verified Windows build.
#[test]
fn release_verifier_rejects_a_replaced_classic_companion() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("bad-classic");
    write_draft_fixture(&root, &release_fixture_json(&commit, true, false));
    std::fs::write(root.join("station/MoonBotAI.exe"), b"changed").unwrap();
    assert_verifier(
        &root,
        Err("published digest does not match the local station asset MoonBotAI.exe"),
    );
    std::fs::remove_dir_all(root).expect("remove bad-classic fixture");
}

/// Accepting a mismatched station digest would install unverified bytes as root.
#[test]
fn release_verifier_rejects_a_bad_station_digest() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("bad-station-digest");
    // A station binary that is not the one built is refused the same way: its updater would
    // install it as root on the user's server.
    write_draft_fixture(
        &root,
        &release_fixture_json_full(
            &commit,
            true,
            false,
            WINDOWS_ASSET_SHA256,
            Some(&"e".repeat(64)),
        ),
    );
    assert_verifier(
        &root,
        Err("published digest does not match the local station asset moon-station-x86_64"),
    );
    std::fs::remove_dir_all(root).expect("remove bad-station-digest fixture");
}

/// Accepting a mismatched Linux digest would publish a file every Linux terminal then downloads
/// and runs in place of itself; a release without the Linux terminal would leave those builds
/// believing they are current for good.
#[test]
fn release_verifier_rejects_a_bad_or_missing_linux_asset() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("bad-linux-asset");
    write_draft_fixture(
        &root,
        &release_fixture_json_assets(
            &commit,
            true,
            false,
            WINDOWS_ASSET_SHA256,
            None,
            Some(&linux_asset_json(Some(&"e".repeat(64)))),
        ),
    );
    assert_verifier(
        &root,
        Err("published digest does not match the local Linux asset"),
    );

    write_draft_fixture(
        &root,
        &release_fixture_json_assets(&commit, true, false, WINDOWS_ASSET_SHA256, None, None),
    );
    assert_verifier(
        &root,
        Err("release must contain exactly MoonBotAI.exe, MoonTerminal-linux-x86_64"),
    );
    std::fs::remove_dir_all(root).expect("remove bad-linux-asset fixture");
}

/// Publishing by tag or checking postconditions out of order can finalize the wrong draft.
#[test]
fn release_publisher_patches_the_verified_id_before_checking_publication() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, commit) = create_release_script_fixture("publish-order");
    let publisher = ".github/scripts/publish-verified-release.sh";
    let draft = release_fixture_json(&commit, true, false);
    write_draft_fixture(&root, &draft);
    std::fs::write(root.join("requests.log"), "").expect("reset publication request log");
    let published = run_release_script(&root, publisher, &["v0.24.2", &commit, "MoonTerminal.exe"]);
    assert!(
        published.status.success(),
        "release publication failed: status={} stdout={} stderr={}",
        published.status,
        String::from_utf8_lossy(&published.stdout),
        String::from_utf8_lossy(&published.stderr)
    );
    let calls =
        std::fs::read_to_string(root.join("requests.log")).expect("read publication requests");
    let patch = calls
        .lines()
        .position(|line| {
            line.starts_with("repos/Moonbot-Tech/MoonTerminal/releases/4242\t")
                && line.contains("--method PATCH")
                && line.contains("-F draft=false")
                && line.contains("-F prerelease=false")
                && line.contains("-f make_latest=true")
                && !line.contains("-F make_latest=true")
        })
        .expect("publication must PATCH the verified id with correctly typed fields");
    let published_id_read = calls
        .lines()
        .enumerate()
        .find(|(index, line)| {
            *index > patch && *line == "repos/Moonbot-Tech/MoonTerminal/releases/4242\t"
        })
        .map(|(index, _)| index)
        .expect("publication must re-read the same release id");
    let published_tag_read = calls
        .lines()
        .position(|line| line == "repos/Moonbot-Tech/MoonTerminal/releases/tags/v0.24.2\t")
        .expect("publication must confirm public tag discovery");
    assert!(
        patch < published_id_read && published_id_read < published_tag_read,
        "publication did not preserve the verified release id through its postconditions: {calls}"
    );

    std::fs::remove_dir_all(root).expect("remove release-publish fixture");
}

/// Breakage guarded: passing a serialized release page through `--argjson` exceeds one argv
/// element, stranding a healthy draft before its digest can be verified and published.
#[test]
fn release_verifier_streams_release_page_larger_than_one_argument() {
    if !script_fixtures_can_run() {
        return;
    }
    let (root, _) = create_release_script_fixture("large-page");
    let verifier = ".github/scripts/verify-release-assets.sh";
    let first_page = oversized_release_page_json();
    assert!(
        first_page.len() > 131_072,
        "oversized release page fixture must cross the observed single-argument boundary"
    );
    std::fs::write(root.join("page-1.json"), first_page)
        .expect("write oversized first release page");
    std::fs::write(root.join("requests.log"), "").expect("reset large-page request log");

    let verified = run_release_script(&root, verifier, &["v0.24.2", "MoonTerminal.exe"]);
    assert!(
        verified.status.success() && String::from_utf8_lossy(&verified.stdout).trim() == "4242",
        "large-page draft verification failed: status={} stdout={} stderr={}",
        verified.status,
        String::from_utf8_lossy(&verified.stdout),
        String::from_utf8_lossy(&verified.stderr)
    );
    let calls =
        std::fs::read_to_string(root.join("requests.log")).expect("read large-page requests");
    assert!(
        calls.contains("releases?per_page=100&page=1")
            && calls.contains("releases?per_page=100&page=2")
            && calls.contains("repos/Moonbot-Tech/MoonTerminal/releases/4242\t"),
        "large-page verification did not preserve bounded discovery and id re-read: {calls}"
    );

    std::fs::remove_dir_all(root).expect("remove large-page release fixture");
}
