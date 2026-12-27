//! Theater Mode — the now-playing layout: the slot list, the toolbar and the
//! nav leave the window, which shows only the playing track's cover with its
//! over-cover visualizer and lyrics.
//!
//! `Nokkvi::enter_theater` is the single entry point: every way in (F11, the
//! Queue cover's corner icon and menu row, the `theater` IPC verb) calls it. Entering and leaving are both unmount edges; see
//! the two methods for what each one clears.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use iced::{Task, widget::image::Handle};
use nokkvi_data::types::{hotkey_config::HotkeyAction, player_settings::TheaterControls};

// The theater tests name the slide's length through this module.
#[cfg(test)]
pub(crate) use crate::state::SLIDE_DURATION;
// The hold, the slide and its easing are every transient bar's
// (`state::transient_chrome`); theater's bar is one of them.
pub(crate) use crate::state::{HIDE_DELAY, slide_offset};
use crate::{
    Nokkvi, Screen,
    app_message::{Message, TheaterMessage},
    state::{ChromeMotion, Reveal, RevealKind, TheaterState, TransientChrome},
    update::layout::{LyricsHost, OverCoverHost, PlayingSurface},
};

/// Whether a lyrics payload actually has lines to show in Theater Mode
/// (either live lines on the current sheet or an outgoing sheet still
/// dissolving). An empty resolved sheet ("No lyrics for this track") or
/// an unresolved in-flight sheet returns `false`, so Theater Mode keeps
/// the cover centered instead of reserving an empty column.
pub(crate) fn lyrics_has_content(
    lyrics: &crate::widgets::lyrics_viewport::LyricsPanelData<'_>,
) -> bool {
    !lyrics.lines.is_empty()
        || lyrics
            .dissolve
            .as_ref()
            .is_some_and(|d| !d.lines.is_empty())
}

/// How long after an exit's restore request a contradicting mode report is
/// treated as the compositor not having caught up yet.
pub(crate) const RESTORE_SETTLE: Duration = Duration::from_secs(1);

/// How long the theater enter / leave reveal takes. Uses `ease_out_cubic` so
/// pressing F11 / Esc reacts immediately on frame 1 with zero start lag.
pub(crate) const REVEAL_DURATION: Duration = Duration::from_millis(500);

/// Maximum dt (in seconds) a single frame step may advance the reveal by.
/// Caps the first-frame GPU pipeline-compile stall (~400ms) so the reveal
/// animation never teleports to completion.
pub(crate) const MAX_REVEAL_FRAME_DT: f32 = 0.04;

