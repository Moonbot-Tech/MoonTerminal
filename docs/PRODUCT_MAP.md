# MoonTerminal as a product — a feature map and a dictionary of users' words

For whoever answers user questions about the terminal — people and AI agents.
The document's job: quickly understand WHAT the user is asking about, and know what the terminal
HAS and what it does NOT. Truth about behaviour is always the code; the doc is navigation to it.
Grown with releases: a new
feature — a row in the map, a new user word — a row in the dictionary.

## How to find a feature by name

1. `locales/<lang>/*.yml` — all UI labels (`grep -rni "слово" locales/`). The same key is written in `ru`, `en`, `es`, `uk`, `tr`, `pt`, `vi`, and `zh`, so an English reader can grep any folder.
   Found a string — the key is next to it, and the code is grepped by that key. Files by area:
   shell, interface, settings, hotkeys, orders, report, problem_report (the Report a problem window), analytics,
   strategies, screener, news, connections, core_status, core_run,
   core_expert (the Core settings window; its shared `core_settings.*` keys sit in shell),
   core_move (a core moved onto a Linux server: steps and outcomes),
   core_cmds (a Linux core's server commands: the right-click menu, the login banner, the Core
   commands window and its results),
   connect_wizard (the connect wizard: a core on this computer, a new core, a move, a core by its
   key, Moonbot Classic for Windows),
   local_core (a core on this computer: its card in Settings, questions and failures),
   ai_access (the AI access page: AI applications on this computer, the choice between it and the
   Station), station_mcp (the Station's part of it: HTTPS setup, per-core AI permissions, consent and the
   change log), auto_figures (the chart's auto figures: the row popup and the row editor;
   `auto_figures_chart` — their captions, hover card and line menu on the chart), chart_cut (the
   tool that cuts a live chart piece), dialogs, crowd,
   assets, trade_window, station, telegram and telegram_*; also common, general, errors, tables,
   dock, workspace, city, import, update, core_update, storage, security, sounds, trade_sounds,
   lines, horizontal_ray, tick_volume, coin_bl_places, moon_streamer, key_change (changing a
   core's connection key), presets (the window preset picker), editor (the preset editor and its
   block settings), lite (control names), own_button (custom actions, targets and unavailable
   buttons), exchange_books (the Exchange books panel), tour (the newcomer tour and the
   Screener's), backtest_* (the Tuner's Backtest page: tapes, sets, conditions, files, downloads)
   and tape_download (a tape download's entry in the status bar).
2. The dictionary below — users' words that are not in the labels.
3. `docs/ARCHITECTURE.md` — chapters on the mechanics (Rendering, Data Path, manual
   trading, Core order, Classic/Auto, venue directory, editing strategies,
   Report replication, [problem reports](ARCHITECTURE.md#problem-reports), USDT valuation,
   backups, Telegram, windows, self-update).
4. Found nowhere — the feature most likely does not exist; but that is settled by the code,
   not by a miss in grep.

## Code map

- `crates/moon-core` — data and state: config, themes, report and
  analytics DBs, figures, venue, market/source (order books, ticks).
- `crates/moon-chart` — chart math and geometry (axes, view, order lines, figures, volumes); the
  drawing itself is `chartdx` in `moon-ui-gpui`.
- `crates/moon-report-model` — shared report model for chart history, Analytics and Automation.
  It decodes plain rows, applies clock corrections, resolves valuation and folds report statistics.
- `crates/moon-tape-model` — the Tuner's trade model: replays closed trades on recorded tape,
  compares the replay with the reported fills, and searches strategy settings; the terminal reads
  reports, ticks, quotes and candles and passes them in (`moon-core` re-exports its API).
- `crates/moon-backtest` — Moonbot's backtest library for the Tuner's Backtest page: installs,
  verifies and calls it on this computer, and runs strategies over the recorded tapes through it.
- `crates/moon-market-record` — recording, SQLite stores and public exchange fetches for trade
  tape, quotes and candles. It also exposes a recorder for headless consumers.
- `crates/moon-app` — rules the terminal and the Mini App share, without a window: which detect
  earns a card, how a manual order is sized and priced.
- `crates/moon-core-settings` — typed reading and editing of a core's own settings.
- `crates/moon-strategy-ops` — plans changes to strategy sets, submits them through MoonProto, transfers snapshots, and copies strategies between cores.
- `crates/moon-tg` — Telegram bot reports, navigation and Mini App routes,
  shared by the terminal and the station through `TgHost`; transport stays in
  `moon-core::telegram`.
- `crates/moon-ai` — AI access to the cores, run by a host: tools and their
  dispatch, owner consent, HTTPS and the OpenAI tunnel (the station's only; the terminal hosts
  local, read-only access), and the local channel with the `agent`
  command and the `mcp-stdio` server for AI clients on the same computer.
- `crates/moon-station` — headless server: report replication, order traces,
  trade tape and market-price recording, the strategy version archive (Account profile), optional
  Telegram bot/Mini App hosting, and an optional MCP service that lets an owner-approved AI client
  work with its cores. Its Windows build ships as `MoonBotAI.exe`, through which one local Moonbot
  Classic gives an AI client on the same computer those tools (`classic.rs`).
- `crates/moon-remote` — Linux server setup, station administration and a Linux core's
  server commands (`core_cmds`: find its service by its MoonProto port, control it; `egress`: bind
  its outgoing connections to one of the server's IPv4 addresses through systemd `NFTSet=` and an
  nftables table of its own) over SSH, used by the terminal and the `moon-remote` command-line tool.
- `crates/moon-ui-gpui` — panels and windows: chartdx (render state, shaders
  DX11/native/Metal, texts), panels/, settings/, analytics/, strategies/,
  chart_tabs/.
- `crates/moon-ui-contract` — source and shader checks in `crates/moon-ui-gpui/tests/`.
- MoonUI (separate repo Moonbot-Tech/MoonUI, pin in `Cargo.lock`) — base
  UI components: pickers, tables, popups.
- MoonProto (Moonbot-Tech/MoonProto) — Rust SDK for talking to the core: commands,
  subscriptions.

## Dictionary: what users' words mean

- **«Карта ордеров»** (“order map”) = an order-book heatmap over time, as in Bookmap (book
  walls in colour on history). There is no such feature. #489 was closed: that reading was
  not the request. The real ask is #496, Moonbot Classic's HMap — large-trade dots under the
  bottom volumes; it is closed, deferred until the chart gets indicator panes. Do not confuse
  either with the **order book on the chart** — that exists: cumulative bid/ask walls on the sides of
  the chart + thin lines of individual levels on top (colours and level lines: Settings →
  Theme and colors → Order book; drawn by the shaders, the same in DX11/native/Metal); per tab the
  book is shown or hidden, gets its width, and can instead be a price ladder — one row per
  price step (1, 2, 4, 10… ticks, picked by zoom so every row fits its text) with its volume
  and price (Chart graphics → Order book: Show the order book,
  Width, Book style: Bars/Ladder). The word “heatmap”
  in the code is only about Analytics (profit).
- **«Превью графиков»** (“chart previews”) = Moonbot Classic charts: small detect chart-cards
  that open into the main chart on click.
- **«Тики»** (“ticks”) — trade dots on the chart (buy/sell/liquidation); colours
  are baked as constants in the shaders, only size and opacity are configurable
  (#490). Per tab they can be crosses (the default) or bubbles — trades of one price and side
  within a merge window as one disc, sized against that market's own prints; liquidations keep
  their crosses (Chart graphics → Trade style).
- **«Вспышка» / «моргание»** (“flash” / “blink”) — the pulse frame of a chart that arrived on a tab
  from a detect (3 pulses, colour — the theme accent; turned off in the tab setting).
- **«Каптионы» / подписи** (“Captions”) — caption modules around the chart (background deltas,
  funding, rate, Session counter, countdown to candle close…): their own editor,
  layout on two axes, per-tab setting.
- **«Реплей» / «окно сделки»** (“replay” / “Trade window”) — viewing a closed trade: candle context
  6h before entry / 2h after exit, tick detail around the position,
  history from the core's archives, Last and Mark lines from the market-list prices the terminal
  (or its station) recorded around the trade; when none of that holds the trade's own prints, the
  core's saved chart of the deal (Moonbot core 7.73 N12).
- **«Супер-растяжка»** (“super stretch”) — Moonbot Classic's Ctrl+Shift+wheel zooms time down to
  0.6 seconds, its own floor there (#1345). Plain wheel and Ctrl+wheel still stop at 30 seconds.
  The super-zoom hotkeys use that same 0.6-second floor and are unbound by default (#493).
  Stretched below a few seconds, the time axis steps in milliseconds (500 ms down to 10 ms):
  a whole second keeps its full clock, the marks between print only `.mmm`, and the cursor
  time carries milliseconds as soon as the axis does.
- **«Фигуры»** (“Figures”) — drawing: Segment, Ray, Rectangle, Triangle,
  “Position”, two kinds of Fibonacci (including Moonbot Classic's), fills, line styles,
  Ctrl+Z, magnet on Ctrl, figure alerts with sound and flags. A Zone prints its width in
  percent at both lines, always, like Moonbot Classic's rectangle (#660).
- **«Автофигуры»** (“Auto figures”) — lines the chart finds by
  itself, not drawn by hand: levels, period high/low, sloped trend lines, squeezes (#1408), the
  volume profile's POC / VAH / VAL, round prices and formations (channels, triangles, flags,
  double tops). A level row states what ends a level: a close beyond it, or the first wick past it
  (then every turn price has not gone past since is one). High/low and the profile read a rolling window of the last 4 / 12 / 24 / 48 hours
  (24 by default) or a UTC calendar day or week; high/low also a UTC month, a UTC year and all
  history (ATH / ATL), read from daily candles topped up from the exchange, with today counted as
  it trades; all history only once the exchange's archive is known to reach the listing. Not the user's Figures: nothing is saved to the
  figure store unless a line is pinned as a figure.
- **«Линейка %»** (“percent ruler”) — Shift + left drag on the chart plot shows the move in
  percent, how long it took and the Bv/Sv traded over the stretch; release and nothing is
  left behind (#485). The modifier is set in Hotkeys → Chart; the order book keeps its own
  Shift gesture (Move Open).
- **«Флешки»** (“screenshot dumps”) — batches of screenshots with bugs and UX complaints from Kostya
  (@kostmain), a genre of the project chat; after each — a wave of fixes.

## Feature map by area

**Report a problem** opens a separate window from the status bar, the report hotkey,
a trade, an order's menu or a core fault. Add a description, choose the covered pictures
and preview the Russian text file with its recent logs. Copy the files and paste them
into chat yourself. On Linux, show the file and drag it into chat. Nothing is sent automatically.
After a crash or a freeze that lasted until the process stopped, the next launch offers
the report once, without a picture. A picture taken now shows the new session.
Manual reports include the last crash for 24 hours, even after the window was closed.

**Workspaces**: Classic and Auto (AUTO mode — an overview of Auto cores:
core rail grouped by exchange and, when switched on, by server above that, their own panels,
problem cores highlighted); a core can be shown in both modes or in one (Settings → Connections →
the core → Advanced → Visible in mode). When a newly added core makes a MANUAL group two active cores, the
terminal offers to switch that group's window to AUTO.

**Window presets** open from the preset name beside MANUAL/AUTO in the header. A preset
can hold the panel layout, chart tabs and their views, table columns, detect cards and visible
controls. Each MANUAL window picks its own preset, including Classic, Arbitrage or Scalping.
AUTO windows share one selection and start with Autopilot. The terminal remembers changes under
the active preset. Reset restores what that preset defines. Built-in presets leave table columns
and detect cards alone. Save as… creates a personal copy. Import and Export carry a preset in a
file. Presets can also show Coins (the coins of the chart core's exchange), BTC/ETH (a mini
chart) and a one-line Detects strip. In MANUAL the "+" after the last bottom tab adds any ordinary panel the window does not show (Orders,
Assets, Report, Figures, News, Core status, Log), and a right click on such a tab removes it.

**Preset editor** opens from Edit on the current preset or New preset in the picker. Start with
the current window or an empty layout. Drag a block to split a slot or make a tab, or add a copy
for a second view. The library stores custom tiles and action buttons for reuse across presets.
Arrange controls in rows or in a button panel. Windows lets you place additional windows on
your monitors. Appearance sets a theme and scale for the preset.
Cancel discards the draft. Done remembers changes to a built-in preset or updates a personal
one. Save as creates a personal copy. In AUTO the core rail stays on the left.
Drag its divider to set the width. The main chart can move or go, and every MANUAL block is
available. Done updates all AUTO windows. Each keeps its own selected core and open tabs where
they still exist.

**Exchange books**: order books of the coin on Main, or on another chart tab of its only
chart, of the comparison's lead or of the chart the pointer last rested on, from other markets — one column
per exchange and market type (spot, futures) where a core shown in this window trades that coin in
the same quote currency; an exchange gets no column while the window's active chart tab already draws
its book of that coin, Main's chart or any other; docked beside the chart, the rows line up with its
prices; as a ladder or as depth; the gear picks the exchanges and their
order. A click places an order on that exchange's core with the gestures of the chart's own book. The New
Long and New Short keys place a limit order on the exchange and row under the pointer, and nothing
while the pointer is on the panel but off a row. A
market that only this group's AUTO cores trade gets a column too, marked with an eye: it is for
viewing and takes no orders. Add the panel in the preset editor. In MANUAL it also comes with
the Arbitrage and Scalping presets or from Settings → Theme and colors → Open "Exchange books".

**Header**: MANUAL/AUTO mode, the active core, the Real/Emulator badge, balance,
the manual strategy (the MS toggle, its picker and quick buttons, its Buy/Sell percentages and SL/TS,
or the name of the hook that runs its exits), BTC rate and deltas, the clock with
city picker (the whole terminal lives in the chosen zone), Sleep mode on a
schedule. Second row — order size, leverage, MAX, SL/TP, sell
percentages. On narrow windows extra controls fold into More. Choose Edit in the preset picker
to move or remove buttons, or bring them back from the side panel. Select the size or sell
strip to change the number of buttons. A new profile opens in MANUAL on Classic.
Button tour in the picker replays up to ten steps and skips controls outside the current view.
The tour starts after the first-run connection wizard unless "Don't show again" is ticked.

**Chart**: tick trail + candles with TF (the timeframes and the drawing tools are buttons in the
chart header, in detached windows too; short of room the tools fold into one picker, then the
timeframes into the candles button, then the picker shows the mark alone), history is pulled from the core's
archives, a “trades only” zone, the order book on the sides (walls + level lines,
or a price ladder per tab, its large levels in a colour of their own; shown or hidden and sized
per tab), trades as crosses or bubbles per tab,
volumes at the bottom (in quote currency), horizontal volumes by price beside the
plot (Moonbot Classic's HVol), bought/sold volume by the chart,
volume measure around the cursor, the crosshair's values (armed order size, book depth,
percent from the best price) each placed or hidden per tab, auto figures (levels, period
high/low, trend lines, squeezes, volume profile, round prices and formations found on the candles
and the core's 5-minute ring — a table of rows per kind of chart tab from a button on the tab
strip, each row its detector, timeframe, how many lines to keep and their look, captions and event
marks, one opacity for the block; captions show on hover by default, period high/low captions
always; by default the lines answer the mouse only while Ctrl (Command on macOS) is held (a
per-kind switch in the popup; without it a right-drag passes through them), a line hovered with
Ctrl shows its card, its
right-click menu pins it as a figure, hides it or opens its row; an eye in
the chart's captions shows or hides the auto figures on that coin until the coin changes; on by default on Main, shipped
switched off on the other kinds; Main's list is one for the chart and the Screener, each row with two
marks — on the chart, and the coins in the Screener's Levels tab picked by it: the "Levels" rows choose
the coins, other marked rows are only drawn in the cells —, and the same popup
opens from both, with an opacity of each place's own; the master switch is the chart's alone), liquidation count, news marks (gems by
tags, Ctrl-hover card), own-trade markers, chart stacks/columns,
detach into separate windows, chart screenshot to the clipboard (with the header baked in), favourite
coins and a temporary coin ban (as in Moonbot Classic), coin search with tabs, where a coin is blacklisted
(coin menu: every core's global, temporary and strategy blacklists, each lifted in one click).

**Detects**: cards with configurable badges (own colours — a shared HEX history,
see Other), the fired strategy's name, per-tab feed limit,
AddToChart detects, the feed's charts opened on Main behind the chart on screen (a per-tab
switch, with its own limit),
sounds; the core colour (from Connections) paints the list rows.

**Manual trading**: the window group shares the visible Size/TP/SL — the order goes out
exactly with the visible parameters; SYNC mode across several cores; Moonbot Classic
gestures and hotkeys (split, sells-to-zone, shift orders by %, bulk move to
click price, HotKey figure switcher); Panic Sell; hedge checkbox; per-coin
exchange limits (money minimum, order and leverage ceiling); the manual
strategy is owned by the core (MS/Hook popups, Moonbot Classic's stop rule). With a MoonBot 7.73 core:
Force cancel of a stuck order from the order menu (N2), Cancel entries on exchange in the core
settings popup (N1), and the chart shows the core's correction of a manual entry price that hit
an exchange limit (N2); older cores show the controls disabled with the version they need.

**Report**: a full local replica of every core's report DB (checkpoint +
live-row map + catch-up frontier, survives drops and restarts mid-download; the
status bar shows a running download), USDT valuation at trade time
(two modes, COIN-M in BTC), filters on everything, multi-select of rows, marking
deleted, comments, the core log for a trade, all trades of one strategy in their own Report
window (from the coin menu).

**Analytics**: KPI summary, profit calendar (year in GitHub style / month),
live Profit Monitor (by cores/groups, start/stop cores right
from the table; a calendar button switches it to a month by days for the same cores —
period total on top, newest day first, arrows step through months — read from the same totals as
the Telegram bot's Days report), Tuner: “what-if” on report fields, Beam search over combinations,
By coin and By time axes (heatmap sliders for week/day/hour), an Entry/Exit
axis that replays every closed trade on its recorded tape of prints and searches
the strategy's entry and exit fields (MoonShot corridor, MoonHook take, sell line,
SellByCustomEMA formula thresholds, stops, delta modifiers) on the trades the model reproduces, a check
on held-out data, writing thresholds back into the core's strategy (optionally recounted only on
request, for the selected strategies alone), and a Backtest axis: Moonbot's own backtest runs the
whole strategy over the recorded tapes of a period, whoever traded on them, as it stands and as
V1, coin by coin and tape by tape on a chart and in total, over saved sets of tapes (conditions and
hand-picked collections), and searches any field of it (the library downloads
itself when the page is first opened); a set can be downloaded from the exchanges that give past trades,
keeping everything or only the pieces that meet conditions on price and volume, in the background
and with its progress in the status bar; the sets unfold into a table with what each collection
weighs and what deleting it frees, where pieces are picked out by the same conditions and tapes
nobody needs are cleaned; history of
strategy versions with each version's profit (a station with the Account profile keeps the archive
too and exchanges it with its terminals on its own, so a fresh terminal gets the whole history); a
strategy-name mask everywhere.

**Strategies**: a tree with file-manager operations, order and folders —
as on the core, human labels under the core's field names (on by
default), editing a field = the core confirms it actually applied,
filter by exchange, copy between cores, copy a settings section between strategies (as
Moonbot Classic's chapter text, so it pastes both ways with its editor), deleting empty folders in bulk (the selected ones, or
in every visible core; folders holding strategies are left alone).

**Core status**: grouping by servers/IP, live CPU/RAM/ping charts
(client↔core and core→exchange), alerts with thresholds/history/sound and marks
on the trading chart, the Problems tab (core diagnostics + actions),
“why the core will not connect”, API-key expiry, API-request quota,
core updates from the terminal (multi-select, a named build).

**Connections**: a core = key + address, core colour, MoonProto transport mode
per-core (a hint for “the one that works” from the user's bots' experience),
servers.enc bound to the machine, moved with a password. For a local or server install and for a
move, the connect wizard offers the stable core (recommended) or the latest test core, regardless
of the terminal version. Each new attempt starts on stable, including demo and archive installs.
On Windows a running core without a saved connection can be resumed separately when its demo
mode matches. The connect wizard can put a core on this computer (Demo mode by
default) as a service of the system that starts with the computer and keeps working when the
terminal is closed, behind one administrator's password prompt; on Windows through Moonbot's own
signed installer, after which the exchange and its keys are given to the core as on a server. Its
card shows whether it runs and starts, stops or deletes it. While such a core is set up, the
terminal has an icon in the notification area: its hover text says whether each core runs, its menu
opens the terminal, starts or stops a core and quits. Closing the terminal while such a core runs
leaves the terminal in that icon instead of quitting, where the desktop shows tray icons. On Linux it is installed exactly as on a server, from the published Linux package, and
needs x86-64, glibc 2.38 or newer, systemd and pkexec; on another computer the wizard's card stays,
cannot be picked and says why before anything is downloaded. There is no core for macOS. On the way to any new core the wizard offers to connect
an AI application found on this computer. The wizard also installs a new core
on a rented Linux server — optionally in Demo mode: Moonbot's demo account in the emulator, no
exchange keys of the user's needed, keys can be added later; or from a settings archive saved in
Moonbot Classic, which brings a core back onto a reinstalled server at its old address and port and reuses
the core's row when the key matches — moves a core onto one, or connects
a running Linux core over SSH by selecting its instance, or an existing Moonbot core by its key, step by step (port, Moon Proto window, key).
Before a new core is installed the wizard names the cores already running on that server, and a typed exchange API key
that one of them uses goes to the new core only after the user ticks that this is wanted (the key inside a settings archive or an
RSA package cannot be read beforehand, so there it only warns). A new core's
install or a move offers to turn off the server's password login (ticked by default) — behind
a password login it first puts this terminal's key on the server and checks it, and server
commands then log in with that key. A core on a Linux server (a
non-loopback literal IPv4 address) has server commands on its right-click menu: status, retry the
exchange login, log, restart/stop/start its service, its outgoing IP (which of the server's
addresses it reaches the exchange from; systemd 255+, picked as well on the new-core check screen
and typed on the move's server step), and — for any core that has its command line (`mb`),
whoever installed it, MoonTerminal or Moonbot's own installer — change exchange (the core's row
follows the connection key the new exchange hands back), API keys (the page names the public key in
use), show or change the connection key, MoonProto address (the new port is let through ufw; a rule
the terminal did not make stays), update; without a server
login the menu offers to add one; when the server's status reports a failed exchange login, the
core's card shows a banner with Retry. The connection key of any connected core is changed
from its card: the terminal makes the new key and keeps the old one until the core accepts it.

**Other**: Screener (a window of tabs that reopens on the last one picked, a tab behind another following
no data until it is shown; the gear beside the tabs holds what concerns the whole window: whether
the selection is remembered, which four timeframes the preview shows at once and whether it shows its
figures, and what a click on a coin opens: that coin alone on Main, the default, or a comparison tab — its
futures and spot on the same exchange, every connected exchange, or the ticked ones, always among
the cores of the clicked core's group — and whether a name in the coin table opens its coin with one
click, the default, or with a double one. Each tab keeps its controls in one row under the tabs. The Coins tab is the table of every market; its `24h Move`
column says where the last 24 hours took the price, with the sign, and by what way: up, down, flat,
up and back, down and back; it stays empty until the core's candles reach a day back. Beside the table
stands the preview of the coin chosen in it, behind the Preview switch of that row (on as shipped):
the Levels tab's own cell with its lines, bell, ruler and Ctrl captions, on one timeframe (1h as
shipped) or on four at once (1m, 5m, 15m and 1h until the gear says otherwise), opened on the last 200 bars with room right of the price; under the charts stand the coin's correlation with
BTC of its own exchange over 24 hours, by five-minute moves, and its turnover of the last minute. A
click on a row chooses its coin, and so do the arrow keys and the preview's back and next buttons, in
the order the table shows; the row is highlighted, the last chosen coin is remembered, and a coin that
leaves the filter stays in the preview. A click on the coin's name or a double click on the row opens
it on a chart, as without the preview; the room right of the name is the row's. With the gear's tick for
a double click one click on the name chooses the coin like the rest of the row, unless neither the
preview nor the news is on screen. Under the table are the coin's five newest news, behind
the News switch beside the other (on as shipped); either works without the other, and with both off a
click on a row chooses nothing. Both splitters are dragged and remembered: the preview keeps its width
and the news their height when the window is resized, maximised, closed and opened again; a window with
no room for the table and the preview goes without the preview. A yellow bell stands after the name of a
coin an alert stands on, wherever on its exchange it was placed. A short tour walks through these controls by itself the first time the
window opens, and again from the «?» beside the window's gear. The Levels tab is a grid of mini charts of the coins
nearest to a level: every market of the connected exchanges, or of one, over the minimum 24-hour
turnover of its exchange in USD (the popup below), delivery contracts aside, ranked once a minute by the distance to its nearest
horizontal level in ATRs (a level touched once stands farther back), of the auto-figure rows marked for
picking coins; the other marked rows are drawn in the cell and rank a coin only when no level row is marked, or by turnover, or by the 24-hour or 1-hour range; with no such row the tab says over the grid that the coins go by turnover; the coins are the
N most volatile over 24 hours (50 as shipped, over a floor of $5M a day; 0 for all), or only those with a line that shows a chosen event now — a
breakout, a false break, a squeeze — on the timeframe the event is on, its line emphasised and named
in the cell, the coin gone from the grid once the event is over, and an empty grid saying why; a coin
once however many
exchanges list it, a chart keeping its cell while the coin still ranks close, the whole grid laid out
anew in the ranking's order once a filter, the order, the timeframe, the grid or what coins are
picked by is changed; timeframe Auto (each
coin on the one its level is nearest on), 1m, 5m, 15m, 1h or 4h, a thousand bars of each; the nearest level stands out, the cell's
head shows the 24-hour change and the distance in percent and ATR; the wheel zooms, a drag pans, a
click opens the coin on the cell's timeframe, in the preview too; the bell, pressed in any cell, makes the next click on any chart an alert at that
price (Esc or the bell again cancels), a drag on its line moves it, the cross at the line's right end
deletes it, a right click does the same and sets one at the nearest level too, the ruler's modifier measures while it is dragged, and the "%" beside the bell makes the next drag on any
chart a measurement that stays until the next press; candles come from the local cache, minutes from the trades in memory too, and
what is missing from the exchange, once per coin and timeframe: for the charts at once, for the coins
the grid chooses from one request after another while the tab is on screen, for the 100 most volatile
at most and never when it chooses from all; 2x2 to 6x4 charts, fewer where the window has no room. All of
it is set in the tab's own row, turnover bars and the auto-figures button included; as shipped
coins are picked by the levels no wick has gone past since, over 1000 candles, with trend lines and the highs and lows
of 24 hours, the week, the month, the year and all history drawn beside them; a level is gone the moment price goes past it. The Coins tab is the market table: deltas in Moonbot Classic ranges,
the coin menu on a row's market, a multi-core
selector with exchange rows and saved core groups — with more than one core selected, one row
per market per exchange, its Core cell naming how many of the selected cores it covers, each
one's leverage and PnL on hover, orders, position and PnL summed and leverage shown as a range
when the cores differ; "One row per core" in the column menu lists every core's line instead, and
is remembered —, a Coin column that names one coin the same way
on every exchange and is searched by the Market box, Exchange and Type columns, and a Listed
column — `Both`, `Spot`, `Fut` or `?` in the cell, Moonbot Classic's `Both`, `Spot Only`,
`Futures Only` in its filter — saying whether the coin trades on both
market kinds of that exchange, read from the arbitrage stream and the catalogs of connected
cores, with `…` for the first minute after a core connects, while the answer is still on its
way; the control row's Filters menu holds the Type and Listed multi-select lists as two sections, its
button reading "Filters: N" while N of them narrow the table and its tooltip naming each one's value,
all for that window only — unless "Remember selection" in the gear (off by default) keeps the row's
sources, Type, Listed and Market for the next window and across a restart; a ticked core that is
away keeps its tick, and the table says so when none of the ticked ones is there; the minimum
24-hour volume is a button on both tabs, opening the same popup: a line per connected exchange with a
slider that snaps to its marks (none, 100k … 1b) and a field for any number (`500k`, `1.5m`, empty for
none), one more line for cores whose exchange has no name, and a lock. Closed, as shipped, it gives every
edit to all the exchanges; open, each keeps its own number, and closing it gives all the one set last.
The numbers and the lock rule both tabs, are always remembered, and an exchange that is away keeps its
own; until the first edit each tab goes by the number it had (1m on Coins, $5M on Levels, or the one
stored before), and the button shows the common number, or the least of the connected exchanges' and `≠` (`>500k ≠`), the numbers
by name in its tooltip, and drops its own name in a window with no room for the captions of the row; the
Coins tab compares in the quote currency of the market, the Levels tab in USD; the Market
box names itself by placeholder and tooltip, the coin count ellipsizes first in a narrow window,
and the window goes as narrow as the row needs, with the
columns stretched to whatever width it has, and never drawn narrower than their values, the table
scrolling sideways instead; 24h Move puts the way of the day before the number — `↑` rose, `↓` fell,
`↑↓` rose and came back, `↓↑` fell and came back, `↔` hardly moved, as its header's tooltip says —; Default view in the column menu restores the shipped
sort and eight columns, and the minimum volume while it was never edited in the popup — Market, Core, Vol., 1m vol, 24h Delta, 24h Move, Leverage and
PnL; a trader who had the Screener before they became the default keeps his own), the news panel
(per-core feed, tag filters, jump to a coin), Log (core lines, addresses
redacted; for a core on a Linux server the terminal can enter, its whole trading log for a
chosen day pulled into the file list beside the live copy, which holds only the hours the terminal
was connected; a file larger than the view walked a screen at a time or straight to a time of day;
the Report's trade log reads a pulled day too), Assets (wallets by exchange, futures positions with
their PnL — coin-margined contracts valued in USD —, each coin's free amount and open-order count,
spot Market Sell, a Binance spot core's dust to BNB), Crowd
(crowd stats on empty Main, a “loud coin” as a detect), its own
Telegram bot (reports to chat by exchanges, cores or core groups, navigation, per-core rights,
Mini App with a live chart of any coin and tick charts of a closed trade or open position), hotkeys
(keyboard + mouse on every action, conflicts highlighted), themes
(Light/Graphite/Dark/Obsidian + editor), a single colour picker (one palette
everywhere — cores, strategies, lines, figures, badges, news tags; a custom HEX
is remembered app-wide, last 20, the grid scrolls),
locales ru/en/es/uk/tr/pt/vi/zh, self-update
(a check every 15 min, no restart), Settings and strategy backups
(`backups/`, daily), "Data by core" in Settings → Storage (whose reports,
strategies, traces and warnings the databases hold — deleted connections
included — on the Connections tree; delete them per core, a connected core's
reports download again), one instance per install folder, FireTest
(`chart-smoke`) — the built-in chart bench.

**AI access**: Settings → Connections → AI access. One switch lets AI applications on this computer
read the cores while MoonTerminal is open; reading only, trading and settings stay with the user. The
page lists the applications it finds (Claude Desktop, Claude Code, ChatGPT / Codex, Gemini, Grok
Build, Cursor, VS Code, LM Studio) with Connect, what is left to do in each and when it last read the
cores; any other one is connected by hand with the text, path and command under "Another
application". Single cores can be kept from AI under "AI sees all cores". With a Station set up the
page starts with a choice, through the Station or through this computer, never both; switching to this
computer revokes the Station's AI clients and happens only once the Station has confirmed it.
With read access alone, here or through the Station, an AI application can also backtest saved
strategies and variants of them over the recorded tapes; nothing in the core changes.

**AI access through the Station**: the same page, with "Through the Station" chosen, sets up trusted
HTTPS on the server and gives the address to paste into Claude as an MCP connector. ChatGPT does not connect to a server by
IP address, so it has its own ChatGPT box: the owner creates a tunnel and a key with the Tunnels
permission in OpenAI Platform, pastes both there and presses Connect ChatGPT; the station then
reaches OpenAI through its built-in tunnel client with no open port, and the box shows whether the
tunnel is online or why not. In ChatGPT the owner adds a custom MCP server with Connection: Tunnel
and no authentication; the first tool call shows a code in the chat, which the owner enters on this
page like any other. The owner approves each
client with the code from its authorization page and grants access per core — read on every
selected core, strategies, trading and settings on the cores ticked; a client's permissions change
from its card, access is revoked per client or all at once, and the change log records every
applied action and every permission change made from a client's card (reads show only as the last
contact time).

An AI client running on the station's own server needs neither HTTPS nor a code: with
`[local_agent]` in `station.toml`, `moon-station mcp-stdio` gives the named Linux user the same tools
over stdio, and `moon-station agent` gives them to scripts (`docs/STATION_LOCAL_AGENT.md`).

**Your own sounds**: the `sounds/` folder next to the exe (on macOS — in the data directory),
drop a `.wav` — it appears in every sound list (strategies, trade
sounds, core alerts, alerts); the “Your own sounds” block on the Trade sounds tab
shows the folder, what loaded, own numbers and what was rejected (PCM
WAV only), the “Open folder”/“Rescan” buttons; the exchange table on that tab
scrolls on its own, the block is pinned to the bottom. A file named like a built-in sound
(`ding1.wav`) replaces it. In the core's settings sounds are stored by NUMBER: 1–18 —
built-ins in Moonbot Classic order, an own number is claimed by the file name
`19_MySound.wav` (the number is pinned to the file, adding other files does not
move it); a file without a number cannot be picked in the core's settings; a taken/reserved
number and a taken name are rejected with a reason. There is no sync with the core and there
will not be: the core does not play the sound, files do not go to it; a strategy with
a sound name that is not in the folder plays `ding1` and shows a toast with the name —
the same for a number nobody holds, and for a deleted file. Silence is
only by an explicit Silent/`NONE`.

## Known gaps (frequently requested)

Moonbot Classic's HMap — large trades under the volume bars (#496, deferred). A Bookmap-style
order-book heatmap is also absent; #489 was
closed because that description was the wrong ask. Before
answering the user “no” or “yes” — check the open issues and the code:
the list grows, and something on it may already have been done.
