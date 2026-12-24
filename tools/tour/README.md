# The user tour generator

Builds [`docs/tour/index.html`](../../docs/tour/index.html) — the interactive tour
published at <https://moonbot-tech.github.io/MoonTerminal/> — from data that already
lives in this repository.

```bash
pip install -r tools/requirements.txt   # PyYAML, once

make tour          # regenerate the committed interactive page
make tour-site     # build the full Pages site: HTML + Markdown + llms.txt
make tour-check    # check that the committed tour page is current (CI and Pages run it too)
make tour-test     # the generator's own tests
make tour-theme    # refresh the palette from a MoonUI checkout (its own commit)
```

**The interactive page is committed for review.** GitHub Pages now builds the complete
site from source on every relevant commit, so publication does not depend on somebody
remembering to regenerate Markdown files or spend LLM tokens. The interactive page is
the exception: the pull-request CI job and the Pages workflow both run `make tour-check`
first, and a stale `docs/tour/index.html` fails them, so commit the output of `make tour`.

The Pages artifact additionally contains:

- `knowledge/index.html` — a human landing page;
- `llms.txt` and `llms-full.txt` — a short agent index and the full corpus;
- `kb/*.md` — one Markdown file per topic;
- `knowledge.jsonl` — one bilingual fact per line;
- `robots.txt` and `sitemap.xml` — public discovery hints.

Run `make tour-site TOUR_SITE_OUT=<directory>` for a local preview. Generated
knowledge files are build artifacts rather than a second hand-maintained source.

## What is generated and what is not

Be precise about this, because the tool will otherwise be blamed for something it
was never able to do.

| | |
|---|---|
| **Regenerated** | every visible string, both window-map modes, the light and dark palettes, the interface metrics, the font stacks, the header figures |
| **Hand-maintained** | `template.html` — page chrome, CSS, and behavioural JavaScript — and `knowledge_template.html`, the knowledge landing page. The MANUAL (`classic`) and AUTO (`auto`) replicas themselves are generated from `content/modes.yml`, `content/layouts.yml` and `content/zones.yml`. |

So: **a locale, palette, or zone-copy change is a re-run; a new visual widget is a
`map.py` renderer plus a layout entry, and then a re-run.**

## Where the data comes from

- **`locales/<lang>/*.yml`** — the same files the terminal compiles in through `rust_i18n`.
  A content slot spelled `{locale: toolbar.live_tip}` pulls the application's own
  string, in every language configured in `content/languages.yml` (currently Russian
  and English). The terminal's language list is separate. That text is never
  retyped here, so it cannot drift from what a user actually sees in the terminal.
- **`theme.snapshot.toml`** — a committed copy of MoonUI's `moon-terminal.toml`,
  carrying the upstream revision it was taken from.
- **`content/*.yml`** — the prose the tour itself owns: first-class window-map
  modes (MANUAL and AUTO; the ids in `modes.yml` stay `classic` and `auto`),
  zone explanations, the quick-start steps, panel and window descriptions,
  hotkey actions.

## Content slots — two shapes, and only two

```yaml
title:                              # authored: every configured language, required
  ru: "Live / Пауза"
  en: "Live / Pause"

body: {locale: toolbar.live_tip}    # the app's own tooltip, all languages at once
```

Anything else is an error. A one-key `locale` mapping can never be confused with an
authored language mapping, so there is no convention to remember.

**Markup is opt-in.** Content reaches the DOM through `innerHTML`, so every slot is
HTML-escaped unless it says `html: true`. Quick-start bodies and block text use
this for `<code>`, `<a>` and `<b>`; the content loader validates that subset.

## Structured quick-start steps

`content/quickstart.yml` uses `tour.quickstart.v2`: each step has a `title`, a short
`body` and optional `blocks`, rendered in order. Each block is a one-key mapping:
`group`, `sub`, `p`, `note` and `warn` carry text slots; `path` and `status` carry
lists of slots; `terms` carries a list of `{term, text}` pairs. A `code` block
carries a language-neutral command, rendered with a copy button and also included
in the static no-JavaScript fallback. The knowledge bundle flattens each step's
body and blocks into one fact per step.

## Adding a language

Append it to `content/languages.yml`, then run `make tour`. The generator reports
every slot still missing that language, by file and by name; that report is the
worklist and finishing it is the completion criterion. No code changes.

## The MoonUI gap, stated honestly

MoonUI is a **cargo git dependency**. There is no MoonUI checkout in CI and none in
a fresh clone, so:

- generation always reads the **committed snapshot**, never a sibling checkout,
  even when one exists. Otherwise a developer who happens to have MoonUI at a
  different revision would commit a page CI could not reproduce, and the resulting
  full-palette diff would have nothing to do with their change.
- `make tour-check` therefore proves the page is **self-consistent with the
  committed snapshot**. It cannot prove the snapshot still matches MoonUI's master.
- `make tour-theme` is the deliberate refresh, and belongs in its own commit — the
  same discipline this repository already applies to `make update-moonproto`.

Nothing in this repository can close that last gap. The real fix, if it ever
becomes worth it: MoonUI publishes `moon-terminal.toml` at a stable URL and a
nightly job opens an issue on drift. Written down here so the analysis is not
re-derived from scratch next time.

## Layout

| File | Responsibility |
|---|---|
| `__main__.py` | CLI, exit codes, the Python and PyYAML guards |
| `paths.py` | every path read or written, anchored on this file rather than the CWD |
| `errors.py` | the failure types, and the collector that reports them all at once |
| `locales.py` | `locales/<lang>/*.yml` into one flat table; refuses a key defined twice in one language |
| `theme.py` | the palette and metrics; snapshot-first resolution |
| `content.py` | the slot rules and every validation |
| `map.py` | MANUAL and AUTO window replicas from the content model |
| `render.py` | fills the template's slots; the post-render checks |
| `emit.py` | escaping and determinism — the only place that can corrupt the page |
| `template.html` | the page itself, with `{{slots}}` where data goes |
| `knowledge.py` | the knowledge bundle: `knowledge/index.html`, `kb/*.md`, `llms.txt`, `llms-full.txt`, `knowledge.jsonl`, `robots.txt`, `sitemap.xml` |
| `knowledge_template.html` | the knowledge landing page; `knowledge.py` fills `{{css_tokens}}`, `{{cards}}` and `{{public_base}}` |
| `tests/` | run with `make tour-test`; the fixtures are deliberately broken content. `test_script_syntax.py` builds the site and runs `node --check` on every inline script of the committed page and the Pages artifact — skipped locally without Node, a failure in CI |

Failures accumulate rather than stopping at the first one: fixing a language pass
one message per run would mean a hundred runs.
