<p align="center">
  <a href="https://moonbot.pro/?utm_source=github&amp;utm_medium=social&amp;utm_campaign=organic&amp;utm_content=moonterminal_logo">
    <img src="assets/moonbot-logo-full.svg" alt="Moonbot" height="44">
  </a>
</p>

<h1 align="center">MoonTerminal</h1>

<p align="center">
  <b>Cross-platform desktop trading terminal for the Moonbot core</b><br>
  GPU-rendered charts · live MoonProto feed · Windows · macOS · Linux
</p>

<p align="center">
  <a href="https://github.com/Moonbot-Tech/MoonTerminal/actions/workflows/build.yml"><img src="https://github.com/Moonbot-Tech/MoonTerminal/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="https://github.com/Moonbot-Tech/MoonTerminal/releases"><img src="https://img.shields.io/github/v/release/Moonbot-Tech/MoonTerminal?label=release&color=4C6EF5" alt="Release"></a>
  <img src="https://img.shields.io/badge/status-in%20development-F59E0B" alt="Status: in development">
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-4C6EF5" alt="Platforms">
  <img src="https://img.shields.io/badge/built%20with-Rust-DEA584?logo=rust&logoColor=white" alt="Built with Rust">
  <img src="https://img.shields.io/badge/GPU-DX11%20%C2%B7%20Metal%20%C2%B7%20wgpu-8B5CF6" alt="GPU backends">
</p>

<p align="center">
  <a href="README.ru.md">Русский</a> · <b>English</b>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#build">Build</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#where-updates-come-from">Updates</a> ·
  <a href="#documentation">Documentation</a>
</p>

<p align="center">
  <a href="https://moonterminal.pro/?utm_source=github&amp;utm_medium=social&amp;utm_campaign=organic&amp;utm_content=moonterminal_site"><b>moonterminal.pro</b></a> — downloads, the user guide and FAQ in eight languages ·
  <a href="https://moonbot-tech.github.io/MoonTerminal/">Interface tour</a>
</p>

