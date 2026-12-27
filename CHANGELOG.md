# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

## v0.38.0-macos.1 — 2026-12-27

### Added

- Auto theme mode follows macOS dark and light appearance automatically.
- Separate Dark Theme and Light Theme pickers let you preview and choose each palette independently.
- Show on Pause toggle under Playback → Discord controls whether Discord Rich Presence stays visible while paused.

### Changed

- Syncs with upstream `main` through v0.38.0: Queue and Library list layouts, Skip Low-Rated Songs, Single View Button, typed Settings numbers, and seek fixes.
- Preserves macOS fork features: CoreAudio playback, unified titlebar search, resizable Now Playing sidebar, Theater Mode overhaul, and Cmd shortcuts.

### Fixed

- One Strip no longer flashes back to two strips during the Theater Mode enter transition.

## v0.33.1-macos.1 — 2026-12-02

### Changed

- Syncs with upstream `main` through v0.33.1: parametric EQ with AutoEq profiles, saved account switcher, draggable nav tabs, and Private Mode.
- Preserves macOS fork features: CoreAudio playback, Cover Beat visualizer, Now Playing sidebar, font size/weight settings, and Cmd shortcuts.

## v0.38.0 — 2026-12-26

### Added

- Library views, the queue and the playlist editor can be freely scrolling lists instead of slots: Show as a List and Queue Layout in Settings.
- The queue's Albums layout groups songs under album headers; click, right-click or drag a header to act on the whole album.
- Row Height and Spacing, in a list's columns menu, set every list at once: one or two lines a row, from tight to roomy.
- Restore Order, at the end of the Queue's sort menu after a sort, puts the songs back in the order they had before.
- Group Albums, in the sort menu of the Queue's Albums layout, brings each album's scattered songs together.
- The Now Playing card can be your player everywhere: right-click the player and pick Card under Player Style, or Bar to go back.
- With the card as your player, Theater Mode shows it too, larger on a big screen.
- The Now Playing card has small keys for EQ, Lyrics and the other modes; Card Mode Keys shows all, only the active ones or none.
- Every visualizer can play inside the Now Playing card: right-click the card with one on and look under Visualizer Placement.
- Docked or in a pane, a Now Playing card with the room shows the song's codec, bitrate and bit-perfect badge, unless a Metadata Strip does.
- Card Corners keeps the Now Playing card square in a rounded app, or round in a square one.
- Gallery, a new built-in layout, puts the list over the Now Playing card, beside a cover as tall as the window.
- Single View Button, a setting under One Strip, replaces the tabs with one button that opens a menu of views.
- UI Sounds Volume, a Playback setting, sets how loud the app's own sounds are.
- A number in Settings can be typed: click it, type the value and press Enter.

### Changed

- New installs start with lists, the Now Playing card, the Gallery layout and colors from the album art; updating keeps the ones you have.
- The app menu's button is now the nokkvi longship, and Harbour is a tab with a house icon that you can drag like the others.
- With Rounded Corners on Player Only, the Now Playing card is now square; Card Corners on Round brings the old look back.
- Sorting the queue by Album now puts each album's songs in disc and track order.
- Shift+Up/Down in the queue and the playlist editor moves every selected song together, and songs you drag together stay selected.
- Ctrl+D in the playlist editor removes the selected songs from the playlist you are editing.
- The window opens at 1280x760 instead of 1024x768, on desktops that let it pick its size.
- In Settings, Slot List is now Lists, Player Bar is now Player, and visualizer choices have plain names such as Bottom Band.

### Fixed

