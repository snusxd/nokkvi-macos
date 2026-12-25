<h1><img src="assets/macos/icon-dark.png" alt="Nokkvi icon" width="40" align="absmiddle" /> Nokkvi</h1>

A native Rust/Iced player for [Navidrome](https://www.navidrome.org/) music servers. Named after Old Norse *nökkvi*, a small, humble boat.

Requires macOS 11+.

> [!WARNING]
> This project is **completely** vibecoded.\
> Both this macOS port and the original Linux app were written with heavy use of AI.

- [Install with Homebrew](#homebrew)
- [Manual install](#download)
- [Build from source](#build-from-source)

## Docs

Full guides, config reference, keyboard shortcuts, theming, and visualizer details are on the upstream **[Nokkvi docs site](https://f-o-o-g-s.github.io/nokkvi-docs/)**: [Connecting to Navidrome](https://f-o-o-g-s.github.io/nokkvi-docs/guides/navidrome/), [Configuration](https://f-o-o-g-s.github.io/nokkvi-docs/reference/config/), and [Keyboard shortcuts](https://f-o-o-g-s.github.io/nokkvi-docs/reference/hotkeys/).

> [!IMPORTANT]
> The upstream documentation covers the **Linux** version.

## Install

### Homebrew

```bash
brew tap snusxd/nokkvi-macos
brew trust snusxd/nokkvi-macos   # Homebrew 7+ loads third-party taps only once trusted
brew install --cask nokkvi-macos
```

Update later with:

```bash
brew upgrade --cask nokkvi-macos
```

### Download

Grab the `.dmg` or `.zip` for your Mac (`aarch64-apple-darwin` for Apple silicon, `x86_64-apple-darwin` for Intel) from [Releases](https://github.com/snusxd/nokkvi-macos/releases) and copy `Nokkvi.app` to `/Applications`.

**First launch (Gatekeeper):** `Nokkvi.app` is ad-hoc signed and not notarized. On first launch, either clear the quarantine attribute:

```bash
xattr -dr com.apple.quarantine /Applications/Nokkvi.app
```

or right-click `Nokkvi.app` in Finder and choose **Open**.

### Build from source

Requires Xcode Command Line Tools (`xcode-select --install`), Rust via [rustup](https://rustup.rs/) (stable, plus nightly for `rustfmt`), and `cmake` (for the bundled `libopus`):

```bash
brew install cmake
scripts/bundle-macos.sh --install
```

`scripts/bundle-macos.sh --install` builds a release binary, wraps it in an ad-hoc-signed `Nokkvi.app`, and installs it to `~/Applications/Nokkvi.app`. Rerun it after every rebuild.

Build setup and contributor workflow (including the **nightly** `rustfmt` requirement) are in [CONTRIBUTING.md](CONTRIBUTING.md).

## CLI

`nokkvi <verb>` controls a running instance from the terminal (playback, volume, ratings, queue, modes) against the bundled binary.

The Homebrew cask links `nokkvi` for you. If you installed from a DMG/ZIP, symlink the bundled binary onto your `PATH`:

```bash
ln -s /Applications/Nokkvi.app/Contents/MacOS/nokkvi /opt/homebrew/bin/nokkvi
```

*(For a source install, point the symlink at `~/Applications/Nokkvi.app/Contents/MacOS/nokkvi`.)*

## Bugs

Filing a bug? See [debug logging](CONTRIBUTING.md#debug-logging). On macOS, the log file is `~/Library/Application Support/nokkvi/nokkvi.log`.

## Inspirations

- **[rmpc](https://github.com/mierak/rmpc)**: The upstream author's previous daily driver, a terminal MPD client.
- **[Feishin](https://github.com/jeffvli/feishin)**: Referenced heavily for Navidrome API coverage and enums.
- **[mpd](https://github.com/MusicPlayerDaemon/MPD)**: Shaped the queue and consume logic.
- **[fooyin](https://github.com/fooyin/fooyin)**: Referenced for the upstream native PipeWire implementation.
- **[cava](https://github.com/karlstav/cava)**: The visualizer DSP is a Rust port of cavacore, and the Monstercat smoothing comes from `cava.c`.
- **[OjoDrop](https://github.com/sho-run/ojodrop)** and **[Butterchurn](https://github.com/jberg/butterchurn)**: MilkDrop mode runs OjoDrop's Rust engine on presets from Butterchurn's converted pack.
- **[StepMania](https://github.com/stepmania/stepmania)**: Inspired the MusicWheel-style slot list and the roulette wheel.
- **Vim**: Inspired the color schemes and keyboard-first approach.
- **[Radiant Lyrics](https://github.com/meowarex/TidaLuna-Plugins/tree/main/plugins/radiant-lyrics-luna)**: Inspired the Theater Mode layout and transitions.