/// Ease `t` (0..=1) through a cubic ease-out: immediate motion on frame 1,
/// silky deceleration into rest.
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Current reveal progress in `0.0..=1.0` (`0.0` = hidden / home layout,
/// `1.0` = fully in Theater Mode). Drives the DissolveLuma background and
/// cover Blur In/Out animations simultaneously.
pub(crate) fn reveal_progress(state: &TheaterState, now: Instant) -> f32 {
    match state.reveal {
        Some(Reveal {
            kind,
            since,
            from,
            elapsed_s,
            ..
        }) => {
            let extra = since.map_or(0.0, |last| {
                now.saturating_duration_since(last)
                    .as_secs_f32()
                    .min(MAX_REVEAL_FRAME_DT)
            });
            let t = ease_out_cubic(
                ((elapsed_s + extra) / REVEAL_DURATION.as_secs_f32()).clamp(0.0, 1.0),
            );
            match kind {
                RevealKind::Enter => (from + (1.0 - from) * t).clamp(0.0, 1.0),
                RevealKind::Leave => (from * (1.0 - t)).clamp(0.0, 1.0),
            }
        }
        None => {
            if state.active {
                1.0
            } else {
                0.0
            }
        }
    }
}

/// The prior mode to record on entry. `reported` is the window's answer;
/// when an exit asked for a different mode within [`RESTORE_SETTLE`], the
/// answer is stale (Wayland reports the compositor's last reply) and the
/// requested mode is the truth.
pub(crate) fn effective_prior_mode(
    reported: iced::window::Mode,
    restore_sent: Option<(iced::window::Mode, Instant)>,
    now: Instant,
) -> iced::window::Mode {
    match restore_sent {
        Some((requested, at))
            if requested != reported && now.saturating_duration_since(at) < RESTORE_SETTLE =>
        {
            requested
        }
        _ => reported,
    }
}

/// Where the chrome should be right now. `AutoHide` shows it while the
/// window has focus and the cursor is on the bar, the corner exit icon, or
/// an overlay menu is open. Activity alone no longer shows the bar.
pub(crate) fn chrome_target(
    state: &TheaterState,
    _now: Instant,
    menu_open: bool,
    setting: TheaterControls,
) -> bool {
    match setting {
        TheaterControls::AlwaysShown => true,
        TheaterControls::AlwaysHidden => false,
        TheaterControls::AutoHide => {
            state.window_focused
                && (state.bar_hovered
                    || state.bottom_zone_hovered
                    || state.corner_hovered
                    || menu_open)
        }
    }
}

/// Activity within [`HIDE_DELAY`] of `now`.
fn activity_recent(state: &TheaterState, now: Instant) -> bool {
    state
        .last_activity
        .is_some_and(|at| now.saturating_duration_since(at) < HIDE_DELAY)
}

/// Whether the cursor hides over the theater panel. Its own rule,
/// independent of focus and of the controls setting: with the bar always
/// hidden the user must still be able to aim a right-click, and a pointer
/// moved over an unfocused window must show.
pub(crate) fn cursor_hidden(state: &TheaterState, now: Instant, menu_open: bool) -> bool {
    state.active && !menu_open && !activity_recent(state, now)
}

/// Per-frame step (from the frame tick): flip the chrome when its target
/// changed, recording the offset it leaves from. The only place the chrome
/// flips.
pub(crate) fn tick(app: &mut Nokkvi, now: Instant) {
    // A reveal that has run its full length clears on the next frame, even a
    // `RevealKind::Leave` whose `active` is already `false`.
    if let Some(reveal) = app.theater.reveal.as_mut() {
        match reveal.since {
            None => {
                // Stamp the start on the first frame tick AFTER the initial
                // paint/pipeline-compile so even the very first F11 in a
                // session plays the full reveal animation.
                reveal.since = Some(now);
            }
            Some(last) => {
                let dt = now
                    .saturating_duration_since(last)
                    .as_secs_f32()
                    .min(MAX_REVEAL_FRAME_DT);
                reveal.elapsed_s += dt;
                reveal.since = Some(now);
                if reveal.elapsed_s >= REVEAL_DURATION.as_secs_f32() {
                    app.theater.reveal = None;
                }
            }
        }
    }
    if !app.theater.active {
        return;
    }
    app.theater.split_layout = app.theater_split_layout();
    let split_target = if app.theater.split_layout { 1.0 } else { 0.0 };
    let dt = app.theater.split_last_tick.map_or(0.016, |last| {
        now.saturating_duration_since(last).as_secs_f32().min(0.04)
    });
    app.theater.split_last_tick = Some(now);
    let diff = split_target - app.theater.split_anim;
    if diff.abs() < 0.001 {
        app.theater.split_anim = split_target;
    } else {
        let alpha = 1.0 - (-dt * 9.0).exp();
        app.theater.split_anim = (app.theater.split_anim + diff * alpha).clamp(0.0, 1.0);
    }
    let target = chrome_target(
        &app.theater,
        now,
        app.open_menu.is_some(),
        app.theater_controls(),
    );
    app.theater.steer(target, now);
}

/// What a hotkey does while Theater Mode is active. See
/// [`theater_key_policy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TheaterKeyPolicy {
    /// Acts as normal and stays in theater.
    Passthrough,
    /// Leaves theater, then runs the key against the restored layout.
    ExitThenPerform,
    /// Leaves theater and swallows the key.
    ExitOnly,
}

