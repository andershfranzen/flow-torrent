<p align="center">
  <img src="share/flow.svg" alt="" width="68" height="68">
</p>
<h1 align="center">Flow</h1>
<p align="center"><strong>A native BitTorrent client for Linux, macOS and Windows</strong><br>
Built with Rust and GTK4. At home on a wide monitor or tucked beside your editor.</p>

<p align="center">
  <a href="#install-flow">Install</a> ·
  <a href="docs/guide.md">User guide</a> ·
  <a href="docs/guide.md#controls">Shortcuts</a> ·
  <a href="https://github.com/andershfranzen/flow-torrent/issues">Report a bug</a>
</p>

[![Flow dashboard with live download and upload graphs, two active downloads, a paused transfer and two seeds](screenshots/overview.png)](screenshots/transfers.png)

**Paste a magnet with <kbd>Ctrl</kbd> + <kbd>V</kbd> and get back to work.** Flow finds peers in the background, verifies the file list and starts the transfer when a slot opens. Want just one file from a huge collection? Press <kbd>Ctrl</kbd> + <kbd>N</kbd> and choose what to keep before the download starts.

## See what’s moving

- **Keep your place when tiling.** Press <kbd>F9</kbd> to [hide the sidebar](screenshots/collapsed.png) in wide windows. A compact filter keeps your selection when the sidebar is hidden or the window is narrow. Flow follows the desktop’s light, dark and high-contrast settings.
- **Follow the first byte.** See when peers are connecting, when data starts arriving and when the first piece passes verification. Live graphs sample traffic eight times a second.
- **Make room for a call.** Schedule lower upload and download limits during work hours. Flow switches back automatically.
- **Keep a long queue manageable.** Search by name, tag or hash. Move a transfer to the front, pause it with <kbd>Space</kbd> or press <kbd>Enter</kbd> to inspect files, peers and trackers.
- **Automate the routine.** Point Flow at a watch folder to pick up new torrent files. Close the app and your added transfers are ready to resume next time.

[![Flow in a narrow tiled window beside settings for scheduled bandwidth limits](screenshots/layouts.png)](screenshots/narrow.png)

<p align="center">
  <a href="screenshots/day.png">Day appearance</a> ·
  <a href="screenshots/actions.png">Transfer menu</a> ·
  <a href="screenshots/review.png">File selection</a> ·
  <a href="screenshots/details.png">Transfer details</a> ·
  <a href="screenshots/network.png">Network settings</a>
</p>

## Install Flow

Download the package for your system from [GitHub Releases](https://github.com/andershfranzen/flow-torrent/releases/latest). Open a terminal in your downloads folder for the Linux commands.

| System | Installation |
| --- | --- |
| Ubuntu 24.04 x64 | Run `sudo apt install ./flow-torrent_0.1.3-1_amd64.deb`. |
| Arch Linux and Omarchy x64 | Run `sudo pacman -U ./flow-torrent-0.1.3-1-x86_64.pkg.tar.zst`. |
| macOS 26 on Apple Silicon | Extract the macOS ZIP and drag **Flow.app** to Applications. |
| Windows x64 | Extract the Windows ZIP, keep its files together and run **Flow.exe**. |

The macOS and Windows builds are experimental. The macOS app has an ad hoc signature and is not notarized. The Windows executable is unsigned. Your system may warn or block the first launch.

### Build from source on Linux

You’ll need current stable Rust, GTK 4.12 or newer, OpenSSL development files, pkg-config, a C/C++ toolchain, CMake, Make and desktop-file-utils.

<details>
<summary>Arch Linux dependencies</summary>

```sh
sudo pacman -S --needed git base-devel rust gtk4 openssl cmake desktop-file-utils
```

If you already manage Rust with rustup, omit `rust` and use the stable toolchain.

</details>

<details>
<summary>Ubuntu 24.04 or newer</summary>

```sh
sudo apt install git build-essential libgtk-4-dev librsvg2-common libssl-dev pkg-config cmake desktop-file-utils
```

Install [current stable Rust](https://rustup.rs/) if needed.

</details>

```sh
git clone https://github.com/andershfranzen/flow-torrent.git
cd flow-torrent
make install
~/.local/bin/flow
```

The installer adds Flow to your application launcher and registers it for magnet links and torrent files. Your existing default apps stay in place. To try it without installing, run `cargo run --locked --release`.

## Under the hood

Flow uses [librqbit](https://github.com/ikatson/rqbit) for BitTorrent and Tokio for background work. It supports v1 and hybrid magnets, TCP, µTP, DHT, local peer discovery and optional UPnP. You can also create a torrent from a file or directory.

```sh
flow example.torrent
flow create ./MyFolder ./MyFolder.torrent
```

**Privacy matters when a magnet stalls.** Flow asks before adding a public tracker to a trackerless link. [Read what gets shared](docs/guide.md#magnet-discovery) before using that option.

## Help shape Flow

Try a [Linux distribution torrent](https://archlinux.org/download/), resize the window or put your usual queue through its paces. If something gets in the way, [open an issue](https://github.com/andershfranzen/flow-torrent/issues/new) with your distro, desktop environment and steps to reproduce it. Please redact private tracker URLs, IP addresses and personal paths from screenshots.

[Known limitations](docs/guide.md#compatibility) · [Testing and benchmarks](docs/guide.md#verification) · [Download engine notes](vendor/librqbit/README.md#additional-flow-runtime-changes) · [DHT implementation notes](vendor/librqbit-dht/README.md)

## License

Flow is available under the [MIT License](LICENSE). The Flow launcher icon and Horizon wallpapers in the screenshots come from A5OS. The vendored [librqbit](vendor/librqbit/LICENSE) and [librqbit-dht](vendor/librqbit-dht/LICENSE) crates remain under the Apache License 2.0.
