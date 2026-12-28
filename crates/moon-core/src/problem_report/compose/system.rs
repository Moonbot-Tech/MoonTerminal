//! Current launch and independently measured system values.

use super::*;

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
    let ram = s
        .ram_mb
        .map_or_else(|| UNKNOWN.into(), |mb| format!("{} ГБ", mb as f64 / 1024.0));
    let screens = list(s.screens.iter().map(|d| {
        let scale = d
            .scale
            .filter(|v| v.is_finite())
            .map_or_else(|| UNKNOWN.into(), |v| format!("{v:?}"));
        let main = if d.main == Some(true) {
            " (главное окно)"
        } else {
            ""
        };
        format!("{}x{} x{scale}{main}", d.width, d.height)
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
    let windows = list(s.windows.iter().map(|v| quote(cleaner, Some(v))));
    let style = format!(
        "тема {}, {}, шрифт {}",
        quote(cleaner, s.theme.as_deref()),
        quote(cleaner, s.language.as_deref()),
        number(s.font_percent, "%")
    );
    let crashes = match (s.crashes_in_day, at) {
        (Some(0), None) => "за сутки нет".into(),
        (Some(1), Some(at)) => format!("за сутки одно: {}, запись ниже", stamp(at, false)),
        (n, Some(at)) => format!(
            "за сутки {}, последнее: {}, запись ниже",
            number(n.filter(|&n| n > 0), ""),
            stamp(at, false)
        ),
        (n, None) => format!("за сутки {}", number(n, "")),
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
