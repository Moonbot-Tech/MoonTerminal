# Code conventions

Short and to the point. Architecture lives in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md);
this file is only the rules that apply to every PR.

## Tests

Three kinds of test, three homes. The toolchain dictates this, not taste:

| kind | sees | lives in |
|---|---|---|
| unit | private items | the module's **sibling file** |
| integration | public API only | `crates/<crate>/tests/*.rs` |
| doc-test | public API | inline in the `///` example |

- **Do not write `#[cfg(test)] mod tests { ... }` inside a file that carries logic** — at any
  size. The logic file keeps only the declaration; the bodies move to the sibling file.
  Otherwise a 300-line module becomes a 1–2k-line file you cannot navigate.

  ```rust
  // src/config/backup.rs — logic only
  fn is_snapshot_name(name: &str) -> bool { /* ... */ }

  #[cfg(test)]
  mod tests;
  ```
  ```rust
  // src/config/backup/tests.rs — reaches private items through super
  use super::*;

  #[test]
  fn rejects_a_user_folder() { assert!(!is_snapshot_name("2026-07-21")); }
  ```

- Where the sibling file lands: a declaration in `src/parser.rs` **or** in `src/parser/mod.rs`
  both resolve to `src/parser/tests.rs`.
- **Crate roots (`main.rs`, `lib.rs`, `src/bin/*.rs`) carry no unit tests** — `mod tests;` there
  resolves to a shared `src/tests.rs`, one file compiled into two crates. Keep roots thin and put
  logic in modules.
- **`moon-ui-gpui` is a binary crate.** Its internals cannot be imported by integration tests.
  The source and shader checks stay in `crates/moon-ui-gpui/tests/`, but `moon-ui-contract`
  declares both targets so they run without building the executable. Run
  `cargo test -p moon-ui-contract --test theme_contract` or
  `cargo test -p moon-ui-contract --test wgsl_validation`. Automatic test discovery is off in
  `moon-ui-gpui`. Register a test that needs the executable there explicitly with `[[test]]`.
- **An integration test that outgrows one file becomes a directory, not several targets.** Cargo
  takes `tests/<name>/main.rs` as ONE test target called `<name>`, with its submodules beside it;
  loose `tests/*.rs` files would each become a target of their own and could not share helpers.
  `tests/theme_contract/` is the worked example — a thin `main.rs` of `mod` declarations, one
  module per subject, and shared helpers in `support.rs`.
- Test files **are committed** — both `src/**/tests.rs` and `crates/*/tests/*.rs`.

### What makes a test worth keeping

- A test must **fail on a real regression**. If you cannot name the edit that would break it,
  it does not belong.
- Do not test the obvious. A three-arm `match` asserted to return its three arms catches nothing
  and costs a read on every review.
- The oracle must be **independent of the code under test**. A constant compared against its own
  literal, a field read back after the test set it, `> 0` on a tuned threshold — none of those
  are checks.

## Comments and strings

- **Comments and docstrings are in English.** Every one you write or rewrite: `//!`, `///`, `//`.
  Existing Russian comments are left alone — translate one only if you are already rewriting
  that block.
- **Issues, issue comments, commits and PR text are in English** as well — the tracker is the
  public record every contributor reads.
- **UI strings go through `t!("key")`**, with the keys in `locales/<lang>/<area>.<lang>.yml`. No literals in panels.
- A key is added in **all eight languages at once** — ru/en/es/uk/tr/pt/vi/zh. [`locales/README.md`](locales/README.md)
  is binding, not background: it holds the deliberately-untranslated list and the rule that glyphs
  never live in dictionary values.
- Every new or changed function, struct and module gets a docstring — public and private alike.
  For anything non-obvious, say **why**, not just what.

## Paths and data

- Every filesystem path lives in `moon_core::config::paths`. No `data/...` literals scattered
  through the code.
- Never commit `servers.enc`, `cfg/`, `data/` or `backups/` — they hold keys and local state.

## UI

- **MoonUI first.** Do not hand-roll a widget the stack already has; extend MoonUI upstream and
  consume it through `moon_ui::*`.
- Popups and menus go through `window.open_fitted_moon_context_menu(...)`, never as a child of a panel:
  z-order and dismissal belong to MoonUI's `Root`.
- Panels ship as a dock tab, a detached window and a group-window host, at widths from a narrow
  side dock to full screen. Give each panel a defined narrow behaviour; a horizontal scrollbar is
  not one.
- **A new display feature ships ON.** An ABSENT setting resolves to the full, decorated
  behaviour — `#[serde(default)]`, `unwrap_or(DEFAULT)` — so an upgrade never silently drops
  what the user already reads. A value the user has STORED is never rewritten: whoever wants
  the space back turns it off once, and that choice survives.

## Commits and PRs

- Commit format: `<type>(<scope>): <subject>` — `feat`, `fix`, `refactor`, `docs`, `test`,
  `chore`. Example: `fix(report): flatten embedded line breaks in table cells`.
- **Everything goes through a PR, prose included.** A repository ruleset rejects a direct push to
  `main` from anyone, the owner too, along with a force-push and deleting the branch. It asks for
  no approvals, so you merge your own PR.