/// Classify a hotkey action for Theater Mode. Exhaustive on purpose: a new
/// action fails to compile until someone decides what it does here.
///
/// The rule: a key that drives playback or the now-playing surfaces stays;
/// a key that navigates, opens something the user will see, or acts on the
/// PLAYING track leaves and then runs; a key that would act on a row of the
/// hidden list, or edit a hidden Settings row, only leaves. Never mutate
/// blind.
pub(crate) fn theater_key_policy(action: HotkeyAction) -> TheaterKeyPolicy {
    use HotkeyAction as A;
    use TheaterKeyPolicy as P;
    match action {
        A::TogglePlay
        | A::ToggleRandom
        | A::ToggleRepeat
        | A::ToggleConsume
        | A::ToggleAutoplay
        | A::TogglePrivateMode
        | A::ToggleSoundEffects
        | A::CycleVisualization
        | A::NextVisualizerPreset
        | A::PreviousVisualizerPreset
        | A::ToggleVisualizerPresetLock
        | A::ChooseVisualizerPreset
        | A::ToggleEqModal
        | A::ToggleCrossfade
        | A::ToggleLyrics
        | A::ToggleBitPerfect
        | A::SeekBackward
        | A::SeekForward
        | A::ToggleTheater
        // The switcher is a modal over the panel, like the EQ.
        | A::SwitchAccount
        | A::Escape
        | A::MediaPlayPause
        | A::MediaPause
        | A::MediaStop
        | A::MediaNextTrack
        | A::MediaPreviousTrack
        // The panes are behind the panel: `handle_focus_neighbour` moves
        // nothing in theater, and Ctrl+Arrow did nothing there before it had
        // a binding, so it must not start leaving theater.
        | A::FocusPaneLeft
        | A::FocusPaneRight
        | A::FocusPaneUp
        | A::FocusPaneDown
        // A pane's tabs are behind the panel too.
        | A::NextPaneTab
        | A::PrevPaneTab
        // The zoom scales the panel and the bar alike.
        | A::ZoomIn
        | A::ZoomInShifted
        | A::ZoomInFine
        | A::ZoomInFineShifted
        | A::ZoomOut
        | A::ZoomOutFine
        | A::ZoomReset
        | A::ZoomResetCmd => P::Passthrough,
        A::SwitchToQueue
        | A::SwitchToAlbums
        | A::SwitchToArtists
        | A::SwitchToSongs
        | A::SwitchToGenres
        | A::SwitchToPlaylists
        | A::SwitchToRadios
        | A::SwitchToHarbour
        | A::GoHome
        | A::SwitchToSettings
        | A::FocusSearch
        | A::ToggleBrowsingPanel
        // The panes are behind the panel: leave, then open their editor.
        | A::EditLayout
        | A::CenterOnPlaying
        | A::OpenTrawl
        | A::Roulette
        | A::NewSmartPlaylist
        | A::RefreshView
        | A::SaveQueueAsPlaylist
        | A::FindSimilar
        | A::FindTopSongs
        | A::FocusNavigation => P::ExitThenPerform,
        A::SlotListUp
        | A::SlotListDown
        | A::Activate
        | A::ExpandCenter
        | A::ShufflePlay
        | A::AddToQueue
        | A::RemoveFromQueue
        | A::ClearQueue
        | A::ToggleStar
        | A::IncreaseRating
        | A::DecreaseRating
        | A::GetInfo
        | A::SimilarArtists
        | A::InstantMix
        | A::MoveTrackUp
        | A::MoveTrackDown
        | A::TrawlSaveAsPlaylist
        | A::EditCenteredPlaylist
        | A::PrevSortMode
        | A::NextSortMode
        | A::ToggleSortOrder
        | A::EditUp
        | A::EditDown
        | A::ResetToDefault
        | A::SettingsCategoryNext
        | A::ToggleNowPlayingSidebar
        | A::SettingsCategoryPrev => P::ExitOnly,
    }
}