- The seek bar no longer jumps back to the old time for a moment when you let go, even at the song's end.
- Left and right no longer trade places now and then after a seek, a pause or a start.
- Dragging the Interface Scale slider no longer runs off to 50% or 200%; the window takes the size you stop at.
- One click on a switch or a choice in Settings changes it; the first click only selected its row.
- With Consume on, skipping faster than Autoplay can add songs no longer stops the music for good.
- With Consume on, Next clears the last song from the queue, and an album queued again after it played out starts from its first song.
- Pressing Play after the queue has ended shows the song it replays instead of "Not Playing".
- Play Next on songs that include the playing one leaves it playing instead of showing the wrong song.
- Songs ticked in the queue stay ticked when the next song starts, so Ctrl+D no longer removes the playing song instead.
- Letting go of a dragged song back where it was in the queue no longer starts playing it.
- With a visualizer on, views that don't show it, like Albums and Settings, no longer use extra CPU while music plays.
- In a narrow window, tab names, the Queue's song times, Trawl's buttons and choices in Settings are no longer cut off.
- With Over the Cover on, the player no longer vanishes where no cover on screen has room for it.
- On themes like Dracula, the Now Playing card's seek bar shows how far the song is, and Tinted's text is readable in light mode.
- One visualizer value in config.toml that nokkvi can't read no longer resets the others, and a saved layout it can't read isn't deleted.
- With a toolbar menu open, one click opens another menu, and Escape closes the menu without moving the list.
- On a touchscreen, a tap opens the toolbar's menus and gives the pane you tap the keyboard.
- After you play a result from another view's search, Space and your other hotkeys work again in the Queue.
- Dragging the scrollbar to the end of Albums, Artists or Songs no longer leaves the covers there grey until you scroll.

### Removed

## v0.32.1-macos.2 — 2026-11-27

### Changed

- Syncs with upstream `main`: the lyrics frame clock now runs only when the sheet is actually on screen (Queue or Theater Mode), cutting idle/playback CPU usage across other views.

### Fixed

- Release workflow: size the macOS DMG image explicitly so the Intel runner no longer hits `No space left on device` during `hdiutil create`.

## v0.32.1-macos.1 — 2026-11-25

### Changed

- Brings the macOS build up to nokkvi 0.32.1: rounded list cards in Rounded Corners mode and the fixes listed under v0.32.0 and v0.32.1 below.
- Discord: Settings → Playback → Discord Status now turns the Discord presence on and off, and nokkvi ships its own Discord app, so Discord App ID is only an optional override.

## v0.32.1 — 2026-11-23

### Changed

- With Rounded Corners on, list rows are rounded cards with a small gap between them, in the Queue, library views, Harbour and the playlist editor.

## v0.32.0 — 2026-11-22

### Added

- Hotkeys can use Super: press it while rebinding in Settings → Hotkeys, or write `Super + J` in config.toml.
- Settings → Playback → Discord Status shows what you're listening to on your Discord profile, in the Discord app or Vesktop / Equibop.
- The Discord status shows the album cover when your Navidrome is reachable from the internet, else nokkvi's icon.
- With a server reachable from the internet, the cover's link shows your server's address to anyone who can see your Discord status.
- Discord App ID, in the same section, shows the status under your own Discord application's name and icon instead of nokkvi's.

### Changed

- On French AZERTY, the 6 key switches to Playlists instead of lowering the rating.
- On French AZERTY, numpad minus still lowers the rating.
- Hotkeys you rebound on AZERTY, Czech or a non-Latin layout may sit on a different key: check them in Settings → Hotkeys.

### Fixed

- nokkvi builds on Rust 1.95, the oldest version it supports.
- With Accent From Album Art on, a black, white or grey cover keeps the active lyric line on the theme's accent in every shipped theme.
- With the visualizer off, seeking while paused moves the lyrics to the new line instead of waiting until playback resumes.
- When its config and state folders are the same folder, nokkvi keeps its log file instead of deleting it at every launch.
- A Super chord no hotkey uses no longer fires the plain key's hotkey: Super+X used to toggle Random.
- Letter hotkeys work on non-Latin keyboard layouts such as Russian, Greek, Hebrew, Arabic or Thai: each key fires its US position's hotkey.
- On French AZERTY, Czech and other layouts whose number row types symbols, the number keys switch views.
- With Bit-Perfect Output on, a song at a different sample rate plays at your volume instead of full volume.
- When a radio station sends an empty track title, desktop media controls show the station's name instead of a blank title.
- While a radio station plays, desktop media controls and `nokkvi status` no longer report the length of the queue's current song.
- Opening a link or folder no longer leaves a defunct `xdg-open` process behind until nokkvi quits.

## v0.31.0-macos.1 — 2026-11-19

### Added

