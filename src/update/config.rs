//! Config hot-reload + theme/visualizer/settings reaction handlers.
//!
//! These are top-level `Message` variants that fire when configuration
//! changes — either user-driven (light-mode toggle) or file-watcher-driven
//! (theme/visualizer/settings TOML reload). They share the trait that a
//! single config event triggers a chain of UI-state updates (refresh
//! cached entries, rebuild views, push a Tick to repaint, etc.). Bundling
//! them keeps the central dispatcher in mod.rs purely routing.

use iced::Task;
use tracing::debug;

use crate::{
    Nokkvi,
    app_message::{Message, PlaybackMessage},
};

impl Nokkvi {
    /// Handle the user-driven light-mode toggle. Switches between Dark and
    /// Light theme modes (leaving Auto when it was active) and persists both
    /// `settings.theme_mode` and `settings.light_mode` to config.toml.
    pub(super) fn handle_toggle_light_mode(&mut self) -> Task<Message> {
        use nokkvi_data::types::player_settings::ThemeMode;

        let mode = if crate::theme::is_light_mode() {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        crate::theme::set_theme_mode(mode);
        debug!(" Theme mode set to: {}", mode.as_label());
        let light = mode == ThemeMode::Light;
        for (key, value) in [
            (
                "settings.theme_mode",
                crate::views::settings::items::SettingValue::Text(mode.to_string()),
            ),
            (
                "settings.light_mode",
                crate::views::settings::items::SettingValue::Bool(light),
            ),
        ] {
            if let Err(e) =
                crate::config_writer::ConfigKey::app_scalar(key.to_string()).write(&value, None)
            {
                tracing::warn!(" Failed to write {key} to config.toml: {e}");
            }
        }
        // The Theme tab's Mode row mirrors the theme-mode atomic — this
        // toggle is reachable from the chrome menus while Settings is open,
        // so refresh the cached entries (no-op off-Settings; the dirty flag
        // then covers the next entry).
        self.settings_page.config_dirty = true;
        self.refresh_settings_entries_if_dirty();
        // Force UI refresh
        Task::done(Message::Playback(PlaybackMessage::Tick))
    }

    /// React to the OS system theme changing (or the boot-time probe). Only
    /// affects the effective palette when Theme Mode is `Auto`.
    pub(super) fn handle_system_theme_changed(&mut self, mode: iced::theme::Mode) -> Task<Message> {
        let is_light = matches!(mode, iced::theme::Mode::Light);
        if crate::theme::set_system_is_light(is_light) {
            debug!(
                " System theme changed to {}; applied Auto mode",
                if is_light { "Light" } else { "Dark" }
            );
            self.settings_page.config_dirty = true;
            self.refresh_settings_entries_if_dirty();
            Task::done(Message::Playback(PlaybackMessage::Tick))
        } else {
            Task::none()
        }
    }

    /// React to a theme TOML hot-reload: pull new colors + theme mode,
    /// rebuild settings entries if visible, and push a Tick to repaint.
    pub(super) fn handle_theme_config_reloaded(&mut self) -> Task<Message> {
        // Reload theme colors from config.toml
        let before = crate::theme::reload_theme();
        self.theme_file_edited(before);
        // Also apply theme mode from config — this is for script-driven
        // demos (visualizer_showcase.py --both-modes), not user-facing config.
        // The in-app toggle + redb is the intended user mechanism.
        let mode = crate::theme_config::load_theme_mode_from_config();
        if mode != crate::theme::theme_mode() {
            crate::theme::set_theme_mode(mode);
            debug!(" Theme mode set to {} from config.toml", mode.as_label());
        }
        // Force UI refresh so all widgets pick up new colors
        self.settings_page.config_dirty = true;
        self.refresh_settings_entries_if_dirty();
        Task::done(Message::Playback(crate::app_message::PlaybackMessage::Tick))
    }

    /// React to a settings TOML hot-reload by pulling fresh view-prefs,
    /// hotkey config, and player settings off the shell, then folding them
    /// back into the live state via `SettingsReloadDataLoaded` (with a warning
    /// toast for anything config.toml couldn't apply — see
    /// [`settings_reload_message`]).
    pub(super) fn handle_settings_config_reloaded(&self) -> Task<Message> {
        tracing::info!(" [SETTINGS] Config file modified, reloading settings");
        self.shell_task(
            |shell| async move {
                let skipped = shell.settings().reload_from_toml().await?;
                let vp = shell.settings().get_view_preferences().await;
                let hotkeys = shell
                    .settings()
                    .settings_manager()
                    .lock()
                    .await
                    .get_hotkey_config_owned();
                let settings = shell
                    .settings()
                    .settings_manager()
                    .lock()
                    .await
                    .get_player_settings();
                Ok(ReloadedSettings {
                    vp,
                    hotkeys,
                    settings,
                    skipped,
                })
            },
            settings_reload_message,
        )
    }

    /// Apply settings reload data (view-prefs, hotkey config, player
    /// settings) to the live state. Triggers a chain of follow-up
    /// messages so each subsystem re-applies its slice.
    pub(super) fn handle_settings_reload_data_loaded(
        &mut self,
        vp: nokkvi_data::types::view_preferences::AllViewPreferences,
        hotkeys: nokkvi_data::types::hotkey_config::HotkeyConfig,
        settings: Box<nokkvi_data::types::player_settings::LivePlayerSettings>,
    ) -> Task<Message> {
        // Settings loaded from TOML re-apply to the UI
        self.settings_page.config_dirty = true;
        Task::batch([
            self.handle_view_preferences_loaded(vp),
            self.update(Message::HotkeyConfigUpdated(hotkeys)),
            self.update(Message::Playback(
                crate::app_message::PlaybackMessage::PlayerSettingsLoaded(settings),
            )),
        ])
    }

    /// Apply a hot-reloaded hotkey config to live state.
    pub(super) fn handle_hotkey_config_updated(
        &mut self,
        config: nokkvi_data::types::hotkey_config::HotkeyConfig,
    ) -> Task<Message> {
        tracing::info!(" [SETTINGS] Hotkey config hot-reloaded");
        self.hotkey_config = config;
        // Mark settings entries stale so the Hotkeys tab reflects the new
        // binding instead of the previously cached combo string. Without
        // this, a successful rebind keeps showing the old key on screen
        // even though `config.toml` and `self.hotkey_config` both have the
        // new value, because the view renders `cached_entries` verbatim.
        self.settings_page.config_dirty = true;
        self.refresh_settings_entries_if_dirty();
        Task::none()
    }
}

/// What a settings hot-reload read back off the shell.
pub(crate) struct ReloadedSettings {
    pub(crate) vp: nokkvi_data::types::view_preferences::AllViewPreferences,
    pub(crate) hotkeys: nokkvi_data::types::hotkey_config::HotkeyConfig,
    pub(crate) settings: nokkvi_data::types::player_settings::LivePlayerSettings,
    /// Sections and single values config.toml holds that couldn't be read; they
    /// kept their values.
    pub(crate) skipped: Vec<String>,
}

/// Map a hot-reload result to its follow-up message. Whatever config.toml
/// couldn't apply kept its current values, and a warning toast says so — a
/// hand edit that silently does nothing reads as a bug.
pub(crate) fn settings_reload_message(result: anyhow::Result<ReloadedSettings>) -> Message {
    use nokkvi_data::types::toast::{Toast, ToastLevel};

    use crate::app_message::ToastMessage;

    match result {
        Ok(reloaded) => {
            let loaded = Message::SettingsReloadDataLoaded(
                reloaded.vp,
                reloaded.hotkeys,
                Box::new(reloaded.settings),
            );
            if reloaded.skipped.is_empty() {
                return loaded;
            }
            // Each one's deserialize error is already in the log.
            let skipped = reloaded.skipped.join(", ");
            Message::Toast(ToastMessage::PushThen(
                Toast::new(
                    format!("Couldn't load {skipped} from config.toml, kept the current values"),
                    ToastLevel::Warning,
                ),
                Box::new(loaded),
            ))
        }
        Err(e) => {
            tracing::warn!("Not reloading config.toml, keeping the current settings: {e:#}");
            // The root cause's first line is the useful part ("TOML parse
            // error at line 3, column 9"); the rest is a multi-line snippet.
            let root_cause = e.root_cause().to_string();
            let reason = root_cause.lines().next().unwrap_or_default();
            Message::Toast(ToastMessage::Push(Toast::new(
                format!("Couldn't reload config.toml, kept the current settings: {reason}"),
                ToastLevel::Warning,
            )))
        }
    }
}
