//! Theater Mode state: the now-playing layout that hides the slot list, the
//! toolbar and the nav, leaving the cover, the over-cover visualizer and the
//! lyrics on screen. Transient by design: never persisted, never entered on
//! the Login screen. Entry and exit go through `Nokkvi::enter_theater` /
//! `Nokkvi::exit_theater` (`update/theater.rs`).

use std::time::Instant;

/// Theater Mode's root-owned state (`Nokkvi.theater`). Manual `Default`
/// because of the `Instant`s and because `window_focused` starts `true`
/// (a `false` start would keep the bar hidden until the first focus event).
#[derive(Debug)]
pub struct TheaterState {
    /// The theater layout replaces the home layout while this is set.
    pub active: bool,
    /// Last mouse move / wheel / press / key press while active. `None` after
    /// the window loses focus, so the bar returns on the next real activity
    /// rather than on refocus alone.
    pub last_activity: Option<Instant>,
    /// The cursor is on the transient bar, where the player is one (its `mouse_area` enter / exit). Cleared on unfocus and exit, whose `on_exit` may never fire.
    pub bar_hovered: bool,
    /// The cursor is on the bottom trigger strip along the panel's lower
    /// edge (a separate flag from `bar_hovered` so the strip and the sliding
    /// bar never fight over one boolean). Cleared on unfocus and exit.
    pub bottom_zone_hovered: bool,
    /// Where the cover sits between centered (`0.0`) and left (`1.0`), eased
    /// toward `split_layout` so a track switch or a lyrics toggle never snaps
    /// the cover in one frame.
    pub split_anim: f32,
    /// The last frame tick that stepped `split_anim`, for the eased glide.
    pub split_last_tick: Option<Instant>,
    /// The cursor is on the corner exit icon riding above the bar.
    pub corner_hovered: bool,
    /// The pointer moved or pressed since the chrome last went, so resting on
    /// the Now Playing card it is aimed at it and holds it up. One parked
    /// before that is not (`Nokkvi::theater_chrome_target`).
    pub pointer_aims: bool,
    /// OS window focus, mirrored from `WindowFocused` / `WindowUnfocused`.
    pub window_focused: bool,
    /// Bumped whenever the window loses or regains focus so track changes that
    /// happened while the window was hidden snap backdrop, cover, and lyrics
    /// immediately instead of replaying a stale wave transition on reopen.
    pub snap_epoch: u64,
    /// Deadline until which Theater Mode keeps display-rate frames running
    /// after a seek (so paused click-to-seek glides camera and line scale at
    /// full refresh rate).
    pub seek_anim_until: Option<Instant>,
    /// Where the chrome is going, since when, and from what offset it left.
    pub chrome: ChromeMotion,
    /// The window's mode before Theater Fills the Screen went fullscreen;
    /// restored (and consumed) on exit.
    pub prior_window_mode: Option<iced::window::Mode>,
    /// The mode the last exit asked the window to return to, and when. On
    /// Wayland the mode query answers from the compositor's last reply, so a
    /// re-entry right after an exit can read the fullscreen being undone.
    pub restore_sent: Option<(iced::window::Mode, Instant)>,
    /// The enter / leave animation in flight, if any.
    pub reveal: Option<Reveal>,
    /// When theater was last entered (or the app started), for the reveal
    /// animation's progress.
    pub started_at: Instant,
    /// Where the Queue's cover panel sat on screen when theater was entered
    /// (`None`: no cover was in view), kept for the leave animation to shrink
    /// back to.
    pub cover_rect: Option<iced::Rectangle>,
    /// The cover (and lyrics) rolling over to the next or previous track.
    pub roll: Option<TrackRoll>,
    /// Last settled layout mode (`true` = left cover + right lyrics, `false` =
    /// centered cover). Held while a newly switched track's lyrics are still
    /// resolving so the cover never jumps to center and stretches mid-skip.
    pub split_layout: bool,
    /// Experimental Auto-Beat toggle: when enabled, Theater Mode calculates
    /// beats for cover/backdrop/glow animations; when off, beat detection and
    /// Theater beat recoil are skipped.
    pub auto_beat: bool,
    /// Whether the top-right Beat Debug overlay is expanded (`false` collapses
    /// it to a small corner pill). Debug builds only.
    #[cfg(debug_assertions)]
    pub beat_debug_open: bool,
}

