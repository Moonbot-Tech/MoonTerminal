# locales/

MoonTerminal interface localisation dictionaries. Format — rust-i18n `_version: 1`
(the first real line of each file). Each file is one language: flat dotted keys,
one `key: "value"` (or a single-quoted scalar) per line. The shipped languages
are `ru`, `en`, `es`, `uk`, `tr`, `pt`, `vi`, and `zh` (Simplified Chinese), each in its own folder. Variable interpolation:
`%{var}`.

A file lives at `locales/<lang>/<area>.<lang>.yml`. rust-i18n reads the locale
from the **last dot-segment of the filename**, so the stem must end in `.<lang>`
and that suffix must be the folder name. `locales/en/dock.yml` would register a
locale named `dock`, not English. `fallback = "en"` (wired below) is the string
used when the active language has no entry for a key.

rust-i18n merges **all** area files of a language into one global
key space — splitting into files is purely organisational, by UI area:

| File                         | Area                                                          |
|------------------------------|--------------------------------------------------------------|
| `shell.<lang>.yml`           | top bar, status bar, toolbar, chart tab/window                |
| `chart_cut.<lang>.yml`       | the cut tool of a live chart and the card it asks with         |
| `tick_volume.<lang>.yml`     | cursor volume readout and the hovered candle's bucket        |
| `auto_figures.<lang>.yml`    | the Auto figures popup on the chart tab strip and its row editor |
| `auto_figures_chart.<lang>.yml` | auto-figure captions, hover and the right-click menu on the chart |
| `update.<lang>.yml`          | the header update button: self-update, and the macOS `.dmg`  |
| `crowd.<lang>.yml`           | crowd stats on empty Main and its toggle                      |
| `lite.<lang>.yml`            | control names in the preset editor and inherited layouts     |
| `presets.<lang>.yml`         | the window preset picker: built-in names, save, import, notices |
| `editor.<lang>.yml`          | the window preset editor and its block settings              |
| `own_button.<lang>.yml`      | custom button actions, recipients and reasons a button is unavailable |
| `tour.<lang>.yml`            | the newcomer tour in the preset picker and the Screener tour |
| `strategies.<lang>.yml`      | the Strategies window (tree, filter, parameters, context menu)|
| `screener.<lang>.yml`        | the Screener window: the coin table and the Levels tab        |
| `orders.<lang>.yml`          | the right-hand order panel + the orders table in the bottom dock |
| `dock.<lang>.yml`            | bottom-dock tabs, detaching, log, panel stubs                 |
| `exchange_books.<lang>.yml`  | the Exchange books panel: columns, states, order placement    |
| `news.<lang>.yml`            | the News panel and the chart's news marks                     |
| `settings.<lang>.yml`        | Settings window chrome, page titles, and the Detect badges page |
| `interface.<lang>.yml`       | the Theme and colors page (theme, UI zoom, `theme.toml`)      |
| `lines.<lang>.yml`           | the Order lines page: line names and attributes               |
| `general.<lang>.yml`         | the Main page of the General group                            |
| `import.<lang>.yml`          | Moonbot Classic settings import: the sidebar button and its preview |
| `storage.<lang>.yml`         | the Storage tab: reports, strategies, klines, replay prints   |
| `connections.<lang>.yml`     | the Cores page (cores, groups, statuses, columns, tooltips)   |
| `hotkeys.<lang>.yml`         | the Hotkeys tab                                               |
| `horizontal_ray.<lang>.yml`  | the Horizontal Ray figure name and its draw hotkey            |
| `security.<lang>.yml`        | the Security page + the password login window                 |
| `telegram_core.<lang>.yml`   | the Telegram on the core page: the core's built-in reader     |
| `telegram.<lang>.yml`        | the Telegram Settings tab, the terminal bot, and Mini App     |
| `telegram_access.<lang>.yml` | Telegram owner and read-only viewer assignments               |
| `telegram_report.<lang>.yml` | Telegram report replies, period buttons, and help text        |
| `telegram_menu.<lang>.yml`   | the bot's configurable menu items, its inline section screens, and their Settings editor |
| `telegram_layout.<lang>.yml` | the bot message builder: trade card and report layout editor  |
| `report.<lang>.yml`          | the Report panel (columns, filters, totals)                   |
| `problem_report.<lang>.yml`  | the Report a problem window, pictures and file preview       |
| `trade_window.<lang>.yml`    | the trade window opened from a closed Report row              |
| `assets.<lang>.yml`          | the Assets window/panel (columns, wallets)                    |
| `analytics.<lang>.yml`       | the Analytics window and the desktop Profit Monitor           |
| `backtest_big.<lang>.yml`    | the tuner's Backtest page: the view with the large chart |
| `backtest_chart.<lang>.yml`  | the tuner's Backtest page: the chosen coin's chart, its strip and its trades |
| `backtest_conditions.<lang>.yml` | the conditions on price and volume tapes are cut by: the block of fields and its words |
| `backtest_deals.<lang>.yml`  | the tuner's Backtest page: the list of trades beside the chart, its switches, the chart's legend |
| `backtest_files.<lang>.yml`  | the tuner's Backtest page: tapes saved to files, inserted from them and cut on the chart |
| `backtest_hours.<lang>.yml`  | the tuner's Backtest page: profit and loss over the period, under the list of coins |
| `backtest_manage.<lang>.yml` | the tuner's Backtest page with its sets unfolded: their sizes, the cleaning, picking tapes out |
| `backtest_venues.<lang>.yml` | the tuner's Backtest page: the exchanges its list is of |
| `backtest_listed.<lang>.yml` | the tuner's Backtest page: tapes recorded in a coin's first 25 hours on the exchange |
| `backtest_fives.<lang>.yml`  | the tuner's Backtest page: the 5-minute candles its tapes lack, and their download |
| `backtest_download.<lang>.yml` | the window that downloads tapes from the exchanges, its button and line on the Backtest page |
| `tape_download.<lang>.yml`   | the download of tapes for the Backtest page: its entry in the status bar |
| `dialogs.<lang>.yml`         | create/rename/delete dialogs + shared buttons                 |
| `coin_bl_places.<lang>.yml`  | the coin blacklist places dialog                              |
| `errors.<lang>.yml`          | error messages (validation, GPU)                              |
| `common.<lang>.yml`          | strings shared by several panels (loading, DB-read errors)    |
| `tables.<lang>.yml`          | shared table actions, including the column-width reset        |
| `city.<lang>.yml`            | city names for the header-clock zone picker                   |
| `workspace.<lang>.yml`       | auto-trading mode, core navigation and availability statuses  |
| `core_run.<lang>.yml`        | the shared core run control: up, detecting, and trading       |
| `core_status.<lang>.yml`     | the Core Status panel: health, warnings, problems, startup    |
| `core_update.<lang>.yml`     | the Core Status update queue, separate from `update.<lang>.yml` |
| `core_expert.<lang>.yml`     | the Core settings — expert mode window (Moonbot Classic tabs, page states) |
| `core_move.<lang>.yml`       | a core moved onto a Linux server: its steps, outcomes, the card button |
| `core_cmds.<lang>.yml`       | Linux core commands: menu, login banner, command window and results |
| `key_change.<lang>.yml`      | replacing a core's connection key: the command window's key page and the core card |
| `moon_streamer.<lang>.yml`   | the Moon Streamer block on the core settings' General page: reception, distribution, status |
| `local_core.<lang>.yml`      | a core on this computer: its card in Settings, questions and failures |
| `connect_wizard.<lang>.yml`  | the connect wizard: a new core, a move, a core by its key, Moonbot Classic for Windows |
| `sounds.<lang>.yml`          | own sounds: the folder block on the Trade sounds tab, the Sound not found toast, the no file mark |
| `trade_sounds.<lang>.yml`    | the Trade sounds tab: entry and exit sounds per exchange      |
| `station.<lang>.yml`         | the Station tab (remote server login and host-key errors)     |
| `ai_access.<lang>.yml`       | the AI access page: AI applications on this computer, the choice between it and the Station |
| `station_mcp.<lang>.yml`     | Station HTTPS setup, AI permissions, consent and revocation  |