/// The theater panel's cover: the frosted lyrics backdrop when the caller
/// passes one, else the large art, else the mini, all keyed by `key` (the
/// playing album id, or the playing station id for radio). Pure, so the
/// lookup order is testable without rendering. Callers pass `blurred` only
/// while the lyrics layer shows: the frost is not transport-gated, and a
/// stopped panel would otherwise show a scrim with nothing on it.
pub(crate) fn theater_cover<'a>(
    large: &'a HashMap<String, Handle>,
    mini: &'a HashMap<String, Handle>,
    blurred: Option<&'a Handle>,
    key: Option<&str>,
) -> Option<&'a Handle> {
    blurred.or_else(|| key.and_then(|k| large.get(k).or_else(|| mini.get(k))))
}

/// Clear what a slot-list page's `on_exit` / blur would have cleared, for a
/// page whose widgets are about to unmount under Theater Mode.
fn clear_unmounting_list_state(common: &mut crate::widgets::SlotListPageState) {
    common.reset_reveal_locks();
    // The box unmounts whether or not auto-hide is on, so this cannot go
    // through `clear_all_search_input_focus` (which returns early when
    // auto-hide is off).
    common.search_input_focused = false;
    // A row's hover clears only on `on_exit`, which cannot fire once the row
    // unmounts; a stale one would let a click-drag on the cover arm a
    // cross-pane drag of a hidden row, or aim a drop from the browser at a
    // hidden editor row.
    common.slot_list.hovered_slot = None;
}

impl Nokkvi {
    pub(crate) fn handle_theater(&mut self, msg: TheaterMessage) -> Task<Message> {
        match msg {
            TheaterMessage::Toggle => self.toggle_theater(),
            TheaterMessage::Exit => self.exit_theater(),
            TheaterMessage::Activity => {
                self.stamp_theater_activity();
                self.theater.pointer_aims = self.theater.active && self.theater.window_focused;
                Task::none()
            }
            TheaterMessage::Wheel => Task::none(),
            TheaterMessage::PriorModeKnown(id, prior) => self.handle_prior_window_mode(id, prior),
            TheaterMessage::CornerHover(hovered) => {
                if self.theater.active {
                    self.theater.corner_hovered = hovered;
                }
                Task::none()
            }
            TheaterMessage::BarHover(hovered) => {
                // Only while active: a stray exit from an unmounting bar must
                // not re-arm a flag the exit edge just cleared.
                if self.theater.active {
                    self.theater.bar_hovered = hovered;
                }
                Task::none()
            }
            TheaterMessage::BottomZoneHover(hovered) => {
                if self.theater.active {
                    self.theater.bottom_zone_hovered = hovered;
                }
                Task::none()
            }
            TheaterMessage::CoverBounds(_) => Task::none(),
            #[cfg(debug_assertions)]
            TheaterMessage::BeatDebugToggle => {
                self.theater.beat_debug_open = !self.theater.beat_debug_open;
                Task::none()
            }
            #[cfg(debug_assertions)]
            TheaterMessage::BeatDebugStart => self.handle_beat_debug_start(),
            #[cfg(debug_assertions)]
            TheaterMessage::BeatDebugReset => self.handle_beat_debug_reset(),
            #[cfg(debug_assertions)]
            TheaterMessage::BeatDebugSave => self.handle_beat_debug_save(),
            #[cfg(debug_assertions)]
            TheaterMessage::BeatDebugTap { via_key } => {
                if let Some(viz) = &self.visualizer {
                    let source = if via_key { "key_j" } else { "click" };
                    let _ = viz.beat_debug().record_tap(source);
                }
                Task::none()
            }
        }
    }

    #[cfg(debug_assertions)]
    fn handle_beat_debug_start(&mut self) -> Task<Message> {
        let track_id = self.playing_cover().map(|c| c.owner).unwrap_or_default();
        let track_title = if self.playback.title.is_empty() {
            String::from("track")
        } else {
            self.playback.title.clone()
        };
        let track_artist = self.playback.artist.clone();
        self.theater.auto_beat = true;
        self.sync_visualizer_feed();
        if let Some(viz) = &self.visualizer {
            viz.beat_debug().start(track_id, track_title, track_artist);
        }
        if self.playback.has_track() {
            Task::batch([self.handle_seek(0.0), self.handle_play()])
        } else {
            self.handle_play()
        }
    }

