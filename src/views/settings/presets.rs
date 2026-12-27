//! Theme presets — delegates to theme_loader for discovery & application.
//!
//! Replaces the old compile-time preset system. Themes are now `.toml` files
//! in `~/.config/nokkvi/themes/`, seeded from built-in defaults on first run.
//! Applying a preset sets `theme = "stem"` in config.toml.

use anyhow::Result;
use nokkvi_data::services::theme_loader::{self, ThemeInfo};
use tracing::debug;

// ============================================================================
// Theme Discovery
// ============================================================================

/// Discover all available themes from `~/.config/nokkvi/themes/`, paired with
/// each theme's parsed [`ThemeFile`] (one read + parse each), sorted by display
/// name. Safe to call from the UI — falls back to an empty list on errors. The
/// theme picker needs per-theme colors for its swatch preview.
///
/// [`ThemeFile`]: nokkvi_data::types::theme_file::ThemeFile
pub(crate) fn all_theme_files() -> Vec<(ThemeInfo, nokkvi_data::types::theme_file::ThemeFile)> {
    theme_loader::discover_theme_files().unwrap_or_else(|e| {
        tracing::warn!("Failed to discover themes: {e}");
        Vec::new()
    })
}

// ============================================================================
// Theme Application
// ============================================================================

#[cfg(test)]
/// Apply a theme to the active mode (light or dark) in config.toml.
pub(crate) fn apply_theme(stem: &str) -> Result<()> {
    if crate::theme::is_light_mode() {
        apply_light_theme(stem)
    } else {
        apply_dark_theme(stem)
    }
}

/// Apply a dark theme by writing `dark_theme = "{stem}"` to config.toml.
pub(crate) fn apply_dark_theme(stem: &str) -> Result<()> {
    theme_loader::write_dark_theme_name_to_config(stem)?;
    debug!(" [PRESETS] Applied dark theme: {stem}");
    Ok(())
}

/// Apply a light theme by writing `light_theme = "{stem}"` to config.toml.
pub(crate) fn apply_light_theme(stem: &str) -> Result<()> {
    theme_loader::write_light_theme_name_to_config(stem)?;
    debug!(" [PRESETS] Applied light theme: {stem}");
    Ok(())
}

/// Get the currently active dark theme stem name.
pub(crate) fn active_dark_theme_stem() -> String {
    theme_loader::read_dark_theme_name_from_config()
}

/// Get the currently active light theme stem name.
pub(crate) fn active_light_theme_stem() -> String {
    theme_loader::read_light_theme_name_from_config()
}
