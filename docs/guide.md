# Flow user guide

[Back to Flow](../README.md)

## Controls

| Key | Action |
| --- | --- |
| Ctrl+O | Choose a torrent file |
| Ctrl+N | Add a link, hash or path |
| Ctrl+V | Add a magnet or hash immediately when focus is outside a text field |
| Ctrl+F | Find a transfer by name, tag or hash |
| F9 | Show or hide the sidebar in a wide window |
| Space | Pause or resume the selected transfer |
| Enter | Show details for the selected transfer |
| Delete | Show removal options |
| Escape | Close a dialog |
| Ctrl+Q | Quit |

Use **+** in the title bar to add a magnet link, hash or torrent file.

Click a row to select it. Double-click to inspect files, peers and trackers. Right-click or use the three-dot menu to open a folder, copy a magnet or export metadata. Tracker URLs may contain private access information. Check them before sharing a magnet or torrent.

Choose a status in the sidebar to filter transfers. Use the sidebar button beside **+** or press **F9** to hide it. Flow remembers your choice for wide windows. When the sidebar is hidden or the window is narrow, the status menu next to the sort order keeps your selection. The sidebar counts cover the whole session, even during a search. If [nothing matches](../screenshots/no-results.png), **Clear filters** resets both the search and the status.

In a narrow window, open the menu in the title bar to find **Open torrent**, **Create torrent** and **Settings**.

On A5OS, Flow follows the Day or Dusk appearance and your chosen accent color. High contrast uses the desktop palette. If you turn off desktop animations, the sidebar, filters and progress bars update immediately.

## Transfer behavior

- Add local torrent files, HTTP(S) torrent URLs, v1 magnets or 40-character hexadecimal hashes. Pasting a magnet or hash with Ctrl+V starts discovery immediately. Flow automatically adds it to the download queue once the file list is verified, using the configured folder and any file selection in the link.
- For a custom destination, tags, file selection or a paused start, use Ctrl+N and enable **Choose files and destination before starting**. Externally opened magnets, torrent files and torrent URLs still open a review dialog.
- Existing files require explicit opt-in to recheck and replace mismatched data. Removal keeps files by default. The separate delete option applies to all files in the torrent.
- The download slot limit queues new jobs. Explicit resume can override it. Use Queue first in the details window to prioritize a waiting job. The paused filter also includes queued jobs.
- Limits apply globally in KiB/s. Zero means unlimited. Nonzero limits below 16 KiB/s round up to one protocol block. The daily alternate schedule uses local whole hours and supports crossing midnight.
- The optional watched directory imports new torrent files while Flow is running. It leaves the source files in place. Use a directory that only trusted users can write to.
- Network settings apply after restart. New profiles enable TCP, µTP, DHT and LAN discovery by default. Flow tries TCP first and falls back to µTP if TCP fails or takes more than a second to connect. UPnP remains opt-in. The interface field passes the device name to the engine. Flow has no independently verified VPN kill switch.
- State lives under `$XDG_DATA_HOME/flow` or `~/.local/share/flow`. Close Flow before backing it up. Progress uses verified piece counts. Rates and upload ratios are session statistics. The data summary measures torrent progress, which may differ from filesystem allocation.

Flow can keep up to 500 block requests outstanding per peer, subject to the peer’s advertised request limit. This helps keep high-latency connections busy. Actual throughput still depends on available peers, their upload speeds and the network path.

## Magnet discovery

Flow looks up the file list in the background. The initial name comes from the magnet. The DHT count shows responsive nodes out of all known nodes. These nodes help locate peers and may have no files themselves. During lookup, Flow reports replies for the specific magnet and the number of unique peer addresses returned by DHT. A peer still needs to supply a file list that matches the magnet hash. Once verified, Flow shows the address count from all discovery sources. The footer counts active peer connections for added transfers, so it can still show zero during discovery.

For a public magnet with no tracker, **Try public tracker…** lets you retry through OpenTrackr. Confirming shares your IP address and the torrent’s info hash with OpenTrackr. Flow keeps using that tracker if you add the transfer. Skip this option for private torrents. Flow never adds a public tracker automatically.

If no peer returns metadata in two minutes, retry, edit the link to supply a trusted tracker, or open a torrent file from the publisher. Direct peer hints in the link are supported. You can cancel a pending lookup. Unresolved links are temporary until the transfer is added.

![A pasted magnet added automatically to the transfer list](../screenshots/magnet-ready.png)

Flow discards repeatedly failed contacts on startup, paces DHT queries and follows nearby referrals. If discovery stalls, Flow requests fresh contacts from the configured DHT bootstrap servers and retries with a backoff. This does not add a tracker. The local [DHT engine patch](../vendor/librqbit-dht/README.md) describes the limits.

The standalone `cargo run --release --example discovery` diagnostic contacts the public DHT bootstrap nodes for 15 seconds without looking up any torrent. The desktop client caches its routing table locally for subsequent starts.

## Verification

`make test` runs the local transfer and scheduling tests, Clippy, rustfmt and desktop file validation. Local swarm tests use a mock HTTP tracker to discover a TCP-only or µTP-only seeder and verify the downloaded bytes. A separate test resolves a trackerless magnet through nine local DHT nodes and verifies metadata from a real loopback seeder. Both tests run independently of the public DHT. `make gui-test` uses Xvfb, a private D-Bus session and temporary files. It exercises two loopback sessions, window resizing, filters, menus, dialogs and pause/resume. On Arch install `xorg-server-xvfb xorg-xauth dbus` for the GUI test. Use `make perf-test` to measure the transfer list with 250 paused jobs. To capture the live GUI test with ImageMagick installed, run the following command.

```sh
FLOW_CAPTURE=screenshots/transfers.png FLOW_SIZES=screenshots make gui-test
```

## Compatibility

This is an early release with partial qBittorrent coverage. Missing areas include v2-only torrents, RSS automation, search plugins, qBittorrent's Web UI and remote API, individual file priority levels beyond included or skipped, tracker editing, storage relocation, advanced seeding policies and qBittorrent session migration. Controlled local transfer tests do not predict performance on a public swarm. Long-running stability and large public swarms need more testing.