    #[cfg(debug_assertions)]
    fn handle_beat_debug_reset(&mut self) -> Task<Message> {
        if let Some(viz) = &self.visualizer {
            viz.beat_debug().reset();
        }
        self.playback.position = 0;
        self.handle_stop()
    }

    #[cfg(debug_assertions)]
    fn handle_beat_debug_save(&mut self) -> Task<Message> {
        let save_result = self
            .visualizer
            .as_ref()
            .map(|viz| viz.beat_debug().save_to_disk());
        match save_result {
            Some(Ok(path)) => {
                self.toast_success(format!("Beat debug saved: {}", path.display()));
            }
            Some(Err(err)) => {
                self.toast_error(format!("Beat debug save failed: {err}"));
            }
            None => {
                self.toast_warn("Visualizer unavailable — nothing to save");
            }
        }
        if self.playback.playing && !self.playback.paused {
            self.handle_toggle_play()
        } else {
            Task::none()
        }
    }

    pub(crate) fn toggle_theater(&mut self) -> Task<Message> {
        if self.theater.active {
            self.exit_theater()
        } else {
            self.enter_theater()
        }
    }

    /// The single entry point. No-op off the Home screen or when already
    /// active. Entering unmounts the slot list, its header and the split view,
    /// so every flag their `on_exit` / `on_close` would have cleared is
    /// cleared here; the search query, the split view, the editor and the
    /// current view are left alone for the way back.
    pub(crate) fn enter_theater(&mut self) -> Task<Message> {
        if self.screen != Screen::Home || self.theater.active {
            return Task::none();
        }
        let now = Instant::now();
        let from = reveal_progress(&self.theater, now);
        self.theater.active = true;
        self.theater.snap_epoch = self.theater.snap_epoch.wrapping_add(1);
        let split = self.theater_lyrics().is_some();
        self.theater.split_layout = split;
        self.theater.split_anim = if split { 1.0 } else { 0.0 };
        self.theater.split_last_tick = Some(now);
        self.theater.last_activity = None;
        self.theater.bar_hovered = false;
        self.theater.bottom_zone_hovered = false;
        self.theater.corner_hovered = false;
        self.theater.chrome = ChromeMotion::Hidden {
            since: now,
            from: 1.0,
        };
        self.theater.reveal = Some(Reveal {
            kind: RevealKind::Enter,
            since: None,
            rect: None,
            from,
            elapsed_s: 0.0,
        });

        self.open_menu = None;
        // The nav bar it would highlight is hidden.
        self.nav_focus = None;
        self.clear_stranded_within_list_drag();
        self.cancel_roulette_restoring_offset();
        self.cancel_cross_pane_drag();
        // A find-and-expand chain would land its expansion on a hidden row.
        self.cancel_pending_expand();
        for common in self.all_slot_list_commons_mut() {
            clear_unmounting_list_state(common);
        }
        if let Some(editor) = self.playlist_editor.as_mut() {
            clear_unmounting_list_state(&mut editor.common);
        }
        // The queue toolbar's playlist identity unmounts with the queue.
        self.queue_page.collapse_playlist_strip();

        // Theater Fills the Screen: ask the window for its current mode; the
        // answer (`PriorModeKnown`) records it and goes fullscreen.
        let window_mode = match self.main_window_id {
            Some(id) if self.settings.theater_window_fullscreen => iced::window::mode(id)
                .map(move |prior| Message::Theater(TheaterMessage::PriorModeKnown(id, prior))),
            _ => Task::none(),
        };

        // Theater may be entered from a view that is not a lyrics surface, so
        // the playing track's cover and lyrics may never have been fetched.
        self.sync_visualizer_feed();
        Task::batch([
            window_mode,
            self.theater_large_art_task().unwrap_or_else(Task::none),
            self.lyrics_kick_if_unresolved(),
            self.dynamic_accent_tick(),
        ])
    }