/// Which way a track change rolls the cover and the lyrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollDirection {
    /// The next track: the old cover rolls down and out, the new one arrives
    /// from above.
    Next,
    /// The previous track: the same motion the other way.
    Previous,
}

/// A track change being animated in Theater Mode.
#[derive(Debug, Clone)]
pub struct TrackRoll {
    pub since: Instant,
    pub direction: RollDirection,
    /// The cover that was showing, rolling out (`None`: it had no picture).
    pub old_cover: Option<iced::widget::image::Handle>,
    /// The lyric sheet that was showing, dissolving out as the new one comes
    /// in (`None`: no sheet was on screen).
    pub old_lyrics: Option<OldLyrics>,
}

/// A lyric sheet kept from before a track change, with the column center it
/// had, so the dissolve can fade it out in place.
#[derive(Debug, Clone)]
pub struct OldLyrics {
    pub lines: Vec<nokkvi_data::types::lyrics::LrcLine>,
    pub synced: bool,
    /// Column center in slot-index space, frozen at the change.
    pub center: f32,
}

/// Which way the theater panel is moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealKind {
    /// Growing from the cover (or rising from below the window) to fill it.
    Enter,
    /// Shrinking back to the cover (or sinking below the window).
    Leave,
}

/// One enter / leave animation of the theater panel. `rect` is the panel's
/// resting place on the other end: the cover's on-screen rectangle, or `None`
/// for "below the window" when no cover was in view.
#[derive(Debug, Clone, Copy)]
pub struct Reveal {
    pub kind: RevealKind,
    /// Timestamp of the last frame tick that stepped `elapsed`. `None`
    /// until the first frame tick runs.
    pub since: Option<Instant>,
    pub rect: Option<iced::Rectangle>,
    /// The progress `0.0..=1.0` the animation started from, so a mid-flight
    /// toggle reverses smoothly without snapping.
    pub from: f32,
    /// Clamped accumulated elapsed time (in seconds) of this reveal.
    /// Stepping with `dt.min(MAX_REVEAL_FRAME_DT)` prevents a one-off
    /// first-session GPU pipeline compile stall (~400ms) from teleporting
    /// the reveal straight to completion.
    pub elapsed_s: f32,
}

impl Default for TheaterState {
    fn default() -> Self {
        Self {
            active: false,
            last_activity: None,
            bar_hovered: false,
            bottom_zone_hovered: false,
            corner_hovered: false,
            pointer_aims: false,
            window_focused: true,
            snap_epoch: 0,
            seek_anim_until: None,
            chrome: ChromeMotion::Shown {
                since: Instant::now(),
                from: 0.0,
            },
            prior_window_mode: None,
            restore_sent: None,
            reveal: None,
            started_at: Instant::now(),
            cover_rect: None,
            roll: None,
            split_layout: false,
            split_anim: 0.0,
            split_last_tick: None,
            auto_beat: false,
            #[cfg(debug_assertions)]
            beat_debug_open: true,
        }
    }
}

/// The chrome's slide. `from` is the slide offset (0 = fully shown, 1 =
/// fully hidden) at the moment of the flip, so a reversal mid-slide eases
/// from where the bar is rather than from an endpoint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChromeMotion {
    Shown { since: Instant, from: f32 },
    Hidden { since: Instant, from: f32 },
}

impl ChromeMotion {
    /// Whether the chrome is headed on screen.
    pub fn is_shown(self) -> bool {
        matches!(self, Self::Shown { .. })
    }
}