A new UI section → a new area file in every language folder; we name the key `<area>.<...>` (dot as the separator).

## Adding a key

Write the same key, in every language folder, inside that area's file. The
contract below is what used to be "a missing translation is visible side by
side". It fails when a language is missing the key, has an extra key, or
names a different `%{var}`:

```
cargo test -p moon-ui-contract --test theme_contract locales
```

## Adding a language

Add `locales/<code>/`, copy each English area file to
`<area>.<code>.yml` (the stem must end in `.<code>`), add a `Language`
variant whose code is that folder name (`crates/moon-core/src/config/lang.rs`,
including `Language::ALL`), add the language to the Telegram crate's split
dictionaries in `crates/moon-tg/src/i18n.rs` (a `mod <code>` with its own
`i18n!("../../locales/<code>")`, plus its arm in `for_locale` and its entry in
`available_locales`; without the module and its arm the bot's lookups fall
back to English), then
re-run the contract test above and `cargo test -p moon-tg i18n::`.

## House words (the same as on moonbot.pro)

The terminal speaks with the words of the Moonbot site, so a trader reading both meets one
vocabulary. Every new or rewritten value follows them:

- **es** — the reader is addressed as «tú», never «usted»: «Pulsa», «Elige», «tu núcleo»,
  «puedes». Third-person «su» about a core, an order or a strategy stays. An exchange is
  «el exchange», plural «los exchanges», never «bolsa». The core is «núcleo».