- The ruleset requires one status, `alena-review`, and none of the CI checks. A pull request whose
  author and every commit author are listed in `.github/workflows/alena-gate.yml` gets it within
  seconds, unread; a draft waits until it is marked ready. One with another author, another person's
  commit or 100 or more commits is read by Alena with one question in mind — can this change harm
  the trader who installs it — and she posts the mark together with a comment. A listed author turns
  a wrong or stuck mark green by writing `/override` in the pull request. CI still only reports:
  nothing but you reading it stops a red merge. Branch from fresh `main`, open a PR, squash-merge —
  history stays linear.
- **CI runs `fmt` and `clippy`.** The tree **is**
  rustfmt-clean: `cargo fmt --all` is the correct command, `rustfmt.toml`
  (`style_edition = "2024"`) is the authority, and CI enforces it via the `Formatting (cargo fmt)` job — which does
  not need the optional `private/uidoc` overlay to pass; `cargo fmt` must (and does) work without
  it. Blame history across the tree-wide reformat is preserved by `.git-blame-ignore-revs` —
  enable it locally with `git config blame.ignoreRevsFile .git-blame-ignore-revs`.
- Seven CI gates, all on every PR and all meant to be green before you merge: the Windows
  `.exe` job (~15 min), `Tests (x86_64-msvc)` running `cargo nextest run --workspace` plus the doc-tests
  and the moon-core units that need `--features moonproto-diagnostics`,
  `Clippy (x86_64-msvc)` running `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `Station (x86_64-linux-musl)` building `moon-station`, testing and linting it and
  `moon-ai` for Linux musl, and starting it on an emulated CPU without AVX (`.github/scripts/station-baseline-smoke.sh`),
  `Dependency audit (cargo-deny)`, `Tour and knowledge site` building the knowledge site, and
  `Formatting (cargo fmt)` running
  `cargo fmt --all -- --check`. They run in parallel. The macOS probe is diagnostic and runs
  outside them, in its own `macos-probe.yml` workflow (`continue-on-error`; `macos-probe-retry.yml`
  re-runs it when no macOS runner was acquired) — read its log, but it does not block. The Linux
  probe is diagnostic in the same way (`linux-probe.yml`): it builds the graphical terminal for
  x86_64 Linux in a bare Ubuntu container, uploads the binary, starts it on a virtual display, and
  runs the terminal crate's tests and the update tests on Linux
  (→ [`docs/MAC_LINUX_BUILD.md`](docs/MAC_LINUX_BUILD.md) § Linux). "Gate" is a convention here, not
  enforcement: the ruleset on `main` requires a pull request and the `alena-review` mark but none of
  these checks, so nothing stops a red merge except you reading them.
- Never force-push or reset a shared `main` — fix forward with a new commit or a revert.
- New releases use canonical three-component stable tags such as `v0.24.0` and `v0.24.1`.
  Historical two-component tags such as `v0.21` remain readable as patch zero, but are not valid
  inputs for a new release and block a semantically equivalent alias such as `v0.21.0`. Start a
  new minor line at `vMAJOR.MINOR.0`, then increment PATCH for fixes. Tag an already-green `main`
  commit and either push that exact tag or dispatch the workflow with that existing tag; never
  create a new `vMAJOR.MINOR` release. The release workflow checks out that exact tag with full
  tag history, requires its commit on `main`, starts the Linux terminal it built on a virtual
  display, and verifies GitHub's published SHA-256 digests for the exact `MoonTerminal.exe`,
  `MoonTerminal-linux-x86_64` and station assets while the release is a draft. Repository release immutability must be
  enabled: publication then locks the verified tag and assets. The publish job runs in the `release`
  environment and waits there until one of its required reviewers approves the run.
  `RELEASE_ADMIN_TOKEN` must be a secret of that environment, not of the repository, and must grant
  repository Administration read and Contents write for the immutable-release preflight and final
  publication. Bare numeric and prerelease tags are not release inputs.

## Dependencies and the lockfile

`Cargo.lock` is committed, and it is the freeze: a third-party version can change only in a
deliberate commit, so a compromised or merely surprising upstream release cannot enter a build
unnoticed.

- **Touch a `Cargo.toml` → commit the lock in the same commit.** Forget it and every COMPILING CI
  job fails at its first step (`cargo fetch --locked`) before anything builds. The audit job has no
  such step and stays green — it reads the lock as data.
- **MoonUI stays rolling and needs nothing from you.** CI refreshes its three crates on every run;
  locally that is `make update-moon-ui`. If a new MoonUI master needs different third-party
  versions, CI goes red on purpose — refresh and commit the lock, reviewing the non-MoonUI lines.
- **MoonProto moves only by hand**: `make update-moonproto`, as its own commit. Nothing automatic
  ever touches it.
- **`make update-all`** moves everything including the pinned forks. That defeats the freeze; use
  it deliberately and read the whole diff.
- **A lock conflict on a rebase — do not hand-merge it.** Take the other side whole and let cargo
  add back only what your branch needs:

  ```
  git checkout origin/main -- Cargo.lock
  cargo check          # minimal update: adds your new dependency, moves nothing else
  git add Cargo.lock
  ```

  Do not reach for `cargo generate-lockfile` here — it re-resolves the whole graph and can move
  MoonProto and unrelated crates inside what should be a trivial conflict fix. The repo also ships
  no merge driver for this file on purpose: a `merge=ours` driver silently drops a coworker's newly
  added dependency.

  **Never do this while a sibling MoonUI override is active.** With `.cargo/config.toml` patching
  MoonUI to a local checkout, any cargo command rewrites the lock with local `path` entries, and
  `git add` would stage exactly that — a lock that breaks every other machine and all of CI. Remove
  the override and restore the lock first. `lockfile_contract.rs` skips itself while an override is
  present, so it will not catch this locally; CI, which never has one, will.
- Conflicts are rarer than they sound: the lock changes only when a manifest changes or a human
  refreshes a Moonbot dep. CI's per-run MoonUI refresh is never committed.
- New git dependency? Its URL must be approved in TWO places, in the same commit: `allow-git` in
  `deny.toml`, and the allow-list in `crates/moon-core/tests/lockfile_contract.rs`. Both are
  deliberate — one fails the audit gate, the other fails the test gate, and approving a new source
  of code should cost a conscious edit. Miss either and the red check names the file.
- An advisory you have to live with for now goes in `deny.toml`'s `ignore` list with its RUSTSEC
  id, the date, and one sentence of reason. Nothing enforces that convention; it works only if you
  keep it, and an entry with no reason becomes permanent by accident.

## Build and checks

```
make build | run | release | check | fmt
```

- `cargo clippy --workspace --all-targets -- -D warnings` must pass before a PR.

- Windows needs **VS 2022 Build Tools** (`vcvars64`). Resolve it with
  `vswhere -latest -find '**\vcvars64.bat'` — machines here carry both BuildTools and Community.
- **Never wrap a build in `2>&1`.** `vcvars64.bat` writes to stderr on a healthy run, and
  PowerShell 5.1 turns that into a terminating error — it reads as "the code does not compile"
  when nothing is wrong. Judge by the exit code.
- Tests: `cargo test -p moon-core` / `-p moon-report-model`. To run both the UI unit tests and
  the source and shader contracts, use `cargo test -p moon-ui-gpui -p moon-ui-contract`. A single test:
  `cargo test -p <crate> <name> -- --exact --nocapture`. The full suite, fast: `make test`
  runs every test in its own process in parallel with cargo-nextest
  (`cargo install cargo-nextest --locked`), then the doc-tests, which nextest skips,
  then the moon-core tests that need `--features moonproto-diagnostics`.
  CI runs the whole workspace, so a crate you did not build locally still has to compile and pass.
- The release-script tests shell out to **`jq`** (the scripts parse GitHub's JSON with it). A local
  box without it prints `[skip]` and runs the rest; under `CI` the same tests fail hard instead,
  because every hosted runner ships `jq`. Install it if you touch `.github/scripts`.
- Every `.sh` in the repo must run on **bash 3.2 with a BSD userland** — that is what a macOS
  checkout executes them under, while CI only ever sees Ubuntu, so nothing else catches the
  difference. `ci_gate_contract.rs` denies the constructs that have actually bitten (`${v,,}`, an
  awk ternary, GNU `\|` alternation, bare `sha256sum`); it is a denylist, not a substitute for
  running them on a Mac.
- **The chart has one GPU backend per platform — a behaviour change in one is checked in the
  others in the same PR.** DX11 (`chartdx/combo.rs` and its siblings), Metal
  (`chartdx/metal_backend.rs`) and wgpu (`chartdx/wgpu_backend/`) each own their bake, cache,
  invalidation and draw logic, so a fix to one silently leaves the others on the old behaviour.
  Port it, or say in the PR description why the others do not need it or which follow-up carries
  it. Put the decision itself in a backend-free module (`chartdx/combo/plan.rs`, `moon-chart`)
  that every backend calls, so there is one copy to keep in step. Metal does not compile on
  Windows: the macOS CI probe is its first compile, so read its log before merging.
- Live behaviour check is FireTest: `moonterminal --debug-script chart-smoke`
  (see [`docs/FIRETEST.md`](docs/FIRETEST.md)).
- Unit tests inside a `moon-ui-gpui` panel module need **explicit imports**, never `use super::*`:
  the parent re-exports `gpui::*`, whose own `test` shadows the built-in attribute and makes
  `#[test]` expand recursively ("recursion limit reached").

## Files

LF, UTF-8, 4-space indent, trailing newline (`.gitattributes` + `.editorconfig`).
A CRLF write shows up as a whole-file diff.

`docs/tour/index.html` is **generated**, not written: it is built from `locales/*/*.yml`
and `tools/tour/content/*.yml` by `make tour`, and a CI job fails the PR when the
committed page does not match its sources. Edit the content files, then re-run and
commit the result. See [`tools/tour/README.md`](tools/tour/README.md).
