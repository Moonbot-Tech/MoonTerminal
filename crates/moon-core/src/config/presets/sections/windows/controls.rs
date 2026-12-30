//! Control files participating in a desktop switch retain their ordinary TOML format.

use crate::config::{ProfileAge, WindowLayout, parse_toml};

/// Stage the same text that the independent layout and Detects writers would install.
pub fn image(value: &impl serde::Serialize) -> anyhow::Result<String> {
    Ok(toml::to_string_pretty(value)?)
}

/// Recover a protected layout from the transaction without reading a partially installed file.
/// Missing migration markers have the same conservative meaning as in WindowLayout::load.
pub fn previous_layout(before: Option<&str>, age: ProfileAge) -> WindowLayout {
    let mut layout = before
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| parse_toml::<WindowLayout>(text).ok())
        .unwrap_or_else(|| {
            let mut fallback: WindowLayout = parse_toml("").unwrap_or_default();
            fallback.chart_graphics_from_theme_migrated = true;
            fallback.chart_action_buttons_migrated = true;
            fallback.chart_strategy_filters_migrated = true;
            fallback.chart_path_visibility_migrated = true;
            fallback.chart_book_width_migrated = true;
            fallback
        });
    layout.apply_profile_defaults(age);
    layout
}