- **zh** — the core is «内核», never «核心»; an exchange is «交易所».
- **pt** — an exchange is «a corretora», so the exchange filter offers «Todas».
- **vi** — call the Moonbot core «core», as in the Core Status panel, throughout the terminal and Telegram.

Labels quoted from Moonbot Classic itself (its Moon Proto window, its expert settings) stay exactly
as it writes them, whatever this list says.

## Moonbot, Moonbot core and Moonbot Classic

Three things share the name. Every value says which one it means, the same one in all eight languages:

| What the text means | Written |
|---|---|
| the old program with windows of its own: its tabs and buttons, its default hotkeys, its settings to import, its clipboard formats, "as in …" | **Moonbot Classic** |
| the trading engine the terminal connects to, on Linux or Windows, its version included | **Moonbot core** («ядро Moonbot»), or just the core |
| the company and what it runs: the user agreement, the demo account, the server, the common streamer, the signature on an installer | **Moonbot** |

- The test for a sentence: suppose this terminal itself were called Moonbot. If "as in Moonbot" would
  then point at the terminal, it has to say Moonbot Classic.
- `Moonbot Classic` is written in Latin, never translated or declined; Turkish puts its suffix after an
  apostrophe by the last word: `Moonbot Classic'te`.
- `MBC` is its short form for a badge, a table cell or a narrow button, where the full name does not
  fit. A sentence always uses the full name.
- File, build and service names keep their own spelling: `MoonBot.exe`, `MoonBot-F8`, `@TMoonBot`.

## Deliberately NOT translated