MoonTerminal is a desktop shell for Windows, macOS and Linux for controlling **[Moonbot](https://moonbot.pro/?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_readme)** cores: charts, orders, reports and strategies in one window. The terminal does not trade by itself: it connects to a Moonbot core with a key. The source code is public on GitHub. It is not affiliated with moonterminal.io or with third-party Telegram trading bots under similar names.

MoonStation, the server component of MoonTerminal, includes a built-in MCP server. Connect Codex, Claude or ChatGPT to read reports and logs from your Moonbot trading cores. In **Settings → AI access**, choose which cores to share and whether the assistant can manage strategies, trade or change settings on each one. Without a Station, MoonTerminal itself lets AI applications on the same computer read your cores while it is open. [Connect an AI assistant to your Station](https://github.com/Moonbot-Tech/MoonDoc/blob/main/reference/station-mcp-guide.md#connection-and-permissions) · [Market diagnostics](docs/STATION_MARKET_READS.md)

> **Work in progress.** This is the active development workspace for the terminal — a GPUI shell, MoonUI integration, the MoonProto live feed, per-platform GPU chart rendering, and debug tooling. It is not a finished, packaged product yet.

<p align="center">
  <img src="assets/img/screenshot-main.png" alt="MoonTerminal main window" width="900">
</p>

## Features

- **GPU-rendered charts** — an own-pass GPU renderer on every platform (DirectX 11 on Windows, Metal on macOS, native `wgpu` on Linux). No CPU readback, so live scroll and zoom stay smooth without repainting the whole window.
- **Live MoonProto feed** — event-driven market data through a waker-based backend loop. The visible chart pulls data on the frame tick instead of constant polling.
- **Trading panels** — orders and order editing, order book, reports, assets & wallets, a market screener, and a strategy tree for your Moonbot cores.
- **Order lines on chart** — live order lines are built from the current snapshot plus captured events, so short terminal statuses (`Cancel` / `Fail` / `Done`) are never dropped.
- **Detachable multi-window layout** — chart tabs and dock panels pop out into separate windows; dock and layout state persist between sessions.
- **Localized UI** — Russian, English, Spanish, Ukrainian, Turkish, Brazilian Portuguese, Vietnamese, and Simplified Chinese via `rust-i18n`.
- **Encrypted configuration** — server credentials are stored through the OS secure storage / keyring (Secret Service on Linux).
- **Desk-ready details** — alert sounds, coin icons, custom hotkeys and themes, plus a built-in `chart-smoke` FireTest probe that reports real chart bounds, native input, and CPU/GPU/RAM counters.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="assets/img/screenshot-charts.png" alt="Chart workspace"></td>
    <td width="50%"><img src="assets/img/screenshot-settings-connections.png" alt="Settings — connections / Moonbot cores"></td>
  </tr>
  <tr>
    <td align="center"><sub>Chart workspace — GPU-rendered candles, order book, order lines</sub></td>
    <td align="center"><sub>Settings → Connections — per-core connection setup</sub></td>
  </tr>
</table>

## Architecture

MoonTerminal is a Rust virtual workspace built around a UI-agnostic core with the GPUI shell on top.

| Crate | Responsibility |
|---|---|
| [`moon-core`](crates/moon-core) | UI-agnostic kernel — connections, config, sessions, market state, reports. |
| [`moon-core-settings`](crates/moon-core-settings) | MoonProto settings projections, masked edits, and a per-core write sequencer. |
| [`moon-report-model`](crates/moon-report-model) | Report row decoding, valuation, filtering, and statistics over caller-supplied data. |
| [`moon-tape-model`](crates/moon-tape-model) | Trade replay, verification against reported executions, and strategy fitting from caller-supplied market data. |
| [`moon-backtest`](crates/moon-backtest) | Moonbot's closed backtest library — signed download, loading, and strategy runs over recorded tape. |
| [`moon-market-record`](crates/moon-market-record) | Trade tape, quotes, and candle recording and storage for the terminal, station, and headless consumers. |
| [`moon-strategy-ops`](crates/moon-strategy-ops) | Shared strategy-set planning, MoonProto submissions, snapshot transfer, and cross-core copies. |
| [`moon-app`](crates/moon-app) | GUI-free app rules — what the Detects feed takes in, and manual trading (order sizing and terms, exits, stops, Panic Sell); shared by the terminal's panels and the Mini App, which the terminal and the station both host. |
| [`moon-chart`](crates/moon-chart) | Chart math — time/price view, default scale, pan/zoom, axes (wgpu-free). |
| [`moon-tg`](crates/moon-tg) | Telegram bot and Mini App — shared by the desktop terminal and the station. |
| [`moon-ai`](crates/moon-ai) | AI access to the cores — tools, permissions, HTTPS, the OpenAI tunnel, and the local stdio server; hosted by the station and by the terminal. |
| [`moon-ui-gpui`](crates/moon-ui-gpui) | The `moonterminal` binary — GPUI shell, panels, debug tooling, chart integration. |
| [`moon-ui-contract`](crates/moon-ui-contract) | Checks UI sources and WGSL shaders without building the terminal. |
| [`moon-station`](crates/moon-station) | Headless server binary — report replica, order traces, and the trade tape, with no window. |
| [`moon-remote`](crates/moon-remote) | Prepares a Linux server for `moon-station` and installs or moves Moonbot cores onto Linux servers, over SSH from the terminal's machine. |
| [`Moonbot-Tech/MoonUI`](https://github.com/Moonbot-Tech/MoonUI) | External Git dependency — standalone GPUI runtime + Moon UI components. |

**Rendering.** The chart draws through a dedicated GPU pass on top of MoonUI/GPUI — DX11/HLSL on Windows, Metal on macOS, the native GPUI `wgpu`/WGSL backend on Linux. The chart decides whether a frame is needed and prepares its data for that same frame, so the shell and order panels never repaint at live-scroll or mouse-move frequency.

**Data path.** MoonProto events arrive through an event sink with a waker; the backend loop wakes on real events and commands rather than a timer. The visible chart pulls market data on the frame tick, while a core-owned shared read-model serves the other consumers.

See the [architecture doc](docs/ARCHITECTURE.md) for the full picture.

## Build

### Clone

```bash
git clone https://github.com/Moonbot-Tech/MoonTerminal.git
cd MoonTerminal
```

### Windows

Requirements:

- Git
- Rust via `rustup`
- Visual Studio 2022 Build Tools with the C++ toolchain and Windows SDK
- Optional: `make`

```powershell
cargo build -p moon-ui-gpui --bin moonterminal --target x86_64-pc-windows-msvc
```

Debug executable:

```text
target\x86_64-pc-windows-msvc\debug\moonterminal.exe
```

### macOS

Requirements:

- Xcode or a working Metal toolchain
- Rust via `rustup`

```bash
cargo build -p moon-ui-gpui --bin moonterminal
```

For canonical Metal validation see the [macOS & Linux build guide](docs/MAC_LINUX_BUILD.md).

### Linux

Releases newer than `v0.66.0` carry the terminal for x86_64 Linux as one executable,
`MoonTerminal-linux-x86_64`. The
[macOS & Linux build guide](docs/MAC_LINUX_BUILD.md#linux) has the run-time packages it needs,
the Ubuntu/Debian build packages that CI installs in a bare container, and the Secret Service
setup the encrypted config needs in the user GUI/DBus session. To build it yourself, with the
build packages installed:

```bash
cargo build -p moon-ui-gpui --bin moonterminal
```

### Common commands

| Command | Purpose |
|---|---|
| `make run` | build and run the debug terminal |
| `make build` | debug build |
| `make release` | release build |
| `make check` | type check |
| `make fmt` | `cargo fmt` |
| `make clean` | clean `target` |
| `make update-moon-ui` | move the MoonUI pin in the committed `Cargo.lock` |
| `make update-moonproto` | move the MoonProto pin (its own deliberate commit) |
| `make update-all` | move EVERYTHING including the pinned forks — lifts the version freeze |

The Makefile selects the MSVC target on Windows and the native target on macOS/Linux.

## Configuration

Servers are configured in the application UI:

```text
Settings → Connections
```

Per-core connection setup — see the [Settings → Connections screenshot](#screenshots) above.

Runtime config lives next to the executable. Server credentials are stored in encrypted config using the OS secure storage / keyring where available. Local config files and logs are ignored by Git.

## Where updates come from

Every release is built and published by [GitHub Actions](https://github.com/Moonbot-Tech/MoonTerminal/actions/workflows/release.yml) in this repository, from the public source. Nobody uploads a binary by hand.

- A release is built only from a version tag that sits on `main`, and `main` changes only through a pull request. Each release page names the commit it was built from, and the build log is public.
- Publishing waits for a maintainer's approval in a protected `release` environment. Before the release goes public, the workflow compares the SHA-256 digests GitHub computed for the uploaded Windows, Linux and station files with the files it built.
- Releases are immutable: once published, neither the tag nor its files can be replaced.
- The built-in updater installs only from these releases. It ignores drafts, pre-releases and any release that is not immutable, downloads only from `github.com/Moonbot-Tech/MoonTerminal/releases/download/<tag>/`, and checks the file's size and SHA-256 against the digest GitHub published before it replaces anything. On a mismatch the installed version stays as it is. Nothing is installed until you click **Update to …**.

Windows SmartScreen warns about `MoonTerminal.exe` because the file is not code-signed yet. To check a downloaded file yourself, compare its hash with the `sha256:` value shown next to the file on the [release page](https://github.com/Moonbot-Tech/MoonTerminal/releases):

```powershell
Get-FileHash .\MoonTerminal.exe -Algorithm SHA256
```

## Documentation

| Guide | What's inside |
|---|---|
| [User guide](https://moonterminal.pro/?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_guide) | The website: downloads, the interface reference, the FAQ and the version history in eight languages |
| [Interface tour](https://moonbot-tech.github.io/MoonTerminal/) | Interactive tour: the main-window map, first connection, panels, hotkeys |
| [Architecture](docs/ARCHITECTURE.md) | Crates, per-platform GPU rendering, and the live data path |
| [MoonTerminal decision map](docs/DECISIONS.md) | [Start from a change](docs/DECISIONS.md#start-from-a-change) and follow its effects across orders, charts, reports and other clients |
| [Telegram chat reports](docs/TELEGRAM_REPORTS.md) | Pairing the bot, the report keyboard and views, notifications |
| [FireTest](docs/FIRETEST.md) | The built-in `chart-smoke` live probe |
| [macOS & Linux build](docs/MAC_LINUX_BUILD.md) | Metal validation and Linux setup |
| [Windowing](docs/WINDOWING.md) | Custom title bar and borderless/CSD behavior |

---

<p align="center">
  Moonbot · Advanced terminal for cryptocurrency trading · <a href="https://moonbot.pro/?utm_source=github&amp;utm_medium=social&amp;utm_campaign=organic&amp;utm_content=moonterminal_footer">moonbot.pro</a>
</p>