- nokkvi runs natively on macOS 11 and newer, on Apple silicon and Intel, as `Nokkvi.app` in a DMG or ZIP.
- Homebrew installs it with `brew install --cask snusxd/nokkvi-macos/nokkvi-macos`.
- The playing song shows in Control Center's Now Playing.
- The media keys and Control Center's buttons control playback.
- Hotkeys can use Cmd, and Settings → Hotkeys shows modifiers as ⌃⌥⇧⌘ symbols.
- Settings refuses system shortcuts such as ⌘Q, ⌘C or ⌘Tab as hotkeys.
- A new visualizer, Cover Beat, follows MilkDrop on the visualizer button: the now-playing cover swells on each kick drum and settles back.
- Cover Beat follows the kick drum only, not snares or hi-hats.
- In Theater Mode the Cover Beat cover grows past its edges; in the Queue and Radios it zooms within its frame.
- Settings → Interface → Artwork Column → Cover Beat Strength picks Subtle or Punchy.
- Settings → Playback → Discord → Discord App ID shows what you're listening to on your Discord profile.
- The Discord status shows the album cover when your Navidrome is reachable from the internet, else the app's icon.
- Settings → Interface → Now Playing Sidebar adds a column with the playing track's title, artist and album card; Cmd+B toggles it.
- Settings → Interface → Font Size and Font Weight scale and thicken all text.
- Trackpad scrolling glides by pixels and settles onto the row grid; Settings → General → Smooth Trackpad Scroll turns it off.

### Changed

- The hotkeys that default to Ctrl upstream, like Shuffle Play and Roulette, default to Cmd.
- Cmd+click replaces Ctrl+click for selecting several rows.
- A paused or stopped visualizer now holds still once its bars have fallen, so an idle nokkvi uses almost no CPU.
- The Harbour sea pauses while nothing plays and the window is unfocused or untouched for a minute, and resumes where it stopped.
- While paused, long now-playing titles rest at their start instead of scrolling; hovering one scrolls it.
- Playing music now uses a fraction of the CPU it did.
- The Harbour scene animates at 60 fps on high-refresh displays, which cuts its CPU use while music plays.

### Fixed

- Letter and punctuation hotkeys now work on non-Latin keyboard layouts such as Russian.
- Number-row hotkeys now work on layouts like AZERTY, where that row types symbols without Shift.
- Leaving the Harbour view with the visualizer off now stops the background audio analysis it had started.

## Older releases