    /// Leave Theater Mode. Also an unmount edge: the theater panel's menu
    /// closes with it. Never touches the current view, the browsing panel,
    /// the editor or any search query.
    pub(crate) fn exit_theater(&mut self) -> Task<Message> {
        let now = Instant::now();
        let from = reveal_progress(&self.theater, now);
        if !self.leave_theater_state() {
            return Task::none();
        }
        if from > 0.0 {
            self.theater.reveal = Some(Reveal {
                kind: RevealKind::Leave,
                since: Some(now),
                rect: None,
                from,
                elapsed_s: 0.0,
            });
        }
        // The layout rules held off while it was up (`settle_auto_layout`).
        let ruled = self.auto_layout_timer();
        // Restore the window mode Theater Fills the Screen replaced. Taken even
        // without a window, so a stale prior never outlives this exit.
        let restored = match (self.theater.prior_window_mode.take(), self.main_window_id) {
            (Some(prior), Some(id)) => {
                self.theater.restore_sent = Some((prior, Instant::now()));
                iced::window::set_mode(id, prior)
            }
            _ => Task::none(),
        };
        Task::batch([ruled, restored])
    }

    /// Keep the bar and the cursor on screen for another [`HIDE_DELAY`].
    pub(crate) fn stamp_theater_activity(&mut self) {
        if self.theater.active {
            self.theater.last_activity = Some(Instant::now());
        }
    }

    /// The Theater Controls setting.
    pub(crate) fn theater_controls(&self) -> TheaterControls {
        self.settings.theater_controls
    }

    /// Theater Fills the Screen, second half: the window's mode is known.
    /// Store it for the exit and go fullscreen, but only while theater is
    /// still active on that same window: a fast double toggle lands this
    /// after the exit, and a stale window may already be gone. Applying
    /// fullscreen here rather than chaining it after the query is what keeps
    /// a double toggle from leaving the window stuck fullscreen.
    fn handle_prior_window_mode(
        &mut self,
        id: iced::window::Id,
        prior: iced::window::Mode,
    ) -> Task<Message> {
        if !self.theater.active
            || self.main_window_id != Some(id)
            || self.theater.prior_window_mode.is_some()
        {
            return Task::none();
        }
        self.theater.prior_window_mode = Some(effective_prior_mode(
            prior,
            self.theater.restore_sent,
            Instant::now(),
        ));
        iced::window::set_mode(id, iced::window::Mode::Fullscreen)
    }

    /// Leave theater for a window that is about to close (to the tray or on
    /// quit): the recorded window mode is dropped rather than restored, so
    /// no mode change is sent to a closing window and the next window opens
    /// normally.
    pub(crate) fn exit_theater_for_closing_window(&mut self) {
        self.theater.prior_window_mode = None;
        self.theater.reveal = None;
        self.leave_theater_state();
    }

    /// The state half of leaving theater, shared by both exits. Returns
    /// whether theater was active.
    fn leave_theater_state(&mut self) -> bool {
        if !self.theater.active {
            return false;
        }
        self.theater.active = false;
        // The bar unmounts, so its `on_exit` may never fire.
        self.theater.bar_hovered = false;
        self.theater.bottom_zone_hovered = false;
        self.theater.corner_hovered = false;
        self.theater.split_last_tick = None;
        self.open_menu = None;
        self.sync_visualizer_feed();
        true
    }

    /// [`theater_key_policy`] refined by the hidden state: a toggle whose
    /// target is already on behind theater (Settings' key over a hidden
    /// Settings view, the split-view key with the split view open, the layout
    /// editor's with the editor open) only leaves, which reveals that target instead of toggling it away unseen.
    pub(crate) fn theater_key_policy_here(&self, action: HotkeyAction) -> TheaterKeyPolicy {
        let already_on = match action {
            HotkeyAction::SwitchToSettings => self.current_view == crate::View::Settings,
            HotkeyAction::ToggleBrowsingPanel => self.browsing_panel.is_some(),
            HotkeyAction::EditLayout => self.layout.editing,
            _ => false,
        };
        match theater_key_policy(action) {
            TheaterKeyPolicy::ExitThenPerform if already_on => TheaterKeyPolicy::ExitOnly,
            policy => policy,
        }
    }