Industry standard / tech metrics we leave as they are in every language:

    BUY · SELL · Cancel Buy · PANIC SELL · LONG · SHORT · ON · OFF · Live
    Spot · Futures · Quarterly (market kinds in exchange names)
    Size · Sell · SL · TP · Lev · TS · VStop · Buy · Fill · Strat · Host · Port
    USDT eq. in the Size, USDT eq. caption — a technical equivalent label
    PRO · FREE (plan names)
    Moonbot Classic · MBC (the old program with windows of its own; see the section above)
    Hotkeys (the tab label in expert core settings — labelled the same in Moonbot Classic itself)
    Copy to ClipBoard · Paste (the Settings transfer buttons — in Moonbot Classic they are Latin in every language)
    HMAC · RSA · @MBOnlineBot · RU/EN/ES (the Login tab of expert settings — the same in Moonbot Classic)
    Remote · System (section headings of the Special tab — in Moonbot Classic Latin in every language)
    Orders Controls · Fixed Order Sizes · Fixed Sell Prices · Manual strategies (inner Hotkeys tabs — the same in Moonbot Classic)
    Max Orders · Listen UDP port · UDP Commands Port/Pass · Control VDS IP (Special labels — the same in Moonbot Classic)
    Add @TMoonBot to your channel · Generate PIN code · Reset channel · Cancel buys · Apply (Special buttons — the same in Moonbot Classic)
    RTT · MTU (network abbreviations in core-start telemetry)
    POC · VAH · VAL (volume-profile abbreviations on auto-figure lines and in their editor)
    ATH · ATL (the all-time high and low on auto-figure lines)
    Max/Min (the high and the low of a period, in the name of an auto-figure row)
    UTC (the time standard the auto-figure calendar periods are cut in)
    the status-bar metrics line (ticks / book / UI FPS / present / CPU / RAM)
    technical Report columns: ID · TaskID · ExOrderID · Strat · BaseCur · Sell set
    three-letter city codes in the header clock (WAW · NYC · TYO …) — they are like tickers;
    the city NAMES themselves we do translate, they live in `city.<lang>.yml`

Two lists beside the dictionaries keep this honest, both checked by
`crates/moon-ui-gpui/tests/theme_contract/translations.rs`:

- `same-as-english.txt`: every key whose value equals English in some language. Its first section is
  the likely gaps, translated elsewhere and English here; its second is English everywhere.
- `literal-ui-text.txt`: every string written straight into a label or a tooltip, without `t!`.

A new case fails the test until it is translated or listed, and a translated one fails until its line
goes, so the lists can only be worked through. The same test fails on a `t!` naming a key no dictionary
has, which would draw the key itself.

## Glyph icons on buttons (the rule for wiring `t!` up later)

Glyphs (`⚙ ▶ ⏸ ↩ + ■ 🔍 ▾`) we **do not store** in dictionary values — the dictionary holds only
clean translatable text. On a button the glyph is placed as a **separate segment** next to
the text, as the scale dropdown does with the `🔍` magnifier in
`crates/moon-ui-gpui/src/controls/scale.rs`:

```rust
MoonDropdown::new(dropdown_id)
    .segment(MoonButtonSegment::new("🔍").color(p.text_muted)) // glyph — not translated
    .segment(MoonButtonSegment::new(trigger_val).color(p.text))
```

Why: the icon is the same in every language, a translator cannot lose it, and the strings
in `locales/<lang>/<area>.<lang>.yml` stay clean. Real vector icons (`MoonButton::icon(path)` /
`leading_icon`/`trailing_icon`) have nothing to do with locale — they need not be touched.

Text and tooltips in every MoonUI component take `Into<SharedString>`, so
`t!("key")` is substituted directly: `.label()`, `.segment()`, `.text_segment()`,
`.tooltip()`, `MoonTooltipView::new()`, `MoonMenuItem::with_key(id, …)`,
`MoonDataTableColumn::new(id, …)`.

## Connection status (important)

The dictionaries are wired in `crates/moon-ui-gpui/src/main.rs` through:

```rust
rust_i18n::i18n!("../../locales", fallback = "en");
```

The Telegram crate (`moon-tg`) reads the same folders through its own
`i18n!`, one invocation per language in `crates/moon-tg/src/i18n.rs`, behind a
facade that dispatches by locale code.

In the terminal code use `rust_i18n::t`. Add new strings to the area file in
every language folder (`locales/<lang>/<area>.<lang>.yml`).