- **v0.37.x** (2026-12-21, v0.37.0): [CHANGELOG-0.37.md](./changelog-archive/CHANGELOG-0.37.md)
- **v0.36.x** (2026-12-16, v0.36.0–v0.36.1): [CHANGELOG-0.36.md](./changelog-archive/CHANGELOG-0.36.md)
- **v0.35.x** (2026-12-08 → 2026-12-12, v0.35.0–v0.35.1): [CHANGELOG-0.35.md](./changelog-archive/CHANGELOG-0.35.md)
- **v0.34.x** (2026-12-05 → 2026-12-06, v0.34.0–v0.34.1): [CHANGELOG-0.34.md](./changelog-archive/CHANGELOG-0.34.md)
- **v0.33.x** (2026-11-28 → 2026-11-30, v0.33.0–v0.33.1): [CHANGELOG-0.33.md](./changelog-archive/CHANGELOG-0.33.md)
- **v0.32.x** (2026-11-22 → 2026-11-23, v0.32.0–v0.32.1): [CHANGELOG-0.32.md](./changelog-archive/CHANGELOG-0.32.md)
- **v0.31.x** (2026-11-18, v0.31.0): [CHANGELOG-0.31.md](./changelog-archive/CHANGELOG-0.31.md)
- **v0.30.x** (2026-11-12 → 2026-11-13, v0.30.0–v0.30.1): [CHANGELOG-0.30.md](./changelog-archive/CHANGELOG-0.30.md)
- **v0.29.x** (2026-11-10, v0.29.0): [CHANGELOG-0.29.md](./changelog-archive/CHANGELOG-0.29.md)
- **v0.28.x** (2026-10-22 → 2026-11-03, v0.28.0–v0.28.2): [CHANGELOG-0.28.md](./changelog-archive/CHANGELOG-0.28.md)
- **v0.27.x** (2026-10-17 → 2026-10-20, v0.27.0–v0.27.2): [CHANGELOG-0.27.md](./changelog-archive/CHANGELOG-0.27.md)
- **v0.26.x** (2026-10-14 → 2026-10-15, v0.26.0–v0.26.1): [CHANGELOG-0.26.md](./changelog-archive/CHANGELOG-0.26.md)
- **v0.25.x** (2026-10-12, v0.25.0): [CHANGELOG-0.25.md](./changelog-archive/CHANGELOG-0.25.md)
- **v0.24.x** (2026-10-11 → 2026-10-12, v0.24.0–v0.24.1): [CHANGELOG-0.24.md](./changelog-archive/CHANGELOG-0.24.md)
- **v0.23.x** (2026-10-09, v0.23.0): [CHANGELOG-0.23.md](./changelog-archive/CHANGELOG-0.23.md)
- **v0.22.x** (2026-10-04 → 2026-10-07, v0.22.0–v0.22.2): [CHANGELOG-0.22.md](./changelog-archive/CHANGELOG-0.22.md)
- **v0.21.x** (2026-09-25 → 2026-10-02, v0.21.0–v0.21.2): [CHANGELOG-0.21.md](./changelog-archive/CHANGELOG-0.21.md)
- **v0.20.x** (2026-09-23, v0.20.0): [CHANGELOG-0.20.md](./changelog-archive/CHANGELOG-0.20.md)
- **v0.19.x** (2026-09-20 → 2026-09-21, v0.19.0–v0.19.1): [CHANGELOG-0.19.md](./changelog-archive/CHANGELOG-0.19.md)
- **v0.18.x** (2026-07-19 → 2026-07-25, v0.18.0–v0.18.4): [CHANGELOG-0.18.md](./changelog-archive/CHANGELOG-0.18.md)
- **v0.17.x** (2026-07-18, v0.17.0): [CHANGELOG-0.17.md](./changelog-archive/CHANGELOG-0.17.md)
- **v0.16.x** (2026-07-15, v0.16.0): [CHANGELOG-0.16.md](./changelog-archive/CHANGELOG-0.16.md)
- **v0.15.x** (2026-07-09 → 2026-07-11, v0.15.0–v0.15.1): [CHANGELOG-0.15.md](./changelog-archive/CHANGELOG-0.15.md)
- **v0.14.x** (2026-07-04 → 2026-07-06, v0.14.0–v0.14.2): [CHANGELOG-0.14.md](./changelog-archive/CHANGELOG-0.14.md)
- **v0.13.x** (2026-07-03, v0.13.0): [CHANGELOG-0.13.md](./changelog-archive/CHANGELOG-0.13.md)
- **v0.12.x** (2026-06-28 → 2026-07-02, v0.12.0–v0.12.2): [CHANGELOG-0.12.md](./changelog-archive/CHANGELOG-0.12.md)
- **v0.11.x** (2026-06-22 → 2026-06-25, v0.11.0–v0.11.3): [CHANGELOG-0.11.md](./changelog-archive/CHANGELOG-0.11.md)
- **v0.10.x** (2026-06-19 → 2026-06-21, v0.10.0–v0.10.1): [CHANGELOG-0.10.md](./changelog-archive/CHANGELOG-0.10.md)
- **v0.9.x** (2026-06-15 → 2026-06-18, v0.9.0–v0.9.4): [CHANGELOG-0.9.md](./changelog-archive/CHANGELOG-0.9.md)
- **v0.8.x** (2026-06-14, v0.8.0): [CHANGELOG-0.8.md](./changelog-archive/CHANGELOG-0.8.md)
- **v0.7.x** (2026-06-07 → 2026-06-10, v0.7.0–v0.7.2): [CHANGELOG-0.7.md](./changelog-archive/CHANGELOG-0.7.md)
- **v0.6.x** (2026-05-25 → 2026-06-06, v0.6.0–v0.6.10): [CHANGELOG-0.6.md](./changelog-archive/CHANGELOG-0.6.md)
- **v0.5.x** (2026-05-21 → 2026-05-24, v0.5.0–v0.5.3): [CHANGELOG-0.5.md](./changelog-archive/CHANGELOG-0.5.md)
- **v0.4.x** (2026-05-16 → 2026-05-19, v0.4.0–v0.4.2): [CHANGELOG-0.4.md](./changelog-archive/CHANGELOG-0.4.md)
- **v0.3.x** (2026-04-27 → 2026-05-14, v0.3.1–v0.3.17): [CHANGELOG-0.3.md](./changelog-archive/CHANGELOG-0.3.md)