    /// Close the overlay menus anchored to the bar. The bar slides away while
    /// the window is unfocused and would leave them hanging at the edge; the
    /// panel's own menu stays because the panel does not move.
    pub(crate) fn close_theater_bar_menus(&mut self) {
        if self.theater.active
            && self
                .open_menu
                .as_ref()
                .is_some_and(|menu| menu.anchor() == crate::app_message::MenuAnchor::Chrome)
        {
            self.open_menu = None;
        }
    }

    /// What the hidden layout would show: the view, the split view's tab and
    /// whether an editor session is open. The root `update` leaves theater
    /// when a message changes it.
    pub(crate) fn theater_route_snapshot(
        &self,
    ) -> (crate::View, Option<crate::views::BrowsingView>, bool) {
        (
            self.current_view,
            self.browsing_panel.as_ref().map(|p| p.active_view),
            self.playlist_editor.is_some(),
        )
    }

    /// Load the playing song's cover at full size when the large LRU is
    /// cold, for every surface that draws it (Theater Mode, the playing
    /// panes, the queue's own panel): without this the panel would upscale
    /// the 80 px thumbnail. It calls the loader directly, as a load for the
    /// playing song does (gotchas/artwork-panel.md).
    pub(crate) fn theater_large_art_task(&mut self) -> Option<Task<Message>> {
        let album_id = self.current_queue_song_cover_key()?;
        if self.artwork.large_artwork.snapshot.contains_key(album_id) {
            return None;
        }
        let album_id = album_id.to_owned();
        Some(self.handle_load_large_artwork(album_id))
    }

    /// Whether Theater Mode's panel draws the black backdrop instead of the
    /// cover (the Cover Art setting).
    #[allow(dead_code, reason = "retained after upstream merge")]
    pub(crate) fn theater_cover_hidden() -> bool {
        Self::now_playing_cover_hidden(true)
    }

    /// Whether a now-playing panel draws the backdrop instead of the cover
    /// (the Cover Art setting): Theater Mode's, or the pane layout's.
    pub(crate) fn now_playing_cover_hidden(in_theater: bool) -> bool {
        crate::theme::artwork_cover().hides_cover(in_theater)
    }

    /// Whether `surface` draws the backdrop where its cover would be: the
    /// Cover Art setting for Theater Mode, the Now Playing panel and the
    /// Browsing Art pane, always for the Visualizer and Lyrics panels (which
    /// show no cover). Never for a Now Playing panel that leaves both layers
    /// to other panes ([`Self::now_playing_is_cover_alone`]): it is the cover
    /// alone, which the Cover pane was, and that one showed its cover
    /// whatever the setting hid.
    pub(crate) fn playing_cover_hidden(&self, surface: PlayingSurface) -> bool {
        match surface {
            PlayingSurface::Theater => Self::now_playing_cover_hidden(true),
            PlayingSurface::NowPlaying => {
                !self.now_playing_is_cover_alone() && Self::now_playing_cover_hidden(false)
            }
            PlayingSurface::Artwork => Self::now_playing_cover_hidden(false),
            PlayingSurface::Visualizer | PlayingSurface::Lyrics => true,
        }
    }

    /// Whether the Now Playing panel draws neither of its layers because
    /// other panes draw both: the lyrics and the over-cover visualizer each
    /// have a host on screen that is not Now Playing (`lyrics_yields`,
    /// `over_cover_yields`). A layer merely switched off still has Now
    /// Playing as its host, so this is the layout, not the lyrics or the
    /// visualizer mode. False without panes and in Theater Mode, where no
    /// pane hosts anything.
    fn now_playing_is_cover_alone(&self) -> bool {
        self.lyrics_yields(LyricsHost::NowPlaying)
            && self.over_cover_yields(OverCoverHost::NowPlaying)
    }

