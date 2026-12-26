//! Theme tab setting entries
//!
//! Builds the settings UI for the Theme tab. Theme COLORS are edited directly
//! in each theme's TOML file at `~/.config/nokkvi/themes/`, not in the GUI — the
//! tab exposes only the dark/light mode switch, the display knobs (including the
//! accent that follows the playing cover), and the theme picker. Creating a custom theme is the same file-based flow (drop a `.toml`
//! into that directory).

use nokkvi_data::types::player_settings::{RoundedMode, ThemeMode};

use super::items::{ActivateKind, SettingItem, SettingMeta, SettingsEntry};

/// Build settings entries for the Theme tab: the dark/light/auto mode switch,
/// the chrome-shape + slot-fade display knobs, and the two theme pickers.
/// Per-color editing was removed — colors are authored in the theme TOML file.
pub(crate) fn build_theme_items(
    dark_theme_name: &str,
    light_theme_name: &str,
    theme_mode: ThemeMode,
    rounded_mode: RoundedMode,
    opacity_gradient: bool,
    dynamic_accent: bool,
    dynamic_visualizer: bool,
) -> Vec<SettingsEntry> {
    const MODE_ICON: &str = "assets/icons/monitor.svg";
    const DISPLAY_ICON: &str = "assets/icons/layout-grid.svg";
    const PR: &str = "assets/icons/swatch-book.svg";

    // ── Mode / Display / Select Theme ─────────────────────────────────
    // Colors live in each theme's TOML file; the GUI only switches between
    // themes. Each opener launches the modal swatch picker for its own mode
    // (dark palette for Dark Theme, light palette for Light Theme).
    vec![
        SettingsEntry::Header {
            label: "Mode",
            icon: MODE_ICON,
        },
        SettingItem::enum_val(
            SettingMeta::new("general.light_mode", "Theme Mode", "Mode")
                .with_subtitle("Switch between dark, light, or follow system"),
            theme_mode.as_label(),
            ThemeMode::default().as_label(),
            ThemeMode::LABELS.to_vec(),
        ),
        SettingsEntry::Header {
            label: "Display",
            icon: DISPLAY_ICON,
        },
        SettingItem::enum_val(
            SettingMeta::new("general.rounded_mode", "Rounded Corners", "Display")
                .with_subtitle("Apply rounded borders to UI elements"),
            rounded_mode.as_label(),
            RoundedMode::default().as_label(),
            RoundedMode::LABELS.to_vec(),
        ),
        SettingItem::bool_val(
            SettingMeta::new("general.opacity_gradient", "Opacity Gradient", "Display")
                .with_subtitle("Fade non-center slots in list views"),
            opacity_gradient,
            true,
        ),
        SettingItem::bool_val(
            SettingMeta::new("general.dynamic_accent", "Accent From Album Art", "Display")
                .with_subtitle(
                    "On: highlights, buttons and the progress bar take a color from the playing \
                     cover, adjusted to stay readable · Off: the theme's own accent",
                ),
            dynamic_accent,
            false,
        ),
        SettingItem::bool_val(
            SettingMeta::new(
                "general.dynamic_visualizer",
                "Visualizer From Album Art",
                "Display",
            )
            .with_subtitle(
                "On: the bars, lines, scope and nokkvi's MilkDrop presets take their gradient from \
                 the playing cover's colors · Off: the theme's visualizer gradient",
            ),
            dynamic_visualizer,
            false,
        ),
        SettingsEntry::Header {
            label: "Select Theme",
            icon: PR,
        },
        SettingItem::text(
            SettingMeta::new("__dark_theme_picker", "Dark Theme", "Select Theme")
                .with_subtitle("Preview and pick a dark theme"),
            dark_theme_name,
            dark_theme_name,
        )
        .with_enter_hint()
        .with_activate(ActivateKind::DarkThemePicker),
        SettingItem::text(
            SettingMeta::new("__light_theme_picker", "Light Theme", "Select Theme")
                .with_subtitle("Preview and pick a light theme"),
            light_theme_name,
            light_theme_name,
        )
        .with_enter_hint()
        .with_activate(ActivateKind::LightThemePicker),
    ]
}
