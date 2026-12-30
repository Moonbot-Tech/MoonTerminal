//! Current launch and independently measured system values.

use super::*;
use crate::config::{Language, UiThemeMode, presets::PresetMode};

/// Render a fixed window kind and only its public details.
pub(super) fn window(value: &Window, cleaner: &mut Cleaner) -> String {
    match value {
        Window::Main { mode, layout } => {
            let mode = match mode {
                PresetMode::Manual => "MANUAL",
                PresetMode::Auto => "AUTO",
            };
            let preset = match layout {
                Layout::Classic => "Классика",
                Layout::Arbitrage => "Арбитраж",
                Layout::Scalping => "Скальпинг",
                Layout::Autopilot => "Автопилот",
                Layout::Personal => "свой пресет",
            };
            format!("главное ({mode}, {preset})")
        }
        Window::Orders { grouped: true } => "Ордера · группа".into(),
        Window::Orders { grouped: false } => "Ордера".into(),
        Window::Deal { coin } => format!("Сделка {}", quote(cleaner, Some(coin))),
        Window::Report => "Отчёт".into(),
        Window::Analytics => "Аналитика".into(),
        Window::Strategies => "Стратегии".into(),
        Window::Chart => "График".into(),
        Window::Assets => "Активы".into(),
        Window::Screener => "Скринер".into(),
        Window::ProfitMonitor => "Монитор прибыли".into(),
        Window::Panel => "Панель".into(),
        Window::Trade => "Сделка".into(),
        Window::Other => "другое".into(),
    }
}

/// Theme names are product vocabulary even when a strategy has the same name.
fn theme(value: UiThemeMode) -> &'static str {
    match value {
        UiThemeMode::Light => "светлая",
        UiThemeMode::Dark => "тёмная",
        UiThemeMode::Graphite => "графит",
        UiThemeMode::Obsidian => "обсидиан",
        UiThemeMode::LightExperimental => "светлая (экспериментальная)",
        UiThemeMode::DarkExperimental => "тёмная (экспериментальная)",
    }
}

/// The file has one language regardless of the interface locale.
fn language(value: Language) -> &'static str {
    match value {
        Language::Ru => "русский",
        Language::En => "английский",
        Language::Es => "испанский",
        Language::Uk => "украинский",
        Language::Tr => "турецкий",
        Language::Pt => "португальский",
        Language::Vi => "вьетнамский",
        Language::Zh => "китайский",
    }
}

/// Include release metadata only when observed for this build.
pub(super) fn version(build: Option<&str>, release: Option<&str>, cleaner: &mut Cleaner) -> String {
    let hash = quote(cleaner, build);
    match release {
        Some(base) => format!("{} ({hash})", quote(cleaner, Some(base))),
        None => hash,
    }
}

/// Memory samples are kept in MiB by the watchdog.
pub(super) fn gb(mb: u32) -> String {
    format!("{:.1}", f64::from(mb) / 1024.0)
}

/// An empty display or window inventory cannot establish the absence of a screen.
fn list(values: impl Iterator<Item = String>) -> String {
    let s = values.collect::<Vec<_>>().join(", ");
    if s.is_empty() { UNKNOWN.into() } else { s }
}

/// Format sampled metrics without deriving GPU or CPU usage from defaults.
pub(super) fn render(s: &SystemFacts, at: Option<i64>, cleaner: &mut Cleaner) -> String {
    let mut build = version(s.build.as_deref(), s.release_base.as_deref(), cleaner);
    if let Some(ui) = &s.moon_ui {
        build.push_str(&format!(", MoonUI {}", quote(cleaner, Some(ui))));
    }
    build.push_str(&format!(
        ", работает {}",
        s.uptime_ms.map_or_else(|| UNKNOWN.into(), uptime)
    ));
    let threads = s.threads.map_or_else(
        || UNKNOWN.into(),
        |n| format!("{n} {}", plural(n as u64, ["поток", "потока", "потоков"])),
    );
    let ram = s.ram_mb.map_or_else(
        || UNKNOWN.into(),
        |mb| format!("{} ГБ", mb.saturating_add(512) / 1024),
    );
    let screens = list(s.screens.iter().map(|d| {
        let scale = d
            .scale
            .filter(|v| v.is_finite())
            .map_or_else(String::new, |v| format!(" x{v:?}"));
        let main = if d.main == Some(true) {
            " (главное окно)"
        } else {
            ""
        };
        let size = d
            .pixels
            .map_or_else(|| "размер неизвестен".into(), |(w, h)| format!("{w}x{h}"));
        format!("{size}{scale}{main}")
    }));
    let rss = s
        .rss_mb
        .map_or_else(|| UNKNOWN.into(), |mb| format!("{} ГБ", gb(mb)));
    let load = format!(
        "CPU {} из {}, GPU {}, память {rss}, FPS {}",
        number(s.cpu_percent, "%"),
        number(s.total_cpu_percent, "%"),
        number(s.gpu_percent, "%"),
        number(s.fps, "")
    );
    let windows = list(s.windows.iter().map(|v| window(v, cleaner)));
    let style = format!(
        "тема {}, {}, шрифт {}",
        s.theme.map_or(UNKNOWN, theme),
        s.language.map_or(UNKNOWN, language),
        number(s.font_percent, "%")
    );
    let crashes = match (s.crashes_in_day, at) {
        (CrashCount::Exact(0), None) => "за сутки нет".into(),
        (CrashCount::Exact(1), Some(at)) => {
            format!("за сутки одно: {}, запись ниже", stamp(at, false))
        }
        (count, at) => {
            let total = match count {
                CrashCount::Unknown | CrashCount::Exact(0) => UNKNOWN.into(),
                CrashCount::Exact(n) => n.to_string(),
                CrashCount::AtLeast(n) => format!("не меньше {n}"),
            };
            match at {
                Some(at) => format!(
                    "за сутки {total}, последнее: {}, запись ниже",
                    stamp(at, false)
                ),
                None => format!("за сутки {total}"),
            }
        }
    };
    [
        "ТЕРМИНАЛ".into(),
        key("версия", build),
        key(
            "система",
            format!("{}, {threads}, {ram}", quote(cleaner, s.os.as_deref())),
        ),
        key("экраны", screens),
        key("нагрузка", load),
        key("окна", windows),
        key("вид", style),
        key("диагностика", flag(s.diagnostics, "включена", "выключена")),
        key("падения", crashes),
    ]
    .join("\n")
}