    /// The lyrics `surface` draws: the playing song's sheet where the
    /// surface is the one that has it (`lyrics_host`), `None` elsewhere.
    pub(crate) fn playing_lyrics(
        &self,
        surface: PlayingSurface,
    ) -> Option<crate::widgets::lyrics_viewport::LyricsPanelData<'_>> {
        let hosts = match surface {
            PlayingSurface::Theater | PlayingSurface::Lyrics => true,
            PlayingSurface::NowPlaying => !self.lyrics_yields(LyricsHost::NowPlaying),
            PlayingSurface::Artwork => !self.lyrics_yields(LyricsHost::Artwork),
            PlayingSurface::Visualizer => false,
        };
        // Transport-gated and queue-only already (`None` for radio).
        hosts.then(|| self.queue_lyrics_panel_data()).flatten()
    }

    /// The lyrics sheet Theater Mode renders beside the cover: `Some` only
    /// when lyrics are enabled/active AND there are actual lines to display.
    /// `None` when lyrics are off, stopped, radio, or the track has no lyrics
    /// — in all of those cases Theater Mode centers the cover.
    pub(crate) fn theater_lyrics(
        &self,
    ) -> Option<crate::widgets::lyrics_viewport::LyricsPanelData<'_>> {
        self.playing_lyrics(PlayingSurface::Theater)
            .filter(lyrics_has_content)
    }

    /// Whether Theater Mode should place the cover on the left (split layout)
    /// or centered. Holds the previous split state while a newly switched
    /// track's lyrics are still resolving so the cover never jumps to center
    /// and stretches mid-skip.
    pub(crate) fn theater_split_layout(&self) -> bool {
        if self.theater_lyrics().is_some() {
            return true;
        }
        if !self.settings.lyrics_mode.is_active()
            || !(self.playback.playing || self.playback.paused)
            || self.active_playback.is_radio()
        {
            return false;
        }
        let resolving = self
            .queue_song_id()
            .is_some_and(|id| self.lyrics.matched_song_id.as_deref() != Some(id));
        if resolving {
            self.theater.split_layout
        } else {
            false
        }
    }

    /// The picture `surface` shows under its layers. `None` means the
    /// placeholder.
    ///
    /// Theater Mode, Now Playing and the Browsing Art pane (showing the playing
    /// song) show the playing station's art for radio, else the playing
    /// album's, and frost it while they draw the lyrics over it. The Lyrics
    /// panel shows only the frosted cover, as a backdrop filling the pane,
    /// and only while no panel on screen shows the cover itself (Now
    /// Playing, the Browsing Art pane on the playing song): a blur of the
    /// picture next to it reads as a second, worse copy. The Visualizer
    /// panel shows none.
    ///
    /// Theater Mode always keeps its cover sharp: lyrics sit beside the
    /// cover there, never over it, so the frosted substitution is skipped.
    pub(crate) fn surface_cover(&self, surface: PlayingSurface) -> Option<&Handle> {
        let blurred = if !matches!(surface, PlayingSurface::Theater)
            && self.playing_lyrics(surface).is_some()
        {
            self.lyrics_blurred_cover_for_view()
        } else {
            None
        };
        if !surface.shows_cover() {
            // Only the Lyrics panel can have a frost to show.
            return blurred.filter(|_| !self.playing_cover_panel_on_screen());
        }
        if self.playing_cover_hidden(surface) {
            return None;
        }
        if let Some(station) = self.active_playback.radio_station() {
            return theater_cover(
                &self.artwork.radio_large_art.snapshot,
                &self.artwork.radio_art.snapshot,
                None,
                Some(&station.id),
            );
        }
        theater_cover(
            &self.artwork.large_artwork.snapshot,
            &self.artwork.album_art.snapshot,
            blurred,
            self.current_queue_song_cover_key(),
        )
    }
}
